-- SET-12: explicit thread follows.
--
-- Auto-follow writes rows for root senders, repliers, and mentioned users,
-- gated by the user's thread_auto_follow preference (mentions always follow).
CREATE TABLE thread_follows (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    root_message_id uuid NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, root_message_id)
);

CREATE INDEX thread_follows_root_idx ON thread_follows(root_message_id);
CREATE INDEX thread_follows_user_created_idx
    ON thread_follows(user_id, created_at DESC);
