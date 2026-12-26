-- Live Support: one-line website widget, designated workspace agents,
-- public/internal message isolation, attachment metadata, and offline visitor email replies.

CREATE TABLE IF NOT EXISTS workspace_support_configs (
    workspace_id UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    enabled BOOLEAN NOT NULL DEFAULT FALSE,
    site_key TEXT NOT NULL UNIQUE,
    hmac_secret_enc BYTEA NOT NULL,
    brand_name TEXT NOT NULL DEFAULT '',
    greeting TEXT NOT NULL DEFAULT '',
    response_hint TEXT NOT NULL DEFAULT '',
    position TEXT NOT NULL DEFAULT 'right' CHECK (position IN ('right', 'left')),
    require_prechat BOOLEAN NOT NULL DEFAULT TRUE,
    custom_launcher BOOLEAN NOT NULL DEFAULT FALSE,
    style_preset TEXT NOT NULL DEFAULT 'oarchat',
    custom_css TEXT NOT NULL DEFAULT '',
    allowed_domains JSONB NOT NULL DEFAULT '[]'::jsonb,
    routing_mode TEXT NOT NULL DEFAULT 'single' CHECK (routing_mode IN ('single', 'round_robin', 'pool')),
    primary_agent_id UUID REFERENCES users(id) ON DELETE SET NULL,
    rr_cursor BIGINT NOT NULL DEFAULT 0,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS workspace_support_agents (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    duty_online BOOLEAN NOT NULL DEFAULT TRUE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, user_id),
    FOREIGN KEY (workspace_id, user_id) REFERENCES memberships(workspace_id, user_id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS workspace_support_agents_user_idx
    ON workspace_support_agents(user_id, workspace_id);

CREATE TABLE IF NOT EXISTS support_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    visitor_token_hash TEXT NOT NULL UNIQUE,
    visitor_external_id TEXT,
    visitor_name TEXT NOT NULL,
    visitor_email TEXT NOT NULL DEFAULT '',
    verified BOOLEAN NOT NULL DEFAULT FALSE,
    status TEXT NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'resolved')),
    assignee_id UUID REFERENCES users(id) ON DELETE SET NULL,
    unread_for_agents INTEGER NOT NULL DEFAULT 0,
    visitor_online BOOLEAN NOT NULL DEFAULT FALSE,
    current_page TEXT NOT NULL DEFAULT '/',
    page_full TEXT NOT NULL DEFAULT '',
    referrer TEXT NOT NULL DEFAULT '',
    device TEXT NOT NULL DEFAULT '',
    location TEXT NOT NULL DEFAULT '',
    tags JSONB NOT NULL DEFAULT '[]'::jsonb,
    page_trail JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_message_preview TEXT NOT NULL DEFAULT '',
    last_message_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK (verified OR visitor_external_id IS NULL)
);

CREATE INDEX IF NOT EXISTS support_sessions_ws_status_idx
    ON support_sessions(workspace_id, status, last_message_at DESC);

CREATE UNIQUE INDEX IF NOT EXISTS support_sessions_ws_verified_ext_uidx
    ON support_sessions(workspace_id, visitor_external_id)
    WHERE verified = TRUE AND visitor_external_id IS NOT NULL;

CREATE TABLE IF NOT EXISTS support_messages (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    session_id UUID NOT NULL REFERENCES support_sessions(id) ON DELETE CASCADE,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    sender_kind TEXT NOT NULL CHECK (sender_kind IN ('visitor', 'agent', 'internal')),
    agent_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    author_name TEXT NOT NULL,
    body TEXT NOT NULL,
    attachments JSONB NOT NULL DEFAULT '[]'::jsonb,
    mentioned_user_ids UUID[] NOT NULL DEFAULT '{}'::uuid[],
    is_internal BOOLEAN NOT NULL DEFAULT FALSE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    CHECK ((sender_kind = 'internal') = is_internal)
);

CREATE INDEX IF NOT EXISTS support_messages_session_created_idx
    ON support_messages(session_id, created_at DESC, id DESC);

CREATE INDEX IF NOT EXISTS support_messages_session_public_idx
    ON support_messages(session_id, created_at DESC, id DESC)
    WHERE is_internal = FALSE;

CREATE INDEX IF NOT EXISTS support_messages_mentioned_idx
    ON support_messages USING GIN (mentioned_user_ids)
    WHERE is_internal = TRUE;

CREATE TABLE IF NOT EXISTS support_attachments (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    session_id UUID NOT NULL REFERENCES support_sessions(id) ON DELETE CASCADE,
    message_id UUID REFERENCES support_messages(id) ON DELETE SET NULL,
    uploader_kind TEXT NOT NULL CHECK (uploader_kind IN ('visitor', 'agent')),
    uploader_user_id UUID REFERENCES users(id) ON DELETE SET NULL,
    is_internal BOOLEAN NOT NULL DEFAULT FALSE,
    file_name TEXT NOT NULL,
    content_type TEXT NOT NULL,
    size_bytes BIGINT NOT NULL CHECK (size_bytes >= 0),
    storage_key TEXT NOT NULL,
    storage_backend TEXT,
    storage_endpoint TEXT,
    storage_bucket TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS support_attachments_session_idx
    ON support_attachments(session_id, id);

CREATE INDEX IF NOT EXISTS support_attachments_ws_created_idx
    ON support_attachments(workspace_id, created_at);

CREATE OR REPLACE FUNCTION cleanup_live_support_before_membership_delete()
RETURNS TRIGGER AS $$
BEGIN
    -- Run BEFORE row deletion and PostgreSQL's `AFTER DELETE` FK cascade (`RI_ConstraintTrigger_a_*`)
    -- so locks are acquired in strict global order:
    -- `workspace_support_configs` -> `workspace_support_agents` -> `support_sessions`.
    UPDATE workspace_support_configs
    SET primary_agent_id = NULL, updated_at = now()
    WHERE workspace_id = OLD.workspace_id AND primary_agent_id = OLD.user_id;

    DELETE FROM workspace_support_agents
    WHERE workspace_id = OLD.workspace_id AND user_id = OLD.user_id;

    UPDATE support_sessions
    SET assignee_id = NULL, updated_at = now()
    WHERE workspace_id = OLD.workspace_id AND assignee_id = OLD.user_id;
    RETURN OLD;
END;
$$ LANGUAGE plpgsql;

CREATE OR REPLACE FUNCTION cleanup_live_support_on_membership_change()
RETURNS TRIGGER AS $$
BEGIN
    IF (NEW.role = 'guest' AND OLD.role IS DISTINCT FROM 'guest')
        OR (NEW.deactivated_at IS NOT NULL AND OLD.deactivated_at IS NULL)
    THEN
        -- Preserve global lock order (`workspace_support_configs` -> `workspace_support_agents` -> `support_sessions`)
        -- matching `set_workspace_support_agent` so concurrent deactivation never deadlocks (`40P01`).
        UPDATE workspace_support_configs
        SET primary_agent_id = NULL, updated_at = now()
        WHERE workspace_id = NEW.workspace_id AND primary_agent_id = NEW.user_id;

        DELETE FROM workspace_support_agents
        WHERE workspace_id = NEW.workspace_id AND user_id = NEW.user_id;

        UPDATE support_sessions
        SET assignee_id = NULL, updated_at = now()
        WHERE workspace_id = NEW.workspace_id AND assignee_id = NEW.user_id;
    END IF;
    RETURN NEW;
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS trg_cleanup_live_support_before_membership_delete ON memberships;
CREATE TRIGGER trg_cleanup_live_support_before_membership_delete
    BEFORE DELETE ON memberships
    FOR EACH ROW
    EXECUTE FUNCTION cleanup_live_support_before_membership_delete();

DROP TRIGGER IF EXISTS trg_cleanup_live_support_on_membership_change ON memberships;
CREATE TRIGGER trg_cleanup_live_support_on_membership_change
    AFTER UPDATE OF role, deactivated_at ON memberships
    FOR EACH ROW
    EXECUTE FUNCTION cleanup_live_support_on_membership_change();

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
            'support_offline_reply'
        ));
