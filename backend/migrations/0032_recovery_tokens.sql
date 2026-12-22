-- Distinguish operator-issued recovery tokens (`kind = 'recovery'`) from
-- self-service password reset tokens (`kind = 'reset'`), track whether
-- self-service email password reset / Google email linking is blocked
-- independently of `password_hash`, record the operator-designated replacement
-- email allowed to lift that block, and bind all email tokens (`verify`,
-- `reset`, `recovery`) to the recipient address and user `email_version` they
-- were minted for.
--
-- DEPLOYMENT CUTOVER REQUIREMENT:
-- Stop/drain all pre-0032 backend nodes (HTTP API + mail outbox workers) BEFORE
-- applying this migration and before using operator email recovery / rebinding.
-- Older nodes do not enforce `email_reset_blocked`, `recovery_email`, or token
-- email/version bindings and cannot insert `target_email`/`email_version` once
-- the NOT NULL constraints below are active.
ALTER TABLE email_tokens
    DROP CONSTRAINT IF EXISTS email_tokens_kind_check,
    ADD CONSTRAINT email_tokens_kind_check CHECK (kind IN ('verify', 'reset', 'recovery')),
    ADD COLUMN IF NOT EXISTS target_email TEXT,
    ADD COLUMN IF NOT EXISTS email_version INTEGER;

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS email_reset_blocked boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS recovery_email TEXT,
    ADD COLUMN IF NOT EXISTS email_version INTEGER NOT NULL DEFAULT 1;

-- Block ALL legacy GitHub-only passwordless accounts regardless of historical
-- `email_verified` state: after GitHub OAuth removal, reassigned corporate
-- mailboxes must not take over these accounts via password reset or Google
-- auto-linking.
UPDATE users u
SET email_reset_blocked = true
WHERE u.password_hash = '!oauth'
  AND EXISTS (
      SELECT 1 FROM oauth_identities oi
      WHERE oi.user_id = u.id AND oi.provider = 'github'
  )
  AND NOT EXISTS (
      SELECT 1 FROM oauth_identities oi
      WHERE oi.user_id = u.id AND oi.provider = 'google'
  );

-- Backfill pre-cutover historical tokens before enforcing NOT NULL so existing
-- in-flight tokens stay bound to their pre-cutover recipient & email_version,
-- while any legacy 5-column INSERT from an undrained old node is rejected by
-- PostgreSQL rather than silently bound to a rebound email.
UPDATE email_tokens et
SET target_email = lower(u.email),
    email_version = u.email_version
FROM users u
WHERE et.user_id = u.id
  AND (et.target_email IS NULL OR et.email_version IS NULL);

ALTER TABLE email_tokens
    ALTER COLUMN target_email SET NOT NULL,
    ALTER COLUMN email_version SET NOT NULL;

-- Purge any pre-cutover in-flight GitHub OAuth handoff attempts so disabled
-- GitHub sessions can never be exchanged after upgrading.
DELETE FROM oauth_login_attempts WHERE provider = 'github';
