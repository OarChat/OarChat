-- 0068: Wave 1 Commercialization — Workspace Billing Lifecycle (14-day Cloud Team trial,
-- 7-day past_due grace period, read-only frozen state, 83d cleanup warning / 90d storage cleanup,
-- verified sponsored tier), extended Waffo SKU catalog (including self-hosted licenses),
-- and billing lifecycle notification mail kinds.

-- 1. Extend workspace_quotas with lifecycle state machine, timestamps, and sponsorship metadata.
--    Default `lifecycle_status` is `'active'` so existing workspaces and non-billing setups
--    remain fully writable unless explicitly transitioned or created under `cloud_trial_enforced`.
ALTER TABLE workspace_quotas
    ADD COLUMN IF NOT EXISTS lifecycle_status TEXT NOT NULL DEFAULT 'active'
        CHECK (lifecycle_status IN (
            'trialing',
            'active',
            'grace_period',
            'read_only_frozen',
            'sponsored'
        )),
    ADD COLUMN IF NOT EXISTS trial_ends_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS grace_ends_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS frozen_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS cleanup_warned_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS storage_cleaned_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS sponsored_reason TEXT,
    ADD COLUMN IF NOT EXISTS sponsored_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS sponsored_by UUID REFERENCES admin_operators(id) ON DELETE SET NULL;

ALTER TABLE workspace_quotas
    DROP CONSTRAINT IF EXISTS workspace_quotas_plan_source_check;

ALTER TABLE workspace_quotas
    ADD CONSTRAINT workspace_quotas_plan_source_check
    CHECK (plan_source IN ('system', 'manual', 'waffo', 'sponsored'));

CREATE INDEX IF NOT EXISTS idx_workspace_quotas_lifecycle_sweep
    ON workspace_quotas (lifecycle_status, trial_ends_at, grace_ends_at, frozen_at);

-- 2. Extend Waffo subscription & checkout constraints for self-hosted commercial license SKUs.
ALTER TABLE workspace_subscriptions
    DROP CONSTRAINT IF EXISTS workspace_subscriptions_kind_check,
    ADD CONSTRAINT workspace_subscriptions_kind_check
        CHECK (kind IN ('plan', 'storage_addon', 'self_hosted_license'));

ALTER TABLE workspace_subscriptions
    DROP CONSTRAINT IF EXISTS workspace_subscriptions_plan_tier_check,
    ADD CONSTRAINT workspace_subscriptions_plan_tier_check
        CHECK (plan_tier IN (
            'free',
            'team',
            'business',
            'self_hosted_pro',
            'self_hosted_business'
        ));

ALTER TABLE billing_checkout_sessions
    DROP CONSTRAINT IF EXISTS billing_checkout_sessions_kind_check,
    ADD CONSTRAINT billing_checkout_sessions_kind_check
        CHECK (kind IN ('plan', 'plan_change', 'storage_addon', 'self_hosted_license'));

ALTER TABLE billing_checkout_sessions
    DROP CONSTRAINT IF EXISTS billing_checkout_sessions_target_plan_tier_check,
    ADD CONSTRAINT billing_checkout_sessions_target_plan_tier_check
        CHECK (target_plan_tier IN (
            'team',
            'business',
            'self_hosted_pro',
            'self_hosted_business'
        ));

-- 3. Extend mail_outbox.kind to support billing lifecycle notifications.
ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check,
    ADD CONSTRAINT mail_outbox_kind_check
        CHECK (kind IN (
            'password_reset',
            'verify',
            'workspace_invite',
            'password_changed_notice',
            'export_consent_reminder',
            'workspace_migration_notice',
            'billing_trial_expired',
            'billing_grace_period',
            'billing_cleanup_warning'
        ));

-- 4. Index external email invites by workspace + timestamp for fast 24h trial invite rate checks.
CREATE INDEX IF NOT EXISTS idx_workspace_invites_ws_email_created
    ON workspace_invites (workspace_id, created_at DESC)
    WHERE target_email IS NOT NULL;
