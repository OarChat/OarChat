-- Support the per-device pending-backlog cap in push fan-out expansion
-- (`push.rs`: `(SELECT count(*) FROM push_outbox po WHERE po.device_id = pd.id
--   AND po.sent_at IS NULL AND po.abandoned_at IS NULL) < 100`).
-- Without this partial index the only `device_id`-leading index is
-- `UNIQUE (device_id, message_id)`, which forces heap fetches of every retained
-- sent/abandoned row for each recipient device inside the intent transaction.
--
-- Locking note (matching 0053): kept transactional because
-- `CREATE INDEX CONCURRENTLY` requires `-- no-transaction` and deadlocks
-- (`40P01`) against `sqlx`'s migration advisory lock when isolated test schemas
-- migrate concurrently. On large production databases, pre-create it out-of-band
-- with `CREATE INDEX CONCURRENTLY IF NOT EXISTS` so this becomes an instant no-op.
CREATE INDEX IF NOT EXISTS push_outbox_device_pending_idx
    ON push_outbox (device_id)
    WHERE sent_at IS NULL AND abandoned_at IS NULL;
