-- V1.0-V1.2 Integrations & Automation:
-- 1. Workspace Bots & scoped Bearer tokens (explicit channel allowlist, never wildcard-all by default)
-- 2. Email-to-Channel inbound addresses & reply-by-email thread mappings
-- 3. Scheduled Messages & /remind recurring delivery queue (single-table PG16 SKIP LOCKED)
-- 4. Custom Slash Commands & one-time 30-min response_url tokens
-- 5. Extend mail_outbox.kind to deliver outbound channel email replies

CREATE TABLE workspace_bots (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name text NOT NULL CHECK (char_length(trim(name)) BETWEEN 1 AND 60),
    icon_emoji text,
    description text NOT NULL DEFAULT '',
    token_prefix text NOT NULL,
    token_hash text NOT NULL UNIQUE,
    scopes text[] NOT NULL DEFAULT ARRAY['messages:write'],
    enabled boolean NOT NULL DEFAULT true,
    created_by uuid NOT NULL REFERENCES users(id),
    last_used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    revoked_at timestamptz
);

CREATE INDEX workspace_bots_ws_active_idx
    ON workspace_bots (workspace_id, created_at DESC)
    WHERE revoked_at IS NULL;

CREATE TABLE bot_channel_scopes (
    bot_id uuid NOT NULL REFERENCES workspace_bots(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (bot_id, channel_id)
);

CREATE INDEX bot_channel_scopes_channel_idx
    ON bot_channel_scopes (channel_id);

ALTER TABLE files
    ADD COLUMN IF NOT EXISTS uploaded_by_bot_id uuid REFERENCES workspace_bots(id) ON DELETE SET NULL,
    ADD COLUMN IF NOT EXISTS is_integration_upload boolean NOT NULL DEFAULT false;

CREATE INDEX IF NOT EXISTS files_uploaded_by_bot_idx
    ON files (workspace_id, uploaded_by_bot_id)
    WHERE uploaded_by_bot_id IS NOT NULL;

CREATE TABLE channel_email_inboxes (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL UNIQUE REFERENCES channels(id) ON DELETE CASCADE,
    address_token text NOT NULL UNIQUE,
    enabled boolean NOT NULL DEFAULT false,
    allow_outbound_reply boolean NOT NULL DEFAULT true,
    allowed_sender_domains text[] NOT NULL DEFAULT ARRAY[]::text[],
    last_received_at timestamptz,
    created_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX channel_email_inboxes_ws_idx
    ON channel_email_inboxes (workspace_id);

CREATE TABLE email_thread_mappings (
    message_id uuid PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    external_message_id text NOT NULL,
    from_email text NOT NULL,
    from_name text,
    to_address text NOT NULL,
    subject text NOT NULL DEFAULT '',
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX email_thread_mappings_channel_ext_idx
    ON email_thread_mappings (channel_id, external_message_id);

CREATE TABLE scheduled_messages (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    parent_id uuid REFERENCES messages(id) ON DELETE CASCADE,
    author_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    target_ephemeral_user_id uuid REFERENCES users(id) ON DELETE CASCADE,
    text text NOT NULL DEFAULT '',
    card_json jsonb,
    recurrence text NOT NULL DEFAULT 'none'
        CHECK (recurrence IN ('none', 'daily', 'weekdays', 'weekly', 'monthly')),
    timezone text NOT NULL DEFAULT 'Asia/Shanghai',
    next_run_at timestamptz NOT NULL,
    last_run_at timestamptz,
    status text NOT NULL DEFAULT 'pending'
        CHECK (status IN ('pending', 'paused', 'sent', 'failed', 'cancelled')),
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX scheduled_messages_due_idx
    ON scheduled_messages (next_run_at ASC)
    WHERE status = 'pending';

CREATE INDEX scheduled_messages_ws_author_idx
    ON scheduled_messages (workspace_id, author_id, next_run_at ASC);

CREATE INDEX scheduled_messages_channel_status_idx
    ON scheduled_messages (channel_id, status, next_run_at ASC);

CREATE TABLE custom_slash_commands (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    command text NOT NULL CHECK (char_length(command) BETWEEN 1 AND 32),
    description text NOT NULL DEFAULT '',
    usage_hint text NOT NULL DEFAULT '',
    callback_url text NOT NULL,
    signing_secret_enc bytea NOT NULL,
    signing_secret_hash text NOT NULL,
    default_ephemeral boolean NOT NULL DEFAULT true,
    enabled boolean NOT NULL DEFAULT true,
    last_latency_ms integer,
    last_status_code integer,
    created_by uuid NOT NULL REFERENCES users(id),
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, command)
);

CREATE INDEX custom_slash_commands_ws_idx
    ON custom_slash_commands (workspace_id, command ASC);

CREATE TABLE slash_response_tokens (
    id uuid PRIMARY KEY,
    token_hash text NOT NULL UNIQUE,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    parent_id uuid REFERENCES messages(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    command_name text NOT NULL,
    default_ephemeral boolean NOT NULL DEFAULT true,
    used_count integer NOT NULL DEFAULT 0,
    max_uses integer NOT NULL DEFAULT 5,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX slash_response_tokens_exp_idx
    ON slash_response_tokens (expires_at ASC);

ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check,
    ADD CONSTRAINT mail_outbox_kind_check
        CHECK (kind IN (
            'password_reset',
            'verify',
            'workspace_invite',
            'password_changed_notice',
            'export_consent_reminder',
            'workspace_migration_notice',
            'billing_trial_expired',
            'billing_grace_period',
            'billing_cleanup_warning',
            'push_relay_quota_exceeded',
            'guest_magic_link',
            'license_issued',
            'support_offline_reply',
            'channel_email_reply'
        ));
