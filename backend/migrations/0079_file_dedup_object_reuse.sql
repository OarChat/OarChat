-- Enable content-addressable instant file reuse within the same workspace and storage target.
-- Multiple committed `files` rows may reference the same physical `object_key`; deletion and
-- storage GC enforce reference counting before removing the underlying storage object.
ALTER TABLE files DROP CONSTRAINT IF EXISTS files_object_key_key;

-- Fast lookup for workspace-scoped instant file reuse by exact SHA-256 checksum and byte size.
CREATE INDEX IF NOT EXISTS files_dedup_lookup_idx
    ON files (workspace_id, checksum, size)
    WHERE uploaded_at IS NOT NULL AND checksum <> '';

-- Fast reference-count checks on deletion, import rollback, and storage GC flush.
CREATE INDEX IF NOT EXISTS files_object_key_idx
    ON files (object_key);
