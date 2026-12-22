ALTER TABLE messages ADD COLUMN parent_id uuid REFERENCES messages(id) ON DELETE CASCADE;

CREATE TABLE reactions (
    message_id uuid NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    emoji text NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (message_id, user_id, emoji)
);

CREATE INDEX reactions_message_idx ON reactions(message_id);
CREATE INDEX messages_parent_idx ON messages(parent_id) WHERE parent_id IS NOT NULL;
