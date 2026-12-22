-- Workspace Invites v2:
-- 1. Store AEAD-encrypted invite code (`code_ciphertext`) alongside `code_hash`
--    so workspace owners/admins can re-copy links/codes and render QR codes
--    without ever storing plaintext secrets in the database.
-- 2. Support email-targeted direct invites (`target_email`, `note`, `last_sent_at`)
--    so teams can send personalized single-use invitations via the existing
--    persistent `mail_outbox` worker and track/resend/revoke pending invites.
ALTER TABLE workspace_invites
    ADD COLUMN IF NOT EXISTS code_ciphertext bytea,
    ADD COLUMN IF NOT EXISTS target_email text,
    ADD COLUMN IF NOT EXISTS note text,
    ADD COLUMN IF NOT EXISTS last_sent_at timestamptz;

CREATE INDEX IF NOT EXISTS workspace_invites_ws_target_email_idx
    ON workspace_invites (workspace_id, lower(target_email))
    WHERE target_email IS NOT NULL AND revoked_at IS NULL;

-- Extend persistent mail_outbox to deliver workspace invitation emails cleanly
-- alongside password reset and email verification jobs. `payload` carries only
-- non-secret delivery context (e.g. inviter display name); invite codes are
-- decrypted from `workspace_invites.code_ciphertext` at delivery time.
ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check;

ALTER TABLE mail_outbox
    ADD CONSTRAINT mail_outbox_kind_check
    CHECK (kind IN ('password_reset', 'verify', 'workspace_invite'));

ALTER TABLE mail_outbox
    ADD COLUMN IF NOT EXISTS invite_id uuid REFERENCES workspace_invites(id) ON DELETE CASCADE,
    ADD COLUMN IF NOT EXISTS payload jsonb;

CREATE INDEX IF NOT EXISTS mail_outbox_invite_idx
    ON mail_outbox (invite_id)
    WHERE invite_id IS NOT NULL;
