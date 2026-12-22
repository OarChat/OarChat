-- Per-thread read cursors so marking threads read clears thread reply unread
-- counts without advancing channel_members.last_read_seq (preserving unread
-- top-level timeline messages, mentions, and notifications).
CREATE TABLE IF NOT EXISTS thread_reads (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    root_message_id uuid NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    last_read_seq bigint NOT NULL DEFAULT 0,
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, root_message_id)
);

CREATE INDEX IF NOT EXISTS thread_reads_user_idx
    ON thread_reads(user_id);
