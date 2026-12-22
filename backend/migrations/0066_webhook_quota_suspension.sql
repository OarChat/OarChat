-- 0066: Reversible quota-based suspension for incoming webhooks on plan downgrade.
-- Distinguishes temporary quota suspension (`quota_suspended_at`) from explicit
-- manual/emergency deletion (`revoked_at`) so upgrading or renewing a plan
-- automatically restores previously working webhook endpoints.

ALTER TABLE incoming_webhooks
    ADD COLUMN IF NOT EXISTS quota_suspended_at TIMESTAMPTZ;
