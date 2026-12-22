-- Password-change email OTP verification & post-change security notice support:
-- 1. Extend `email_tokens.kind` to allow `'password_change'` 6-digit single-use
--    OTPs and track failed verification `attempts` so a code auto-invalidates
--    after 5 wrong tries.
-- 2. Extend `mail_outbox.kind` to allow `'password_changed_notice'` for async
--    post-change / post-reset security notification emails.

ALTER TABLE email_tokens
    DROP CONSTRAINT IF EXISTS email_tokens_kind_check,
    ADD CONSTRAINT email_tokens_kind_check
        CHECK (kind IN ('verify', 'reset', 'recovery', 'password_change')),
    ADD COLUMN IF NOT EXISTS attempts integer NOT NULL DEFAULT 0;

ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check,
    ADD CONSTRAINT mail_outbox_kind_check
        CHECK (kind IN ('password_reset', 'verify', 'workspace_invite', 'password_changed_notice'));
