-- 0063: Security hardening (platform ban separation, Ops TOTP MFA, four-eyes recovery approvals)

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS platform_deactivated_at TIMESTAMPTZ;

-- Backfill accounts already globally deactivated:
-- 1) accounts deactivated while still holding an active workspace membership, OR
-- 2) accounts whose most recent Ops Console ban/unban audit entry is `user.deactivated`
--    (covering ops-banned users whose workspace memberships were also deactivated).
UPDATE users u
SET platform_deactivated_at = u.deactivated_at
WHERE u.deactivated_at IS NOT NULL
  AND u.platform_deactivated_at IS NULL
  AND (
      EXISTS (
          SELECT 1 FROM memberships m
          WHERE m.user_id = u.id AND m.deactivated_at IS NULL
      )
      OR (
          SELECT l.action
          FROM operator_audit_logs l
          WHERE l.target_type = 'user'
            AND l.target_id = u.id::text
            AND l.action IN ('user.deactivated', 'user.reactivated')
          ORDER BY l.id DESC
          LIMIT 1
      ) = 'user.deactivated'
  );

ALTER TABLE admin_operators
    ADD COLUMN IF NOT EXISTS totp_secret_enc BYTEA,
    ADD COLUMN IF NOT EXISTS totp_enabled_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS totp_last_step BIGINT;

UPDATE admin_operators
SET passkey_label = 'Password Only (MFA Pending)'
WHERE totp_enabled_at IS NULL
  AND passkey_label IN (
      'Bootstrap Seed',
      'WebAuthn / Password Verified',
      'Passkey / Dev Bootstrap',
      'Passkey Pending Enrollment'
  );

CREATE TABLE IF NOT EXISTS operator_recovery_approvals (
    id UUID PRIMARY KEY,
    target_user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    new_email TEXT,
    ticket_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    requested_by UUID NOT NULL REFERENCES admin_operators(id) ON DELETE CASCADE,
    requested_by_email TEXT NOT NULL,
    approved_by UUID REFERENCES admin_operators(id) ON DELETE SET NULL,
    approved_by_email TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected', 'expired')),
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_operator_recovery_approvals_pending
    ON operator_recovery_approvals (status, expires_at DESC)
    WHERE status = 'pending';

CREATE TABLE IF NOT EXISTS operator_suspend_approvals (
    id UUID PRIMARY KEY,
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    ticket_id TEXT NOT NULL,
    reason TEXT NOT NULL,
    requested_by UUID NOT NULL REFERENCES admin_operators(id) ON DELETE CASCADE,
    requested_by_email TEXT NOT NULL,
    approved_by UUID REFERENCES admin_operators(id) ON DELETE SET NULL,
    approved_by_email TEXT,
    status TEXT NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'approved', 'rejected', 'expired')),
    expires_at TIMESTAMPTZ NOT NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    decided_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_operator_suspend_approvals_pending
    ON operator_suspend_approvals (status, expires_at DESC)
    WHERE status = 'pending';

-- Allow transient atomic 'staging' reservation rows in data_import_jobs so concurrent
-- and multi-node preview uploads enforce workspace count and storage quotas atomically
-- before writing archive bytes to object storage.
DO $$
DECLARE
    con_name text;
BEGIN
    SELECT c.conname INTO con_name
    FROM pg_constraint c
    WHERE c.conrelid = 'data_import_jobs'::regclass
      AND c.contype = 'c'
      AND pg_get_constraintdef(c.oid) LIKE '%previewed%'
    LIMIT 1;
    IF con_name IS NOT NULL THEN
        EXECUTE format('ALTER TABLE data_import_jobs DROP CONSTRAINT %I', con_name);
    END IF;
END $$;

ALTER TABLE data_import_jobs
    ADD CONSTRAINT data_import_jobs_status_check
    CHECK (status IN ('staging', 'previewed', 'queued', 'running', 'completed', 'failed', 'canceled', 'rolled_back'));
