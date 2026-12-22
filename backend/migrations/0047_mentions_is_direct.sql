-- Distinguish direct `@name` mentions from broadcast `@all`/`@所有人`/`@everyone`
-- mentions so message edits preserve explicit direct targets (including members
-- whose display name collides with a broadcast keyword or duplicates another member).
ALTER TABLE mentions
    ADD COLUMN IF NOT EXISTS is_direct boolean NOT NULL DEFAULT true;
