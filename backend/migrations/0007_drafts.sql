CREATE TABLE drafts (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    thread_id uuid REFERENCES messages(id) ON DELETE CASCADE,
    body_text text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    UNIQUE NULLS NOT DISTINCT (user_id, channel_id, thread_id)
);

CREATE INDEX drafts_user_updated_idx ON drafts(user_id, updated_at DESC);
