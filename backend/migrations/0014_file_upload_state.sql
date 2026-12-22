ALTER TABLE files
    ADD COLUMN uploaded_at timestamptz,
    ADD COLUMN presign_expires_at timestamptz NOT NULL DEFAULT now();

UPDATE files
SET uploaded_at = created_at,
    presign_expires_at = created_at + interval '15 minutes'
WHERE checksum <> '';
