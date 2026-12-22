-- Phase 1 Billing Hardening:
-- 1. Preserve manual admin-assigned workspace plans (`plan_source`) so storage add-on
--    webhooks never downgrade manually provisioned Pro / Enterprise / Official workspaces.
-- 2. Track subscription event ordering (`last_event_at`, `last_event_type`,
--    `superseded_by_order_id`) and terminal `replaced` status so out-of-order / delayed
--    webhooks cannot overwrite newer subscription states or resurrect replaced orders.
-- 3. Track per-environment Founding Lock claims & reservations (`billing_founding_claims`)
--    so concurrent checkouts cannot oversell the cap and cancellations do not leak slots.
-- 4. Allow `'pending'` / `'failed'` checkout session states to serialize concurrent
--    base-plan checkouts before a second Waffo order can be opened.
-- 5. Migrate legacy Domain 07 (`plans`) `pro`/`enterprise` templates into `team`/`business`
--    and bump untouched legacy Domain 05 (`storage`) default `max_file_size_mb = 100` to `512`.

ALTER TABLE workspace_quotas
    ADD COLUMN IF NOT EXISTS plan_source TEXT NOT NULL DEFAULT 'system'
        CHECK (plan_source IN ('system', 'manual', 'waffo'));

-- Backfill existing paid workspaces: workspaces with an active/canceling/past_due Waffo
-- base plan belong to `'waffo'`; other non-free workspaces were manually granted by ops.
UPDATE workspace_quotas wq
SET plan_source = 'waffo'
WHERE EXISTS (
    SELECT 1
    FROM workspace_subscriptions ws
    WHERE ws.workspace_id = wq.workspace_id
      AND ws.provider = 'waffo'
      AND ws.kind = 'plan'
      AND ws.status IN ('active', 'canceling', 'past_due')
);

UPDATE workspace_quotas wq
SET plan_source = 'manual'
WHERE wq.plan_source = 'system'
  AND wq.plan_tier <> 'free';

ALTER TABLE workspace_subscriptions
    ADD COLUMN IF NOT EXISTS last_event_at TIMESTAMPTZ,
    ADD COLUMN IF NOT EXISTS last_event_type TEXT,
    ADD COLUMN IF NOT EXISTS superseded_by_order_id TEXT;

ALTER TABLE workspace_subscriptions
    DROP CONSTRAINT IF EXISTS workspace_subscriptions_status_check;

ALTER TABLE workspace_subscriptions
    ADD CONSTRAINT workspace_subscriptions_status_check
    CHECK (status IN ('active', 'canceling', 'past_due', 'canceled', 'replaced'));

ALTER TABLE billing_checkout_sessions
    DROP CONSTRAINT IF EXISTS billing_checkout_sessions_status_check;

ALTER TABLE billing_checkout_sessions
    ADD CONSTRAINT billing_checkout_sessions_status_check
    CHECK (status IN ('pending', 'open', 'completed', 'expired', 'failed'));

CREATE INDEX IF NOT EXISTS idx_billing_checkout_open_plan
    ON billing_checkout_sessions (workspace_id, environment, kind, status, expires_at DESC);

CREATE TABLE IF NOT EXISTS billing_founding_claims (
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    environment TEXT NOT NULL CHECK (environment IN ('test', 'prod')),
    status TEXT NOT NULL CHECK (status IN ('reserved', 'claimed')),
    checkout_session_id UUID REFERENCES billing_checkout_sessions(id) ON DELETE SET NULL,
    waffo_order_id TEXT,
    reserved_until TIMESTAMPTZ,
    claimed_at TIMESTAMPTZ,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (workspace_id, environment)
);

CREATE INDEX IF NOT EXISTS idx_billing_founding_claims_env_status
    ON billing_founding_claims (environment, status, reserved_until);

INSERT INTO billing_founding_claims (
    workspace_id, environment, status, waffo_order_id, claimed_at, created_at, updated_at
)
SELECT DISTINCT ON (workspace_id, environment)
    workspace_id,
    environment,
    'claimed',
    waffo_order_id,
    COALESCE(created_at, now()),
    COALESCE(created_at, now()),
    now()
FROM workspace_subscriptions
WHERE founding_lock = true
ORDER BY workspace_id, environment, created_at ASC
ON CONFLICT (workspace_id, environment) DO NOTHING;

-- Migrate legacy Domain 07 (`plans`) rows that only have `pro`/`enterprise` so
-- `team` inherits `pro` and `business` inherits `enterprise` instead of 5GB/20MB defaults.
UPDATE platform_settings
SET config_public = jsonb_set(
        config_public,
        '{team}',
        config_public->'pro',
        true
    ),
    updated_at = now()
WHERE domain = 'plans'
  AND NOT (config_public ? 'team')
  AND (config_public ? 'pro');

UPDATE platform_settings
SET config_public = jsonb_set(
        config_public,
        '{business}',
        config_public->'enterprise',
        true
    ),
    updated_at = now()
WHERE domain = 'plans'
  AND NOT (config_public ? 'business')
  AND (config_public ? 'enterprise');

-- Upgrade untouched legacy Domain 05 (`storage`) default `max_file_size_mb = 100` to `512`
-- while preserving any operator-customized upload cap.
UPDATE platform_settings ps
SET config_public = jsonb_set(ps.config_public, '{max_file_size_mb}', '512'::jsonb, true),
    updated_at = now()
WHERE ps.domain = 'storage'
  AND COALESCE((ps.config_public->>'max_file_size_mb')::int, 100) = 100
  AND NOT EXISTS (
      SELECT 1
      FROM platform_setting_revisions r
      WHERE r.domain = 'storage'
        AND r.config_public ? 'max_file_size_mb'
        AND (r.config_public->>'max_file_size_mb')::int <> 100
  );
