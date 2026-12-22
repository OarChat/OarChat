-- Multi-platform workspace data imports (Slack, Mattermost, Zulip, Rocket.Chat, Discord, OarChat)
-- with zero-write dry-run previews and 24-hour batch-precision rollback tracking.

CREATE TABLE data_import_jobs (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    requested_by uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    source text NOT NULL CHECK (source IN ('slack', 'mattermost', 'zulip', 'rocketchat', 'discord', 'oarchat')),
    file_name text NOT NULL,
    file_size_bytes bigint NOT NULL DEFAULT 0,
    object_key text,
    storage_backend text,
    storage_endpoint text,
    storage_bucket text,
    status text NOT NULL CHECK (status IN ('previewed', 'queued', 'running', 'completed', 'failed', 'canceled', 'rolled_back')),
    progress_pct integer NOT NULL DEFAULT 0 CHECK (progress_pct >= 0 AND progress_pct <= 100),
    stage text NOT NULL DEFAULT 'parsing',
    progress_detail text,
    total_channels bigint NOT NULL DEFAULT 0,
    imported_channels bigint NOT NULL DEFAULT 0,
    merged_channels bigint NOT NULL DEFAULT 0,
    total_users bigint NOT NULL DEFAULT 0,
    matched_users bigint NOT NULL DEFAULT 0,
    placeholder_users bigint NOT NULL DEFAULT 0,
    total_messages bigint NOT NULL DEFAULT 0,
    imported_messages bigint NOT NULL DEFAULT 0,
    imported_threads bigint NOT NULL DEFAULT 0,
    total_files bigint NOT NULL DEFAULT 0,
    imported_files bigint NOT NULL DEFAULT 0,
    skipped_files bigint NOT NULL DEFAULT 0,
    warnings jsonb NOT NULL DEFAULT '[]'::jsonb,
    preview_json jsonb,
    options_json jsonb,
    report_json jsonb,
    error_message text,
    rollback_expires_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    started_at timestamptz,
    completed_at timestamptz,
    rolled_back_at timestamptz
);

CREATE INDEX data_import_jobs_ws_created_idx
    ON data_import_jobs (workspace_id, created_at DESC);

CREATE INDEX data_import_jobs_status_rollback_idx
    ON data_import_jobs (status, rollback_expires_at)
    WHERE rollback_expires_at IS NOT NULL;

CREATE TABLE data_import_batch_items (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    job_id uuid NOT NULL REFERENCES data_import_jobs(id) ON DELETE CASCADE,
    entity_type text NOT NULL CHECK (entity_type IN ('category', 'channel', 'channel_member', 'message', 'file', 'user', 'membership', 'reaction', 'pin')),
    entity_id uuid,
    composite_key text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX data_import_batch_items_job_type_idx
    ON data_import_batch_items (job_id, entity_type);
