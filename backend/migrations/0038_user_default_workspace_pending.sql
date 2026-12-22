ALTER TABLE users
    ADD COLUMN IF NOT EXISTS default_workspace_pending BOOLEAN NOT NULL DEFAULT FALSE;

UPDATE users u
SET default_workspace_pending = TRUE
WHERE u.email_verified = FALSE
  AND u.deactivated_at IS NULL
  AND NOT EXISTS (
      SELECT 1 FROM memberships m WHERE m.user_id = u.id
  )
  AND NOT EXISTS (
      SELECT 1 FROM pending_invite_acceptances p WHERE p.user_id = u.id
  );
