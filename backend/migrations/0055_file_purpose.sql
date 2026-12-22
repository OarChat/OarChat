-- Distinguishes dedicated avatar uploads ('avatar') from ordinary workspace
-- uploads ('attachment') so avatar replacement/clearing never deletes general
-- Files Center images or staged draft attachments.
ALTER TABLE files
    ADD COLUMN IF NOT EXISTS purpose text NOT NULL DEFAULT 'attachment';
