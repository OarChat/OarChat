-- Data exports (Zero-Peek workspace migration, public archive, channel export, GDPR personal takeout)
-- and Business SIEM read-only audit stream tokens.

CREATE TABLE data_export_jobs (
    id uuid PRIMARY KEY,
    workspace_id uuid REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid REFERENCES channels(id) ON DELETE SET NULL,
    channel_name text,
    requested_by uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    scope text NOT NULL CHECK (scope IN ('workspace_migration', 'workspace_public', 'channel', 'personal')),
    format text NOT NULL CHECK (format IN ('oar_tar_gz', 'zip_html_jsonl', 'markdown', 'html', 'jsonl', 'json')),
    status text NOT NULL DEFAULT 'queued' CHECK (status IN ('queued', 'running', 'ready', 'failed', 'canceled', 'expired')),
    progress_pct int NOT NULL DEFAULT 0 CHECK (progress_pct >= 0 AND progress_pct <= 100),
    progress_detail text NOT NULL DEFAULT '',
    encrypted boolean NOT NULL DEFAULT false,
    include_attachments boolean NOT NULL DEFAULT true,
    range_days int,
    max_file_bytes bigint,
    file_name text,
    object_key text,
    storage_backend text,
    storage_endpoint text,
    storage_bucket text,
    size_bytes bigint,
    sha256 text,
    message_count bigint NOT NULL DEFAULT 0,
    channel_count bigint NOT NULL DEFAULT 0,
    file_count bigint NOT NULL DEFAULT 0,
    consented_dm_users bigint NOT NULL DEFAULT 0,
    error_message text,
    expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    completed_at timestamptz
);

CREATE INDEX data_export_jobs_ws_created_idx
    ON data_export_jobs (workspace_id, created_at DESC)
    WHERE workspace_id IS NOT NULL;

CREATE INDEX data_export_jobs_user_scope_created_idx
    ON data_export_jobs (requested_by, scope, created_at DESC);

CREATE INDEX data_export_jobs_expiry_idx
    ON data_export_jobs (expires_at)
    WHERE status = 'ready' AND expires_at IS NOT NULL;

CREATE TABLE siem_audit_tokens (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name text NOT NULL,
    token_prefix text NOT NULL,
    token_hash text NOT NULL UNIQUE,
    created_by uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    last_used_at timestamptz,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX siem_audit_tokens_ws_idx
    ON siem_audit_tokens (workspace_id, created_at DESC);
