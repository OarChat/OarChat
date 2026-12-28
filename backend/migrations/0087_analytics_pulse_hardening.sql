-- OarChat Pulse Hardening Migration (0087):
-- 1. Adds `utm_source` and `subnet_kind` to partitioned `analytics_events` (instant metadata propagation).
-- 2. Adds exact session bounce/engagement counters (`single_page_sessions`, `unengaged_sessions`,
--    `engaged_sessions`) to `analytics_rollup_hourly` and `analytics_rollup_daily` so unfiltered
--    long-range queries & >90d period-over-period comparisons retain exact bounce and duration metrics.
-- 3. Adds `last_alert_at` and `active_alert_count` to `analytics_sites` for automated anomaly alerts.
-- 4. Adds global expiry/retention indexes on `analytics_blocklist`, `analytics_verdict_overrides`,
--    and `analytics_events_quarantine` so periodic sweeps and site deletions never run sequential scans.

ALTER TABLE analytics_events
    ADD COLUMN IF NOT EXISTS utm_source text,
    ADD COLUMN IF NOT EXISTS subnet_kind text;

ALTER TABLE analytics_rollup_hourly
    ADD COLUMN IF NOT EXISTS single_page_sessions bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS unengaged_sessions bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS engaged_sessions bigint NOT NULL DEFAULT 0;

ALTER TABLE analytics_rollup_daily
    ADD COLUMN IF NOT EXISTS single_page_sessions bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS unengaged_sessions bigint NOT NULL DEFAULT 0,
    ADD COLUMN IF NOT EXISTS engaged_sessions bigint NOT NULL DEFAULT 0;

ALTER TABLE analytics_sites
    ADD COLUMN IF NOT EXISTS last_alert_at timestamptz,
    ADD COLUMN IF NOT EXISTS active_alert_count integer NOT NULL DEFAULT 0;

CREATE INDEX IF NOT EXISTS analytics_blocklist_expires_idx
    ON analytics_blocklist (expires_at DESC);

CREATE INDEX IF NOT EXISTS analytics_verdict_overrides_bucket_idx
    ON analytics_verdict_overrides (bucket_date);

CREATE INDEX IF NOT EXISTS analytics_events_quarantine_site_time_idx
    ON analytics_events_quarantine (site_id, received_at DESC);
