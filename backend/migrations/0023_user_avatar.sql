-- SET-04 extension: user avatar file. Display name already lives on `users`;
-- custom status lives in `user_preferences.data->'status'` (no new table).
ALTER TABLE users
    ADD COLUMN avatar_file_id uuid REFERENCES files(id) ON DELETE SET NULL;
