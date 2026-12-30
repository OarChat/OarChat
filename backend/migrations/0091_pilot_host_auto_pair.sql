-- 0091_pilot_host_auto_pair.sql
-- Enables zero-friction idempotent local-machine auto-pairing for OarChat Desktop.
-- Each non-guest member's local workstation is uniquely identified per workspace via a
-- privacy-preserving device-derived machine fingerprint (never raw hardware serials/MACs).

ALTER TABLE pilot_hosts
    ADD COLUMN IF NOT EXISTS machine_fingerprint TEXT,
    ADD COLUMN IF NOT EXISTS is_local_auto BOOLEAN NOT NULL DEFAULT FALSE;

CREATE UNIQUE INDEX IF NOT EXISTS idx_pilot_hosts_ws_user_fingerprint
    ON pilot_hosts (workspace_id, created_by, machine_fingerprint)
    WHERE deleted_at IS NULL AND machine_fingerprint IS NOT NULL;
