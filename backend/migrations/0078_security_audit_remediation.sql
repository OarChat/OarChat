-- 0078: Comprehensive security audit remediation schema & backfill fixes.
--
-- Covers:
-- - F-36d9989c81: Enforce at most one OAuth identity per (user_id, provider) on oauth_identities
-- - F-3b614ef03d: Backfill workspace_member_removals from historical audit logs and revoke pre-0064 invites
-- - F-9513283eac: Cancel legacy workspace_migration exports lacking consented_dm_user_ids tracking
-- - X-67fb52a4c1: Persist source_workspace_ids on personal data_export_jobs and cancel untracked legacy jobs
-- - X-a00ae65655: Track consent_revoked_by on data_export_jobs to prevent self-revocation quota resets
-- - X-329236aa4f: Track per-user password-reset OTP failed attempts across challenges
-- - F-aa5d0b9d27: Track reserving user on billing_founding_claims to cap unpaid founding reservations
-- - X-63368d967d: Index unsynced revoked_license_jtis for periodic push-relay retry sweeps
-- - X-3664e02921: Fail-closed backfill of unedited legacy ops_self require_four_eyes_on_suspend=true
-- - Index data_import_batch_items (entity_type, entity_id, created_at DESC, id DESC) for rollback anti-joins

-- 1. F-36d9989c81: Deduplicate any legacy multi-subject OAuth rows for the same (user_id, provider),
--    keeping the earliest linked identity, then enforce UNIQUE (user_id, provider).
DELETE FROM oauth_identities oi
USING (
    SELECT ctid
    FROM (
        SELECT ctid,
               ROW_NUMBER() OVER (
                   PARTITION BY user_id, provider
                   ORDER BY created_at ASC, provider_user_id ASC
               ) AS rn
        FROM oauth_identities
    ) ranked
    WHERE ranked.rn > 1
) dup
WHERE oi.ctid = dup.ctid;

CREATE UNIQUE INDEX IF NOT EXISTS oauth_identities_user_provider_uniq
    ON oauth_identities (user_id, provider);

-- 2. F-3b614ef03d: Backfill workspace_member_removals from historical workspace.member_removed
--    audit entries for users who are no longer active members, and revoke stale pre-0064 invites.
--    Use a MATERIALIZED CTE with CASE-guarded UUID cast so PostgreSQL never evaluates
--    `al.target_id::uuid` against non-UUID rows from other audit actions before filtering.
WITH valid_removals AS MATERIALIZED (
    SELECT
        al.workspace_id,
        CASE
            WHEN al.target_id ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$'
            THEN al.target_id::uuid
            ELSE NULL
        END AS user_id,
        al.created_at,
        al.id,
        al.actor_id
    FROM audit_logs al
    WHERE al.action = 'workspace.member_removed'
      AND al.workspace_id IS NOT NULL
      AND al.target_type = 'user'
      AND al.target_id ~ '^[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}$'
)
INSERT INTO workspace_member_removals (workspace_id, user_id, removed_at, removed_by)
SELECT
    vr.workspace_id,
    vr.user_id,
    MAX(vr.created_at) AS removed_at,
    (ARRAY_AGG(vr.actor_id ORDER BY vr.created_at DESC, vr.id DESC))[1] AS removed_by
FROM valid_removals vr
JOIN workspaces w ON w.id = vr.workspace_id
JOIN users u ON u.id = vr.user_id
WHERE vr.user_id IS NOT NULL
  AND NOT EXISTS (
      SELECT 1
      FROM memberships m
      WHERE m.workspace_id = vr.workspace_id
        AND m.user_id = vr.user_id
  )
GROUP BY vr.workspace_id, vr.user_id
ON CONFLICT (workspace_id, user_id) DO NOTHING;

-- Revoke any unrevoked targeted workspace_invites issued before a backfilled removal tombstone.
UPDATE workspace_invites wi
SET revoked_at = now()
FROM users u
JOIN workspace_member_removals r ON r.user_id = u.id
WHERE wi.workspace_id = r.workspace_id
  AND wi.target_email IS NOT NULL
  AND lower(wi.target_email) = lower(u.email)
  AND wi.revoked_at IS NULL
  AND wi.created_at <= r.removed_at;

-- On upgraded deployments that ran migration 0064 in the past, revoke any still-active
-- pre-0064 invites that could allow unlogged pre-0064 removals to rejoin without a tombstone.
DO $$
DECLARE
    m64_installed timestamptz;
BEGIN
    IF to_regclass('_sqlx_migrations') IS NOT NULL THEN
        SELECT installed_on
        INTO m64_installed
        FROM _sqlx_migrations
        WHERE version = 64
        LIMIT 1;

        IF m64_installed IS NOT NULL THEN
            UPDATE workspace_invites
            SET revoked_at = now()
            WHERE revoked_at IS NULL
              AND created_at < m64_installed - interval '1 second';
        END IF;
    END IF;
END $$;

-- 3. F-9513283eac: Cancel legacy workspace_migration exports that included DMs before
--    consented_dm_user_ids tracking existed (fail closed).
UPDATE data_export_jobs
SET status = 'canceled',
    error_message = COALESCE(error_message, 'consent_tracking_required'),
    completed_at = COALESCE(completed_at, now())
WHERE scope = 'workspace_migration'
  AND status IN ('queued', 'running', 'ready')
  AND consented_dm_users > 0
  AND cardinality(consented_dm_user_ids) = 0;

-- 4. X-67fb52a4c1 & X-a00ae65655: Track source_workspace_ids for personal exports and
--    consent_revoked_by for DM consent cancellations.
ALTER TABLE data_export_jobs
    ADD COLUMN IF NOT EXISTS source_workspace_ids UUID[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS consent_revoked_by UUID REFERENCES users(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_data_export_jobs_personal_source_ws
    ON data_export_jobs USING GIN (source_workspace_ids)
    WHERE scope = 'personal' AND status IN ('queued', 'running', 'ready');

-- Fail closed for pre-0078 personal exports that included messages, files, or channels
-- without tracked source workspaces (matching `authorize_export_access`).
UPDATE data_export_jobs
SET status = 'canceled',
    error_message = COALESCE(error_message, 'workspace_membership_tracking_required'),
    completed_at = COALESCE(completed_at, now())
WHERE scope = 'personal'
  AND status IN ('queued', 'running', 'ready')
  AND (message_count > 0 OR file_count > 0 OR channel_count > 0)
  AND cardinality(source_workspace_ids) = 0;

-- 5. X-329236aa4f: Persist password-reset OTP failed attempt budget across newly issued challenges.
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS reset_otp_failed_attempts INTEGER NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS reset_otp_window_started_at TIMESTAMPTZ;

-- 6. F-aa5d0b9d27: Track reserving principal on billing_founding_claims so one user cannot
--    exhaust scarce founding slots with unpaid checkout sessions.
ALTER TABLE billing_founding_claims
    ADD COLUMN IF NOT EXISTS reserved_by_user_id UUID REFERENCES users(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS idx_billing_founding_claims_user_reserved
    ON billing_founding_claims (environment, reserved_by_user_id, status, reserved_until)
    WHERE reserved_by_user_id IS NOT NULL;

-- 7. X-63368d967d: Fast lookup of unsynced license revocations for durable relay retry sweeps.
CREATE INDEX IF NOT EXISTS idx_revoked_license_jtis_unsynced
    ON revoked_license_jtis (revoked_at ASC)
    WHERE synced_to_relay_at IS NULL;

-- 8. X-3664e02921: Upgrade unedited legacy bootstrap `ops_self` rows (`version = 1` with no
--    operator revision) from the old fail-open default (`require_four_eyes_on_suspend = false`)
--    to fail-closed (`true`), while preserving any explicit operator override (`version > 1` or
--    an operator-authored revision).
UPDATE platform_settings ps
SET config_public = jsonb_set(
        COALESCE(ps.config_public, '{}'::jsonb),
        '{require_four_eyes_on_suspend}',
        'true'::jsonb,
        true
    ),
    updated_at = now()
WHERE ps.domain = 'ops_self'
  AND ps.version <= 1
  AND COALESCE((ps.config_public->>'require_four_eyes_on_suspend')::boolean, false) = false
  AND NOT EXISTS (
      SELECT 1
      FROM platform_setting_revisions r
      WHERE r.domain = 'ops_self'
        AND r.operator_id IS NOT NULL
  );

UPDATE platform_setting_revisions r
SET config_public = jsonb_set(
        COALESCE(r.config_public, '{}'::jsonb),
        '{require_four_eyes_on_suspend}',
        'true'::jsonb,
        true
    )
WHERE r.domain = 'ops_self'
  AND r.version <= 1
  AND r.operator_id IS NULL
  AND COALESCE((r.config_public->>'require_four_eyes_on_suspend')::boolean, false) = false
  AND NOT EXISTS (
      SELECT 1
      FROM platform_setting_revisions r2
      WHERE r2.domain = 'ops_self'
        AND r2.operator_id IS NOT NULL
  );

-- 9. X-9d6fa0b90b & X-2fef711017: Track credential/session revocation timestamp on `users`
--    and creation timestamp on `oauth_login_attempts` so in-flight OAuth callbacks or handoffs
--    started before a password change, password reset, recovery rebind, or session revocation
--    cannot redeem or auto-relink after the revocation completes.
ALTER TABLE users
    ADD COLUMN IF NOT EXISTS auth_revoked_at TIMESTAMPTZ;

ALTER TABLE oauth_login_attempts
    ADD COLUMN IF NOT EXISTS created_at TIMESTAMPTZ NOT NULL DEFAULT clock_timestamp();

-- 10. Support indexed anti-join probes for `rollback_batch_entities_tx` (`SQL_NO_NEWER_*`)
--     so batch rollbacks do not sequentially scan `data_import_batch_items` while holding
--     `channels FOR UPDATE` row locks.
CREATE INDEX IF NOT EXISTS data_import_batch_items_entity_lookup_idx
    ON data_import_batch_items (entity_type, entity_id, created_at DESC, id DESC)
    WHERE entity_id IS NOT NULL;
