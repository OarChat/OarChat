-- 0064: Security audit remediation schema changes
-- Covers:
-- - H1 / M38: Purge unbound pre-0043 legacy push_devices rows lacking session metadata
-- - H2 / H3: Workspace member removal tombstones so removed members cannot rejoin via old invites
-- - H7 / H8 / M37 / P1: Session-bound Ops Console MFA verification, token_version, and session-scoped pending TOTP secret
-- - M25 / M26: Persist consented DM/private participant user IDs on data_export_jobs for live consent revocation
-- - M32: Track client_ip on oauth_login_attempts for per-IP active-attempt caps
-- - P2: Track whether a push device registration proved refresh-token ownership

-- H1 / M38: Remove legacy push devices that have neither a managed session nor complete stateless session metadata.
DELETE FROM push_devices
WHERE session_id IS NULL
  AND (
      session_token_hash IS NULL
      OR session_token_version IS NULL
      OR session_expires_at IS NULL
  );

-- H2 / H3: Persist explicit workspace removal tombstones so hard-deleted memberships cannot rejoin via retained invites.
CREATE TABLE IF NOT EXISTS workspace_member_removals (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    removed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    removed_by UUID REFERENCES users(id) ON DELETE SET NULL,
    PRIMARY KEY (workspace_id, user_id)
);

CREATE INDEX IF NOT EXISTS idx_workspace_member_removals_user
    ON workspace_member_removals (user_id, workspace_id);

-- H7 / H8 / M37 / P1: Bind MFA verification, operator token_version, and pending TOTP enrollment secret to individual admin_web_sessions.
ALTER TABLE admin_web_sessions
    ADD COLUMN IF NOT EXISTS mfa_verified_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS token_version INTEGER NOT NULL DEFAULT 1,
    ADD COLUMN IF NOT EXISTS pending_totp_secret_enc BYTEA;

UPDATE admin_web_sessions s
SET token_version = o.token_version
FROM admin_operators o
WHERE o.id = s.operator_id
  AND s.token_version <> o.token_version;

-- M25 / M26: Record consented DM/private participant user IDs included in a workspace migration export.
ALTER TABLE data_export_jobs
    ADD COLUMN IF NOT EXISTS consented_dm_user_ids UUID[] NOT NULL DEFAULT '{}';

CREATE INDEX IF NOT EXISTS idx_data_export_jobs_consented_dm_users
    ON data_export_jobs USING GIN (consented_dm_user_ids)
    WHERE scope = 'workspace_migration' AND status IN ('queued', 'running', 'ready');

-- M32: Attribute pending OAuth login attempts to client IP for per-IP active attempt caps.
ALTER TABLE oauth_login_attempts
    ADD COLUMN IF NOT EXISTS client_ip TEXT;

CREATE INDEX IF NOT EXISTS idx_oauth_login_attempts_ip_exp
    ON oauth_login_attempts (client_ip, expires_at DESC)
    WHERE client_ip IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_oauth_login_attempts_challenge_exp
    ON oauth_login_attempts (client_challenge, expires_at DESC);

-- P2: Track whether a push device registration proved refresh-token ownership (required to extend across refresh rotation).
ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS refresh_bound BOOLEAN NOT NULL DEFAULT FALSE;
