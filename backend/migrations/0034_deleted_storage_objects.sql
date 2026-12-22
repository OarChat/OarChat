-- Durable outbox for storage objects whose `files` row was deleted in the same
-- transaction (message cascade deletion and explicit file deletion). Object
-- stores are outside the database transaction, so a transient S3/R2 failure
-- would otherwise leak the original object and its `-thumb` derivative with no
-- record left to retry from.
CREATE TABLE IF NOT EXISTS deleted_storage_objects (
    id uuid PRIMARY KEY,
    file_id uuid NOT NULL,
    object_key text NOT NULL,
    storage_backend text,
    storage_endpoint text,
    storage_bucket text,
    attempts integer NOT NULL DEFAULT 0,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now(),
    completed_at timestamptz
);

CREATE INDEX IF NOT EXISTS deleted_storage_objects_pending_idx
    ON deleted_storage_objects (attempts ASC, created_at ASC)
    WHERE completed_at IS NULL;
