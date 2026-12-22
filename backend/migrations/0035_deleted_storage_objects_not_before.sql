-- Write-ahead intent rows created before a derived object (thumbnail) is
-- uploaded must not be reclaimed immediately: the upload completes a moment
-- later, and a concurrent flush would delete the fresh object. The delay also
-- keeps the intent pending across a crash between upload and commit, so a
-- restart still reclaims the object.
ALTER TABLE deleted_storage_objects
    ADD COLUMN IF NOT EXISTS not_before timestamptz NOT NULL DEFAULT now();
