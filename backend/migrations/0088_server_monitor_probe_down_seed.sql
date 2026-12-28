-- 0088_server_monitor_probe_down_seed.sql
-- Tracks one-time idempotent backfill of the default `probe_down` ("Endpoint Probe Down")
-- alert rule for workspaces whose `monitor_workspace_state` row was seeded before `probe_down`
-- existed, without ever resurrecting rules that an admin intentionally deleted afterward.

ALTER TABLE monitor_workspace_state
    ADD COLUMN IF NOT EXISTS probe_down_rule_seeded_at TIMESTAMPTZ;
