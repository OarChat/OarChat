ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS session_token_hash TEXT,
    ADD COLUMN IF NOT EXISTS session_token_version INTEGER,
    ADD COLUMN IF NOT EXISTS session_expires_at TIMESTAMPTZ;

CREATE INDEX IF NOT EXISTS push_devices_session_token_hash_idx
    ON push_devices(session_token_hash)
    WHERE session_token_hash IS NOT NULL;

CREATE INDEX IF NOT EXISTS push_devices_session_expires_idx
    ON push_devices(session_expires_at)
    WHERE session_expires_at IS NOT NULL;

CREATE TABLE IF NOT EXISTS push_message_intents (
    message_id UUID PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    channel_id UUID NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    processed_at TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS push_message_intents_pending_idx
    ON push_message_intents(created_at ASC)
    WHERE processed_at IS NULL;

CREATE INDEX IF NOT EXISTS push_message_intents_cleanup_idx
    ON push_message_intents(created_at ASC)
    WHERE processed_at IS NOT NULL;
