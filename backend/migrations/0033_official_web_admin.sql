-- 0033: Official Web Admin Console (isolated internal operators, 10-domain
-- encrypted dynamic platform settings with versioned rollback, tenant quotas,
-- workspace suspension, and immutable append-only operator audit logs).

ALTER TABLE workspaces
    ADD COLUMN IF NOT EXISTS suspended_at timestamptz,
    ADD COLUMN IF NOT EXISTS suspended_reason text;

ALTER TABLE files
    ADD COLUMN IF NOT EXISTS storage_backend text,
    ADD COLUMN IF NOT EXISTS storage_endpoint text,
    ADD COLUMN IF NOT EXISTS storage_bucket text;

CREATE INDEX IF NOT EXISTS files_unpinned_storage_idx
    ON files (id)
    WHERE storage_backend IS NULL;

-- 1. Official internal staff accounts (physically separate from customer `users`)
CREATE TABLE IF NOT EXISTS admin_operators (
    id uuid PRIMARY KEY,
    email text NOT NULL,
    display_name text NOT NULL,
    password_hash text NOT NULL,
    role text NOT NULL CHECK (role IN ('owner', 'sre', 'support', 'auditor')),
    passkey_label text,
    token_version integer NOT NULL DEFAULT 1,
    deactivated_at timestamptz,
    last_login_at timestamptz,
    last_login_ip text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS admin_operators_email_lower_idx
    ON admin_operators (lower(email));

CREATE TABLE IF NOT EXISTS admin_web_sessions (
    session_hash text PRIMARY KEY,
    operator_id uuid NOT NULL REFERENCES admin_operators(id) ON DELETE CASCADE,
    csrf_token text NOT NULL,
    peer_ip text,
    user_agent text,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS admin_web_sessions_operator_idx
    ON admin_web_sessions (operator_id);

CREATE INDEX IF NOT EXISTS admin_web_sessions_expires_idx
    ON admin_web_sessions (expires_at);

-- 2. 10-Domain Dynamic Platform Settings (public JSONB + AES-256-GCM secrets)
CREATE TABLE IF NOT EXISTS platform_settings (
    domain text PRIMARY KEY CHECK (domain IN (
        'mail', 'auth', 'oauth', 'push', 'storage',
        'messaging', 'plans', 'ratelimit', 'release', 'ops_self'
    )),
    config_public jsonb NOT NULL DEFAULT '{}'::jsonb,
    secrets_enc bytea,
    secrets_masked jsonb NOT NULL DEFAULT '{}'::jsonb,
    version bigint NOT NULL DEFAULT 1,
    updated_by uuid REFERENCES admin_operators(id) ON DELETE SET NULL,
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS platform_setting_revisions (
    id bigserial PRIMARY KEY,
    domain text NOT NULL,
    version bigint NOT NULL,
    config_public jsonb NOT NULL,
    secrets_enc bytea,
    secrets_masked jsonb NOT NULL DEFAULT '{}'::jsonb,
    operator_id uuid REFERENCES admin_operators(id) ON DELETE SET NULL,
    change_note text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (domain, version)
);

CREATE INDEX IF NOT EXISTS platform_setting_revisions_domain_ver_idx
    ON platform_setting_revisions (domain, version DESC);

-- 3. Tenant Workspace Commercial Quotas & Overrides
CREATE TABLE IF NOT EXISTS workspace_quotas (
    workspace_id uuid PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    plan_tier text NOT NULL DEFAULT 'free'
        CHECK (plan_tier IN ('free', 'pro', 'enterprise', 'official')),
    seat_limit integer CHECK (seat_limit IS NULL OR seat_limit > 0),
    storage_quota_bytes bigint CHECK (storage_quota_bytes IS NULL OR storage_quota_bytes > 0),
    max_upload_bytes bigint CHECK (max_upload_bytes IS NULL OR max_upload_bytes > 0),
    webhook_limit integer CHECK (webhook_limit IS NULL OR webhook_limit >= 0),
    msg_per_min_override integer CHECK (msg_per_min_override IS NULL OR msg_per_min_override > 0),
    updated_at timestamptz NOT NULL DEFAULT now()
);

-- 4. Immutable Append-Only Official Operator Audit Trail
CREATE TABLE IF NOT EXISTS operator_audit_logs (
    id bigserial PRIMARY KEY,
    operator_id uuid REFERENCES admin_operators(id) ON DELETE SET NULL,
    operator_email text NOT NULL,
    operator_role text NOT NULL,
    ticket_id text NOT NULL,
    action text NOT NULL,
    target_type text NOT NULL,
    target_id text NOT NULL,
    reason text NOT NULL,
    diff jsonb NOT NULL DEFAULT '{}'::jsonb,
    peer_ip text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS operator_audit_logs_created_idx
    ON operator_audit_logs (id DESC);

CREATE OR REPLACE FUNCTION forbid_operator_audit_mutation() RETURNS trigger AS $$
BEGIN
    RAISE EXCEPTION 'operator_audit_logs is append-only and cannot be modified or deleted';
END;
$$ LANGUAGE plpgsql;

DROP TRIGGER IF EXISTS operator_audit_immutable ON operator_audit_logs;
CREATE TRIGGER operator_audit_immutable
    BEFORE UPDATE OR DELETE ON operator_audit_logs
    FOR EACH ROW EXECUTE FUNCTION forbid_operator_audit_mutation();

-- 5. Durable Batched Storage Lease GC Tasks
CREATE TABLE IF NOT EXISTS storage_gc_jobs (
    id uuid PRIMARY KEY,
    operator_id uuid REFERENCES admin_operators(id) ON DELETE SET NULL,
    operator_email text NOT NULL,
    status text NOT NULL DEFAULT 'running'
        CHECK (status IN ('running', 'completed', 'partial_failure')),
    candidate_count integer NOT NULL DEFAULT 0,
    reclaimed_count integer NOT NULL DEFAULT 0,
    failed_count integer NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    finished_at timestamptz
);

CREATE TABLE IF NOT EXISTS storage_gc_job_items (
    job_id uuid NOT NULL REFERENCES storage_gc_jobs(id) ON DELETE CASCADE,
    file_id uuid NOT NULL,
    object_key text NOT NULL,
    storage_backend text,
    storage_endpoint text,
    storage_bucket text,
    claim_token uuid,
    claim_expires_at timestamptz,
    deleted_at timestamptz,
    last_error text,
    PRIMARY KEY (job_id, file_id)
);

CREATE INDEX IF NOT EXISTS storage_gc_job_items_pending_idx
    ON storage_gc_job_items (job_id)
    WHERE deleted_at IS NULL;
