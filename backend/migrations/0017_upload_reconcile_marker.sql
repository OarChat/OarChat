-- Records left by the 0014/0015 backfill need a storage-aware check even when
-- their presign window has not expired. Mark them explicitly instead of
-- depending on presign expiry (which is not tied to migration history).
ALTER TABLE files ADD COLUMN needs_upload_reconcile boolean NOT NULL DEFAULT false;

UPDATE files
SET needs_upload_reconcile = true
WHERE uploaded_at IS NULL
  AND upload_started_at IS NULL
  AND checksum <> '';
