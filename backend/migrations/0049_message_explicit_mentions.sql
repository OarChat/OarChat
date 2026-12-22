-- Preserve explicit mention intent (`mention_user_ids` and `mention_all`) on
-- messages so subsequent edits never lose personal mention intent after a
-- mentioned member leaves or renames, and never lose explicit broadcast intent.
ALTER TABLE messages
    ADD COLUMN IF NOT EXISTS explicit_mention_ids uuid[] NOT NULL DEFAULT '{}',
    ADD COLUMN IF NOT EXISTS explicit_mention_all boolean;
