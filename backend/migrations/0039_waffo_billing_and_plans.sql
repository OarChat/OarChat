-- 0039: Phase 1 Commercialization — Cloud Free/Team/Business plans, unlimited seats,
-- feature entitlements, extra storage add-on packs (+100GB), and Waffo Pancake
-- Test/Prod billing (encrypted Admin Console config domain, subscriptions,
-- checkout sessions, and idempotent webhook inbox).

-- 1. Extend platform_settings domain allowlist with `billing` (Waffo credentials & catalog)
ALTER TABLE platform_settings
    DROP CONSTRAINT IF EXISTS platform_settings_domain_check;

ALTER TABLE platform_settings
    ADD CONSTRAINT platform_settings_domain_check
    CHECK (domain IN (
        'mail', 'auth', 'oauth', 'push', 'storage',
        'messaging', 'plans', 'ratelimit', 'release', 'ops_self', 'billing'
    ));

-- 2. Upgrade workspace_quotas to support Cloud Free / Team / Business alongside
-- legacy aliases (pro / enterprise / official), extra +100GB storage packs,
-- founding lock status, and optional per-workspace entitlement overrides.
ALTER TABLE workspace_quotas
    DROP CONSTRAINT IF EXISTS workspace_quotas_plan_tier_check;

ALTER TABLE workspace_quotas
    ADD CONSTRAINT workspace_quotas_plan_tier_check
    CHECK (plan_tier IN ('free', 'team', 'business', 'pro', 'enterprise', 'official'));

ALTER TABLE workspace_quotas
    ADD COLUMN IF NOT EXISTS extra_storage_packs integer NOT NULL DEFAULT 0
        CHECK (extra_storage_packs >= 0),
    ADD COLUMN IF NOT EXISTS founding_lock boolean NOT NULL DEFAULT false,
    ADD COLUMN IF NOT EXISTS entitlements_override jsonb;

-- 3. Active & historical workspace subscriptions (base plan + +100GB storage add-ons)
CREATE TABLE IF NOT EXISTS workspace_subscriptions (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    provider text NOT NULL DEFAULT 'waffo' CHECK (provider IN ('waffo', 'manual')),
    environment text NOT NULL DEFAULT 'test' CHECK (environment IN ('test', 'prod')),
    kind text NOT NULL DEFAULT 'plan' CHECK (kind IN ('plan', 'storage_addon')),
    plan_tier text NOT NULL CHECK (plan_tier IN ('free', 'team', 'business')),
    billing_period text NOT NULL DEFAULT 'monthly' CHECK (billing_period IN ('monthly', 'yearly')),
    status text NOT NULL CHECK (status IN ('pending', 'active', 'canceling', 'past_due', 'canceled', 'expired')),
    waffo_order_id text NOT NULL,
    waffo_product_id text,
    waffo_product_name text,
    buyer_email text,
    buyer_identity text,
    currency text NOT NULL DEFAULT 'USD',
    amount_display text,
    founding_lock boolean NOT NULL DEFAULT false,
    storage_packs integer NOT NULL DEFAULT 0 CHECK (storage_packs >= 0),
    current_period_start timestamptz,
    current_period_end timestamptz,
    canceled_at timestamptz,
    pending_plan_tier text CHECK (pending_plan_tier IS NULL OR pending_plan_tier IN ('free', 'team', 'business')),
    pending_plan_effective_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE (provider, environment, waffo_order_id)
);

CREATE INDEX IF NOT EXISTS workspace_subscriptions_ws_kind_status_idx
    ON workspace_subscriptions (workspace_id, kind, status);

CREATE INDEX IF NOT EXISTS workspace_subscriptions_buyer_idx
    ON workspace_subscriptions (buyer_identity)
    WHERE buyer_identity IS NOT NULL;

-- 4. Tracked checkout sessions initiated from OarChat workspaces
CREATE TABLE IF NOT EXISTS billing_checkout_sessions (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    actor_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    provider text NOT NULL DEFAULT 'waffo',
    environment text NOT NULL DEFAULT 'test' CHECK (environment IN ('test', 'prod')),
    kind text NOT NULL CHECK (kind IN ('plan', 'plan_change', 'storage_addon')),
    target_plan_tier text NOT NULL CHECK (target_plan_tier IN ('team', 'business')),
    billing_period text NOT NULL CHECK (billing_period IN ('monthly', 'yearly')),
    founding_lock boolean NOT NULL DEFAULT false,
    storage_packs integer NOT NULL DEFAULT 0 CHECK (storage_packs >= 0),
    waffo_session_id text NOT NULL,
    waffo_product_id text NOT NULL,
    waffo_coupon_id text,
    merchant_external_id text NOT NULL UNIQUE,
    origin_order_id text,
    checkout_url text NOT NULL,
    buyer_email text NOT NULL,
    buyer_identity text NOT NULL,
    status text NOT NULL DEFAULT 'open' CHECK (status IN ('open', 'completed', 'expired')),
    waffo_order_id text,
    expires_at timestamptz NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS billing_checkout_sessions_ws_created_idx
    ON billing_checkout_sessions (workspace_id, created_at DESC);

CREATE INDEX IF NOT EXISTS billing_checkout_sessions_waffo_session_idx
    ON billing_checkout_sessions (waffo_session_id);

-- 5. Idempotent Waffo webhook inbox keyed by (provider, environment, store_id, event_type, event_id)
CREATE TABLE IF NOT EXISTS billing_webhook_events (
    id bigserial PRIMARY KEY,
    provider text NOT NULL DEFAULT 'waffo',
    environment text NOT NULL CHECK (environment IN ('test', 'prod')),
    store_id text NOT NULL,
    event_type text NOT NULL,
    event_id text NOT NULL,
    waffo_order_id text,
    workspace_id uuid REFERENCES workspaces(id) ON DELETE SET NULL,
    payload jsonb NOT NULL,
    status text NOT NULL DEFAULT 'processed' CHECK (status IN ('processed', 'ignored', 'failed')),
    error_message text,
    received_at timestamptz NOT NULL DEFAULT now(),
    processed_at timestamptz,
    UNIQUE (provider, environment, store_id, event_type, event_id)
);

CREATE INDEX IF NOT EXISTS billing_webhook_events_ws_idx
    ON billing_webhook_events (workspace_id, id DESC)
    WHERE workspace_id IS NOT NULL;
