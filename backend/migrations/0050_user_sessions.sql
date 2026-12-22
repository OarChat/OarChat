CREATE TABLE user_sessions (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    token_version INTEGER NOT NULL,
    refresh_token_hash TEXT NOT NULL UNIQUE,
    previous_refresh_token_hash TEXT,
    previous_rotated_at TIMESTAMPTZ,
    device_name TEXT NOT NULL DEFAULT '',
    platform TEXT NOT NULL DEFAULT '',
    user_agent TEXT NOT NULL DEFAULT '',
    last_ip TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_used_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL,
    absolute_expires_at TIMESTAMPTZ,
    revoked_at TIMESTAMPTZ
);

CREATE INDEX user_sessions_user_active_idx
    ON user_sessions(user_id, last_used_at DESC)
    WHERE revoked_at IS NULL;

CREATE INDEX user_sessions_expires_idx
    ON user_sessions(expires_at);

CREATE TABLE user_session_rotated_tokens (
    token_hash TEXT PRIMARY KEY,
    session_id UUID NOT NULL REFERENCES user_sessions(id) ON DELETE CASCADE,
    rotated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    expires_at TIMESTAMPTZ NOT NULL
);

CREATE INDEX user_session_rotated_tokens_session_idx
    ON user_session_rotated_tokens(session_id);

CREATE INDEX user_session_rotated_tokens_expires_idx
    ON user_session_rotated_tokens(expires_at);

ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS session_id UUID REFERENCES user_sessions(id) ON DELETE CASCADE;

CREATE INDEX IF NOT EXISTS push_devices_session_id_idx
    ON push_devices(session_id)
    WHERE session_id IS NOT NULL;
