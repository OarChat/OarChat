-- 0014 backfilled uploaded_at from the presign checksum, but older clients
-- supplied that checksum before uploading. Only rows that were actually
-- referenced by a message can be trusted; clear the rest so they do not show
-- up as uploaded files or block a fresh presign.
UPDATE files f
SET uploaded_at = NULL
WHERE f.uploaded_at IS NOT NULL
  AND f.uploaded_at = f.created_at
  AND NOT EXISTS (
      SELECT 1
      FROM messages m
      WHERE m.deleted_at IS NULL
        AND COALESCE(m.body -> 'attachments', '[]'::jsonb)
            @> jsonb_build_array(jsonb_build_object('file_id', f.id::text))
  );

-- A single upload ticket may only be consumed by one request at a time.
-- Stale claims expire after five minutes so a crashed upload can be retried.
ALTER TABLE files ADD COLUMN upload_started_at timestamptz;
