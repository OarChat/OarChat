-- 0085_server_monitor.sql
-- OarChat Beacon: Native Server Monitoring & Alerting inside Workspace Apps.
-- Zero inbound agent ports: lightweight Rust agents push telemetry over outbound HTTPS
-- authenticated by per-node SHA-256 hashed Bearer tokens.

CREATE TABLE IF NOT EXISTS monitor_nodes (
    id                 TEXT PRIMARY KEY,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name               TEXT NOT NULL,
    region             TEXT NOT NULL DEFAULT '',
    group_key          TEXT NOT NULL DEFAULT 'prod',
    token_hash         TEXT NOT NULL UNIQUE,
    ip_addr            TEXT NOT NULL DEFAULT '',
    os_name            TEXT NOT NULL DEFAULT '',
    cpu_model          TEXT NOT NULL DEFAULT '',
    vcpu_count         INTEGER NOT NULL DEFAULT 0,
    ram_total_gb       DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_total_gb      DOUBLE PRECISION NOT NULL DEFAULT 0,
    status             TEXT NOT NULL DEFAULT 'pending',
    cpu_pct            DOUBLE PRECISION NOT NULL DEFAULT 0,
    ram_pct            DOUBLE PRECISION NOT NULL DEFAULT 0,
    ram_used_gb        DOUBLE PRECISION NOT NULL DEFAULT 0,
    swap_pct           DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_pct           DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_used_gb       DOUBLE PRECISION NOT NULL DEFAULT 0,
    net_in_mbps        DOUBLE PRECISION NOT NULL DEFAULT 0,
    net_out_mbps       DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_read_mbps     DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_write_mbps    DOUBLE PRECISION NOT NULL DEFAULT 0,
    load_1             DOUBLE PRECISION NOT NULL DEFAULT 0,
    load_5             DOUBLE PRECISION NOT NULL DEFAULT 0,
    load_15            DOUBLE PRECISION NOT NULL DEFAULT 0,
    temp_c             DOUBLE PRECISION,
    uptime_secs        BIGINT NOT NULL DEFAULT 0,
    latency_ms         DOUBLE PRECISION,
    container_count    INTEGER NOT NULL DEFAULT 0,
    agent_version      TEXT NOT NULL DEFAULT '',
    partitions_json    JSONB NOT NULL DEFAULT '[]'::jsonb,
    containers_json    JSONB NOT NULL DEFAULT '[]'::jsonb,
    processes_json     JSONB NOT NULL DEFAULT '[]'::jsonb,
    alert_channel_id   UUID REFERENCES channels(id) ON DELETE SET NULL,
    muted_until        TIMESTAMPTZ,
    last_seen_at       TIMESTAMPTZ,
    created_by         UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_monitor_nodes_ws
    ON monitor_nodes (workspace_id, deleted_at, created_at DESC);

CREATE INDEX IF NOT EXISTS idx_monitor_nodes_last_seen
    ON monitor_nodes (status, last_seen_at)
    WHERE deleted_at IS NULL;

-- Time-series samples (10s raw retained 24h; 1m / 15m rollups retained 90d via granularity column).
CREATE TABLE IF NOT EXISTS monitor_samples (
    id              BIGSERIAL PRIMARY KEY,
    node_id         TEXT NOT NULL REFERENCES monitor_nodes(id) ON DELETE CASCADE,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    granularity     TEXT NOT NULL DEFAULT 'raw', -- 'raw' | '1m' | '15m'
    recorded_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    cpu_pct         DOUBLE PRECISION NOT NULL DEFAULT 0,
    load_1          DOUBLE PRECISION NOT NULL DEFAULT 0,
    ram_pct         DOUBLE PRECISION NOT NULL DEFAULT 0,
    swap_pct        DOUBLE PRECISION NOT NULL DEFAULT 0,
    net_in_mbps     DOUBLE PRECISION NOT NULL DEFAULT 0,
    net_out_mbps    DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_read_mbps  DOUBLE PRECISION NOT NULL DEFAULT 0,
    disk_write_mbps DOUBLE PRECISION NOT NULL DEFAULT 0
);

CREATE INDEX IF NOT EXISTS idx_monitor_samples_node_gran_ts
    ON monitor_samples (node_id, granularity, recorded_at DESC);

CREATE TABLE IF NOT EXISTS monitor_probes (
    id             TEXT PRIMARY KEY,
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    node_id        TEXT NOT NULL REFERENCES monitor_nodes(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    target         TEXT NOT NULL,
    probe_kind     TEXT NOT NULL DEFAULT 'https', -- 'https' | 'tcp' | 'icmp'
    latency_ms     DOUBLE PRECISION,
    uptime_pct     DOUBLE PRECISION NOT NULL DEFAULT 100.0,
    ssl_days_left  INTEGER,
    status         TEXT NOT NULL DEFAULT 'ok', -- 'ok' | 'warn' | 'down'
    bars_json      JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_checked_at TIMESTAMPTZ,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_monitor_probes_node
    ON monitor_probes (node_id, created_at ASC);

CREATE TABLE IF NOT EXISTS monitor_alert_rules (
    id             TEXT PRIMARY KEY,
    workspace_id   UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name           TEXT NOT NULL,
    metric_kind    TEXT NOT NULL, -- 'offline' | 'cpu' | 'ram' | 'disk' | 'container_restart' | 'ssl_expiry'
    threshold      DOUBLE PRECISION NOT NULL DEFAULT 85.0,
    duration_secs  INTEGER NOT NULL DEFAULT 300,
    severity       TEXT NOT NULL DEFAULT 'warn', -- 'crit' | 'warn' | 'info'
    channel_id     UUID REFERENCES channels(id) ON DELETE SET NULL,
    enabled        BOOLEAN NOT NULL DEFAULT TRUE,
    cooldown_secs  INTEGER NOT NULL DEFAULT 900,
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_monitor_alert_rules_ws
    ON monitor_alert_rules (workspace_id, created_at ASC);

CREATE TABLE IF NOT EXISTS monitor_incidents (
    id              TEXT PRIMARY KEY,
    workspace_id    UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    node_id         TEXT NOT NULL REFERENCES monitor_nodes(id) ON DELETE CASCADE,
    rule_id         TEXT REFERENCES monitor_alert_rules(id) ON DELETE SET NULL,
    dedup_key       TEXT NOT NULL,
    severity        TEXT NOT NULL DEFAULT 'warn', -- 'crit' | 'warn'
    status          TEXT NOT NULL DEFAULT 'open', -- 'open' | 'acked' | 'muted' | 'resolved'
    title           TEXT NOT NULL,
    detail          TEXT NOT NULL DEFAULT '',
    channel_id      UUID REFERENCES channels(id) ON DELETE SET NULL,
    acked_by        UUID REFERENCES users(id) ON DELETE SET NULL,
    acked_at        TIMESTAMPTZ,
    muted_until     TIMESTAMPTZ,
    last_notified_at TIMESTAMPTZ,
    triggered_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    resolved_at     TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_monitor_incidents_ws_status
    ON monitor_incidents (workspace_id, status, triggered_at DESC);

CREATE INDEX IF NOT EXISTS idx_monitor_incidents_dedup
    ON monitor_incidents (node_id, dedup_key, status);
