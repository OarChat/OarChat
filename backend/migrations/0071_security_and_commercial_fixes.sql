-- 0071: Security & Commercialization Audit Fixes
--
-- 1. Enterprise SSO DNS TXT domain ownership verification & PKCE one-time handoff columns.
-- 2. Wave 4 lookup indexes (SSO domains GIN, SCIM group members user_id, expiry sweep indexes).
-- 3. Push Relay Addon (`push_relay_addon`) license tier, active-only order uniqueness,
--    pending_plan_tier CHECK alignment, and `license_issued` mail outbox kind.

-- 1. Enterprise SSO domain verification & PKCE handoff state
ALTER TABLE workspace_sso_configs
    ADD COLUMN IF NOT EXISTS verified_email_domains TEXT[] NOT NULL DEFAULT '{}'::text[],
    ADD COLUMN IF NOT EXISTS domain_verification_token TEXT NOT NULL DEFAULT '';

ALTER TABLE sso_auth_attempts
    ADD COLUMN IF NOT EXISTS client_challenge TEXT,
    ADD COLUMN IF NOT EXISTS client_kind TEXT NOT NULL DEFAULT 'api',
    ADD COLUMN IF NOT EXISTS handoff_hash TEXT,
    ADD COLUMN IF NOT EXISTS verified_email TEXT,
    ADD COLUMN IF NOT EXISTS verified_display_name TEXT,
    ADD COLUMN IF NOT EXISTS failed_attempts INTEGER NOT NULL DEFAULT 0;

-- Allow native desktop/mobile client_kind on OAuth login attempts (P0-1)
DO $$
DECLARE
    con_name text;
BEGIN
    FOR con_name IN
        SELECT c.conname
        FROM pg_constraint c
        WHERE c.conrelid = 'oauth_login_attempts'::regclass
          AND c.contype = 'c'
          AND pg_get_constraintdef(c.oid) ILIKE '%client_kind%'
    LOOP
        EXECUTE format('ALTER TABLE oauth_login_attempts DROP CONSTRAINT IF EXISTS %I', con_name);
    END LOOP;
END $$;

ALTER TABLE oauth_login_attempts
    ADD CONSTRAINT oauth_login_attempts_client_kind_chk
        CHECK (client_kind IN ('manual', 'native', 'web'));

-- 2. Missing indexes for Wave 4 tables & periodic expiry cleanup
CREATE INDEX IF NOT EXISTS idx_workspace_sso_configs_email_domains_gin
    ON workspace_sso_configs USING GIN (email_domains);

CREATE INDEX IF NOT EXISTS idx_workspace_scim_group_members_user
    ON workspace_scim_group_members (user_id);

CREATE INDEX IF NOT EXISTS idx_guest_magic_links_expires
    ON guest_magic_links (expires_at);

CREATE INDEX IF NOT EXISTS idx_saml_consumed_assertions_expires
    ON saml_consumed_assertions (expires_at);

-- 3. Commercial license & Waffo billing constraint alignment for `$9/mo` Push Relay Pack
ALTER TABLE issued_licenses
    DROP CONSTRAINT IF EXISTS issued_licenses_tier_check,
    ADD CONSTRAINT issued_licenses_tier_check
        CHECK (tier IN ('push_relay_addon', 'self_hosted_pro', 'self_hosted_business'));

DROP INDEX IF EXISTS idx_issued_licenses_order_id_unique;
CREATE UNIQUE INDEX IF NOT EXISTS idx_issued_licenses_active_order_id_unique
    ON issued_licenses (order_id)
    WHERE order_id IS NOT NULL AND revoked_at IS NULL;

ALTER TABLE workspace_subscriptions
    DROP CONSTRAINT IF EXISTS workspace_subscriptions_plan_tier_check,
    ADD CONSTRAINT workspace_subscriptions_plan_tier_check
        CHECK (plan_tier IN (
            'free',
            'team',
            'business',
            'push_relay_addon',
            'self_hosted_pro',
            'self_hosted_business'
        )),
    DROP CONSTRAINT IF EXISTS workspace_subscriptions_pending_plan_tier_check,
    ADD CONSTRAINT workspace_subscriptions_pending_plan_tier_check
        CHECK (
            pending_plan_tier IS NULL OR pending_plan_tier IN (
                'free',
                'team',
                'business',
                'push_relay_addon',
                'self_hosted_pro',
                'self_hosted_business'
            )
        );

ALTER TABLE billing_checkout_sessions
    DROP CONSTRAINT IF EXISTS billing_checkout_sessions_target_plan_tier_check,
    ADD CONSTRAINT billing_checkout_sessions_target_plan_tier_check
        CHECK (target_plan_tier IN (
            'team',
            'business',
            'push_relay_addon',
            'self_hosted_pro',
            'self_hosted_business'
        ));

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
            'billing_cleanup_warning',
            'push_relay_quota_exceeded',
            'guest_magic_link',
            'license_issued'
        ));
