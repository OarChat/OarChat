-- 0086_server_monitor_hardening.sql
-- Hardening & completeness migration for OarChat Beacon Server Monitoring:
-- - Track per-node agent report interval for dynamic offline grace (M7)
-- - Track per-node container restart/crash event history for container_restart rules (M3)
-- - Default newly created probes to pending / 0% uptime until first real check (H5)
-- - Track workspace default-rule seeding atomically for concurrency-safe idempotency (M6)
-- - Enforce unique 1m/15m rollup buckets per node for idempotent aggregation (H6)
-- - Index muted incident expiry for fast background unmuting (M2)

ALTER TABLE monitor_nodes
    ADD COLUMN IF NOT EXISTS report_interval_secs INTEGER NOT NULL DEFAULT 10,
    ADD COLUMN IF NOT EXISTS container_events_json JSONB NOT NULL DEFAULT '[]'::jsonb;

ALTER TABLE monitor_samples
    ADD COLUMN IF NOT EXISTS disk_pct DOUBLE PRECISION NOT NULL DEFAULT 0;

ALTER TABLE monitor_probes
    ALTER COLUMN uptime_pct SET DEFAULT 0.0,
    ALTER COLUMN status SET DEFAULT 'pending';

CREATE TABLE IF NOT EXISTS monitor_workspace_state (
    workspace_id            UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    default_rules_seeded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- Deduplicate any pre-existing rollup rows before creating the unique partial index.
DELETE FROM monitor_samples a
USING monitor_samples b
WHERE a.id < b.id
  AND a.granularity IN ('1m', '15m')
  AND a.node_id = b.node_id
  AND a.granularity = b.granularity
  AND a.recorded_at = b.recorded_at;

CREATE UNIQUE INDEX IF NOT EXISTS idx_monitor_samples_rollup_unique
    ON monitor_samples (node_id, granularity, recorded_at)
    WHERE granularity IN ('1m', '15m');

CREATE INDEX IF NOT EXISTS idx_monitor_incidents_muted_until
    ON monitor_incidents (muted_until)
    WHERE status = 'muted' AND muted_until IS NOT NULL;

-- Deduplicate any pre-existing non-resolved incidents per (node_id, dedup_key) before
-- enforcing uniqueness on active incidents to prevent duplicate concurrent alerts.
WITH ranked AS (
    SELECT id,
           ROW_NUMBER() OVER (
               PARTITION BY node_id, dedup_key
               ORDER BY triggered_at ASC, id ASC
           ) AS rn
    FROM monitor_incidents
    WHERE status <> 'resolved'
)
DELETE FROM monitor_incidents
WHERE id IN (SELECT id FROM ranked WHERE rn > 1);

CREATE UNIQUE INDEX IF NOT EXISTS idx_monitor_incidents_active_unique
    ON monitor_incidents (node_id, dedup_key)
    WHERE status <> 'resolved';

-- Support bounded raw -> 1m/15m rollups, retention pruning, and workspace time-series queries.
CREATE INDEX IF NOT EXISTS idx_monitor_samples_gran_ts
    ON monitor_samples (granularity, recorded_at);

CREATE INDEX IF NOT EXISTS idx_monitor_samples_ws_gran_ts
    ON monitor_samples (workspace_id, granularity, recorded_at DESC);
