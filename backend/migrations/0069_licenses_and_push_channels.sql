-- 0069: Wave 3 Commercialization — Ed25519 Offline `.oar-license` Ledger & Revocations,
-- Community Push Channels (Web Push VAPID & Android UnifiedPush), Official Push Relay Quota Notices,
-- and Slack-Compatible ZIP Export Format.

-- 1. Official commercial `.oar-license` issuance ledger (populated by Waffo webhooks or Ops Console).
CREATE TABLE IF NOT EXISTS issued_licenses (
    jti UUID PRIMARY KEY,
    order_id TEXT,
    workspace_id UUID REFERENCES workspaces(id) ON DELETE SET NULL,
    tier TEXT NOT NULL CHECK (tier IN ('self_hosted_pro', 'self_hosted_business')),
    instance_id TEXT NOT NULL DEFAULT '*',
    customer_name TEXT NOT NULL DEFAULT '',
    customer_email TEXT NOT NULL DEFAULT '',
    air_gapped BOOLEAN NOT NULL DEFAULT FALSE,
    grace_days INTEGER NOT NULL DEFAULT 14 CHECK (grace_days >= 0 AND grace_days <= 365),
    issued_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    license_blob TEXT NOT NULL,
    issued_by_operator_id UUID REFERENCES admin_operators(id) ON DELETE SET NULL,
    revoked_at TIMESTAMPTZ,
    revoked_reason TEXT,
    revoked_by_operator_id UUID REFERENCES admin_operators(id) ON DELETE SET NULL,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_issued_licenses_order_id_unique
    ON issued_licenses (order_id)
    WHERE order_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_issued_licenses_issued_at
    ON issued_licenses (issued_at DESC);

-- 2. Revoked `.oar-license` JTI registry (synced to official ID-Only push relay on refund/chargeback).
CREATE TABLE IF NOT EXISTS revoked_license_jtis (
    jti UUID PRIMARY KEY,
    reason TEXT NOT NULL DEFAULT '',
    order_id TEXT,
    revoked_by_operator_id UUID REFERENCES admin_operators(id) ON DELETE SET NULL,
    revoked_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    synced_to_relay_at TIMESTAMPTZ
);

-- 3. Self-hosted singleton table storing an Ops-Console-installed `.oar-license` blob.
CREATE TABLE IF NOT EXISTS instance_license_state (
    id SMALLINT PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    license_blob TEXT NOT NULL,
    installed_by_email TEXT,
    installed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 4. Apple 4.5.4 compliant monthly quota alert dedup table (at most one admin notice per UTC month).
CREATE TABLE IF NOT EXISTS push_relay_monthly_notices (
    year_month TEXT PRIMARY KEY,
    instance_id TEXT NOT NULL DEFAULT '',
    used_count BIGINT NOT NULL DEFAULT 0,
    limit_count BIGINT NOT NULL DEFAULT 1500,
    reset_at TIMESTAMPTZ,
    notified_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 5. Extend `push_devices` for Web Push (VAPID) and Android UnifiedPush (ntfy compatible).
ALTER TABLE push_devices
    DROP CONSTRAINT IF EXISTS push_devices_platform_check,
    ADD CONSTRAINT push_devices_platform_check
        CHECK (platform IN ('ios', 'android', 'web'));

ALTER TABLE push_devices
    DROP CONSTRAINT IF EXISTS push_devices_provider_check,
    ADD CONSTRAINT push_devices_provider_check
        CHECK (provider IN ('apns', 'fcm', 'webpush', 'unifiedpush'));

ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS endpoint TEXT,
    ADD COLUMN IF NOT EXISTS p256dh TEXT,
    ADD COLUMN IF NOT EXISTS auth_secret TEXT;

-- 6. Extend `data_export_jobs.format` to support Slack-compatible ZIP full exports (`slack_zip`).
ALTER TABLE data_export_jobs
    DROP CONSTRAINT IF EXISTS data_export_jobs_format_check,
    ADD CONSTRAINT data_export_jobs_format_check
        CHECK (format IN (
            'oar_tar_gz',
            'zip_html_jsonl',
            'slack_zip',
            'markdown',
            'html',
            'jsonl',
            'json'
        ));

-- 7. Extend `mail_outbox.kind` to support official push relay quota exhaustion notices for admins.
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
            'push_relay_quota_exceeded'
        ));
