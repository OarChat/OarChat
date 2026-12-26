-- OarChat Pulse: Native Privacy-Friendly Web Analytics, 3-Layer IVT Detection & AdGuard
--
-- Hardened architectural invariants:
-- 1. `analytics_events` is strictly Append-Only and daily-partitioned by server
--    `received_at` (NEVER client timestamp) with NO PostgreSQL `DEFAULT`
--    partition (prevents `CREATE TABLE ... PARTITION OF` lock/violation stalls).
--    Out-of-range events fall back to `analytics_events_quarantine`.
-- 2. Layer-2/3 verdict revisions never UPDATE `analytics_events`; they upsert
--    `analytics_verdict_overrides` and mark `(site_id, bucket)` dirty in
--    `analytics_rollup_dirty` for incremental Rollup recomputation.
-- 3. `analytics_blocklist` enforces site-scoped composite `(site_id, ip_subnet_hash, fp_hash)`
--    keys (IPv4 /24 or IPv6 /64) with bounded TTL <= 72 hours (no standalone
--    client `fp_hash` poisoning, no permanent or workspace-wide IP bans).
-- 4. Multi-node Cron jobs coordinate via `pg_try_advisory_lock` + `analytics_job_runs`.
-- 5. Site deletion & GDPR Right-to-Erasure are supported via `deleted_at`
--    async tombstoning + per-site pepper key crypto-shredding (`crypto_salt_enc`).

CREATE TABLE IF NOT EXISTS analytics_sites (
    id text PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name text NOT NULL,
    allowed_domains text[] NOT NULL DEFAULT ARRAY[]::text[],
    timezone text NOT NULL DEFAULT 'UTC',
    engaged_threshold_sec integer NOT NULL DEFAULT 15 CHECK (engaged_threshold_sec BETWEEN 1 AND 300),
    adguard_mode text NOT NULL DEFAULT 'balanced' CHECK (adguard_mode IN ('off', 'balanced', 'loose', 'strict')),
    adguard_timeout_ms integer NOT NULL DEFAULT 350 CHECK (adguard_timeout_ms BETWEEN 100 AND 2000),
    adclient text,
    shadow_until timestamptz,
    consent_free boolean NOT NULL DEFAULT false,
    linked_channel_id uuid REFERENCES channels(id) ON DELETE SET NULL,
    push_alerts_enabled boolean NOT NULL DEFAULT true,
    public_token_hash text UNIQUE,
    public_token_enc text,
    proxy_secret_enc text NOT NULL,
    proxy_secret_prefix text NOT NULL,
    crypto_salt_enc text NOT NULL,
    honeypot_enabled boolean NOT NULL DEFAULT true,
    android_sensors_enabled boolean NOT NULL DEFAULT true,
    env_corroboration_enabled boolean NOT NULL DEFAULT true,
    clean_max_score smallint NOT NULL DEFAULT 29 CHECK (clean_max_score BETWEEN 0 AND 98),
    suspect_max_score smallint NOT NULL DEFAULT 69 CHECK (suspect_max_score > clean_max_score AND suspect_max_score <= 99),
    invalid_alert_pct double precision NOT NULL DEFAULT 15.0,
    dc_alert_pct double precision NOT NULL DEFAULT 12.0,
    fake_search_alert_pct double precision NOT NULL DEFAULT 2.0,
    ai_provider text NOT NULL DEFAULT 'openai' CHECK (ai_provider IN ('openai', 'anthropic')),
    ai_model text NOT NULL DEFAULT 'gpt-4o-mini',
    ai_base_url text NOT NULL DEFAULT 'https://api.openai.com/v1',
    ai_api_key_enc text,
    ai_lang text NOT NULL DEFAULT 'zh' CHECK (ai_lang IN ('zh', 'en')),
    raw_retain_days integer NOT NULL DEFAULT 90 CHECK (raw_retain_days BETWEEN 7 AND 365),
    has_data boolean NOT NULL DEFAULT false,
    deleted_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS analytics_sites_ws_idx
    ON analytics_sites (workspace_id, created_at ASC)
    WHERE deleted_at IS NULL;

-- Strictly Append-Only daily-partitioned event store (partitioned by server received_at).
CREATE TABLE IF NOT EXISTS analytics_events (
    id bigint GENERATED ALWAYS AS IDENTITY,
    site_id text NOT NULL,
    received_at timestamptz NOT NULL,
    kind text NOT NULL CHECK (kind IN ('pageview', 'event', 'leave', 'vitals')),
    visitor_id text NOT NULL,
    session_id text NOT NULL,
    path text NOT NULL,
    referrer_host text,
    channel_group text NOT NULL DEFAULT 'Direct',
    country text NOT NULL DEFAULT '',
    region text NOT NULL DEFAULT '',
    city text NOT NULL DEFAULT '',
    asn_label text NOT NULL DEFAULT '',
    browser text NOT NULL DEFAULT 'Other',
    os text NOT NULL DEFAULT 'Other',
    device text NOT NULL DEFAULT 'Desktop',
    screen_size text NOT NULL DEFAULT '',
    utm_campaign text,
    utm_medium text,
    ft_source text,
    click_id text,
    event_name text,
    revenue_cents bigint NOT NULL DEFAULT 0,
    engaged_ms integer NOT NULL DEFAULT 0,
    scroll_pct smallint NOT NULL DEFAULT 0,
    rage_clicks smallint NOT NULL DEFAULT 0,
    dead_clicks smallint NOT NULL DEFAULT 0,
    js_errors smallint NOT NULL DEFAULT 0,
    lcp_ms double precision,
    inp_ms double precision,
    cls_score double precision,
    fcp_ms double precision,
    ttfb_ms double precision,
    ip_subnet_hash text,
    fp_hash text,
    user_agent text NOT NULL DEFAULT '',
    verdict text NOT NULL CHECK (verdict IN ('clean', 'suspect', 'bot', 'crawler')),
    crawler_category text,
    crawler_verified boolean NOT NULL DEFAULT false,
    bot_score smallint NOT NULL DEFAULT 0 CHECK (bot_score BETWEEN 0 AND 100),
    bot_flags integer NOT NULL DEFAULT 0,
    proxied boolean NOT NULL DEFAULT false,
    PRIMARY KEY (received_at, id)
) PARTITION BY RANGE (received_at);

CREATE INDEX IF NOT EXISTS analytics_events_site_time_idx
    ON analytics_events (site_id, received_at DESC);

CREATE INDEX IF NOT EXISTS analytics_events_site_visitor_idx
    ON analytics_events (site_id, visitor_id, received_at DESC);

-- Bootstrap daily partitions: yesterday through +7 days ahead (NO PG DEFAULT partition!).
DO $$
DECLARE
    d date;
    p_name text;
    p_start timestamptz;
    p_end timestamptz;
BEGIN
    FOR d IN SELECT generate_series((current_date - 1), (current_date + 7), interval '1 day')::date LOOP
        p_name := 'analytics_events_' || to_char(d, 'YYYY_MM_DD');
        p_start := (d::timestamp AT TIME ZONE 'UTC');
        p_end := ((d + 1)::timestamp AT TIME ZONE 'UTC');
        EXECUTE format(
            'CREATE TABLE IF NOT EXISTS %I PARTITION OF analytics_events FOR VALUES FROM (%L) TO (%L)',
            p_name, p_start, p_end
        );
    END LOOP;
END $$;

-- Non-partitioned fallback quarantine table for rare out-of-range events so
-- `CREATE TABLE ... PARTITION OF` never encounters a default-partition violation.
CREATE TABLE IF NOT EXISTS analytics_events_quarantine (
    id bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    site_id text NOT NULL,
    received_at timestamptz NOT NULL,
    payload jsonb NOT NULL
);

CREATE TABLE IF NOT EXISTS analytics_sessions (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    session_id text NOT NULL,
    visitor_id text NOT NULL,
    started_at timestamptz NOT NULL,
    ended_at timestamptz NOT NULL,
    entry_path text NOT NULL,
    exit_path text NOT NULL,
    pageviews integer NOT NULL DEFAULT 1,
    engaged_ms integer NOT NULL DEFAULT 0,
    has_leave boolean NOT NULL DEFAULT false,
    verdict text NOT NULL CHECK (verdict IN ('clean', 'suspect', 'bot', 'crawler')),
    bot_score smallint NOT NULL DEFAULT 0,
    PRIMARY KEY (site_id, session_id)
);

CREATE INDEX IF NOT EXISTS analytics_sessions_site_time_idx
    ON analytics_sessions (site_id, started_at DESC);

-- Layer-2/3 verdict overrides kept strictly separate from Append-Only analytics_events.
CREATE TABLE IF NOT EXISTS analytics_verdict_overrides (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    visitor_id text NOT NULL,
    bucket_date date NOT NULL,
    verdict text NOT NULL CHECK (verdict IN ('clean', 'suspect', 'bot', 'crawler')),
    bot_score smallint NOT NULL CHECK (bot_score BETWEEN 0 AND 100),
    stage text NOT NULL DEFAULT 'batch',
    reason text NOT NULL DEFAULT '',
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (site_id, visitor_id, bucket_date)
);

-- Dirty buckets queued for incremental Rollup recomputation when overrides arrive.
CREATE TABLE IF NOT EXISTS analytics_rollup_dirty (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    bucket_hour timestamptz NOT NULL,
    marked_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (site_id, bucket_hour)
);

CREATE TABLE IF NOT EXISTS analytics_rollup_hourly (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    bucket_hour timestamptz NOT NULL,
    pv bigint NOT NULL DEFAULT 0,
    clean_pv bigint NOT NULL DEFAULT 0,
    suspect_pv bigint NOT NULL DEFAULT 0,
    bot_pv bigint NOT NULL DEFAULT 0,
    crawler_pv bigint NOT NULL DEFAULT 0,
    uv bigint NOT NULL DEFAULT 0,
    sessions bigint NOT NULL DEFAULT 0,
    dc_count bigint NOT NULL DEFAULT 0,
    zero_int_count bigint NOT NULL DEFAULT 0,
    fake_search_count bigint NOT NULL DEFAULT 0,
    search_pv bigint NOT NULL DEFAULT 0,
    conversions bigint NOT NULL DEFAULT 0,
    revenue_cents bigint NOT NULL DEFAULT 0,
    engaged_ms_sum bigint NOT NULL DEFAULT 0,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (site_id, bucket_hour)
);

CREATE TABLE IF NOT EXISTS analytics_rollup_daily (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    bucket_date date NOT NULL,
    pv bigint NOT NULL DEFAULT 0,
    clean_pv bigint NOT NULL DEFAULT 0,
    suspect_pv bigint NOT NULL DEFAULT 0,
    bot_pv bigint NOT NULL DEFAULT 0,
    crawler_pv bigint NOT NULL DEFAULT 0,
    uv bigint NOT NULL DEFAULT 0,
    sessions bigint NOT NULL DEFAULT 0,
    dc_count bigint NOT NULL DEFAULT 0,
    zero_int_count bigint NOT NULL DEFAULT 0,
    fake_search_count bigint NOT NULL DEFAULT 0,
    search_pv bigint NOT NULL DEFAULT 0,
    conversions bigint NOT NULL DEFAULT 0,
    revenue_cents bigint NOT NULL DEFAULT 0,
    engaged_ms_sum bigint NOT NULL DEFAULT 0,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (site_id, bucket_date)
);

CREATE TABLE IF NOT EXISTS analytics_rollup_dim_daily (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    bucket_date date NOT NULL,
    dimension text NOT NULL,
    dim_key text NOT NULL,
    pv bigint NOT NULL DEFAULT 0,
    clean_pv bigint NOT NULL DEFAULT 0,
    uv bigint NOT NULL DEFAULT 0,
    sessions bigint NOT NULL DEFAULT 0,
    bounces bigint NOT NULL DEFAULT 0,
    PRIMARY KEY (site_id, bucket_date, dimension, dim_key)
);

-- Site-scoped short-TTL composite (ip_subnet_hash, fp_hash) blocklist.
-- NEVER standalone client fp_hash; NEVER permanent (>72h) or workspace-wide!
CREATE TABLE IF NOT EXISTS analytics_blocklist (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    subnet_kind text NOT NULL CHECK (subnet_kind IN ('v4_24', 'v6_64')),
    ip_subnet_hash text NOT NULL,
    fp_hash text NOT NULL,
    reason text NOT NULL,
    hits bigint NOT NULL DEFAULT 0,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL CHECK (expires_at <= updated_at + interval '72 hours'),
    UNIQUE (site_id, ip_subnet_hash, fp_hash)
);

CREATE INDEX IF NOT EXISTS analytics_blocklist_active_idx
    ON analytics_blocklist (site_id, expires_at DESC);

CREATE TABLE IF NOT EXISTS analytics_funnels (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    name text NOT NULL,
    steps jsonb NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS analytics_funnels_site_idx
    ON analytics_funnels (site_id, created_at ASC);

CREATE TABLE IF NOT EXISTS analytics_api_tokens (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    site_id text REFERENCES analytics_sites(id) ON DELETE CASCADE,
    name text NOT NULL,
    token_prefix text NOT NULL,
    token_hash text NOT NULL UNIQUE,
    created_by uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    last_used_at timestamptz,
    revoked_at timestamptz
);

CREATE INDEX IF NOT EXISTS analytics_api_tokens_ws_idx
    ON analytics_api_tokens (workspace_id, created_at DESC)
    WHERE revoked_at IS NULL;

CREATE TABLE IF NOT EXISTS analytics_ai_reports (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    period text NOT NULL,
    model text NOT NULL,
    bullets jsonb NOT NULL,
    generated_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS analytics_ai_reports_site_idx
    ON analytics_ai_reports (site_id, generated_at DESC);

CREATE TABLE IF NOT EXISTS analytics_edge_hourly (
    site_id text NOT NULL REFERENCES analytics_sites(id) ON DELETE CASCADE,
    bucket_hour timestamptz NOT NULL,
    html_requests bigint NOT NULL DEFAULT 0,
    top_agents jsonb NOT NULL DEFAULT '[]'::jsonb,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (site_id, bucket_hour)
);

-- Multi-node Cron idempotency ledger paired with pg_try_advisory_lock.
CREATE TABLE IF NOT EXISTS analytics_job_runs (
    job_kind text NOT NULL,
    scope_key text NOT NULL,
    bucket_key text NOT NULL,
    ran_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (job_kind, scope_key, bucket_key)
);
