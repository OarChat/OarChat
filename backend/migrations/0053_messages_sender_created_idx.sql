-- Accelerate filter-only and sender-scoped message search queries
-- (e.g. "View member's messages" in a channel or across a workspace).
--
-- Locking note: `CREATE INDEX` without `CONCURRENTLY` acquires a `SHARE` lock
-- on `messages` (blocking writes while building). We keep this transactional
-- migration (matching 0026/0027) because `CREATE INDEX CONCURRENTLY` requires
-- `-- no-transaction` (one statement per file) AND deadlocks (`40P01`) against
-- `sqlx`'s database-wide migration advisory lock when isolated test schemas
-- run migrations concurrently. On large production databases, pre-create both
-- indexes out-of-band with `CREATE INDEX CONCURRENTLY IF NOT EXISTS` before
-- running the app migration so these statements become instant no-ops.
CREATE INDEX IF NOT EXISTS idx_messages_sender_created_active
    ON messages (sender_id, created_at DESC, id DESC)
    WHERE deleted_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_messages_channel_sender_created_active
    ON messages (channel_id, sender_id, created_at DESC, id DESC)
    WHERE deleted_at IS NULL;
