-- Track 64-bit PostgreSQL transaction IDs on audit_logs so SIEM streaming cursors
-- consume committed events in (tx_xid, id) order strictly behind pg_snapshot_xmin(),
-- preventing bigserial commit-order races from permanently skipping late-committing rows.
-- Uses PostgreSQL 11+ metadata-only constant DEFAULT 0 to avoid full table rewrite / lock.

ALTER TABLE audit_logs
    ADD COLUMN IF NOT EXISTS tx_xid bigint NOT NULL DEFAULT 0;

ALTER TABLE audit_logs
    ALTER COLUMN tx_xid SET DEFAULT (pg_current_xact_id()::text::bigint);

CREATE INDEX IF NOT EXISTS audit_logs_ws_tx_xid_id_idx
    ON audit_logs (workspace_id, tx_xid ASC, id ASC);
