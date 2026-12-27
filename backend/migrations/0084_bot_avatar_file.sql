-- Add optional custom uploaded avatar image (`files.id`) for Workspace Bots
-- so Bots can use a custom photo, an Emoji, or the default ceramic Bot icon.
ALTER TABLE workspace_bots
    ADD COLUMN IF NOT EXISTS avatar_file_id uuid REFERENCES files(id) ON DELETE SET NULL;

CREATE INDEX IF NOT EXISTS workspace_bots_avatar_file_idx
    ON workspace_bots (avatar_file_id)
    WHERE avatar_file_id IS NOT NULL;
