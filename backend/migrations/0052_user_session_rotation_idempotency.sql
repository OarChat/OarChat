ALTER TABLE user_sessions
    ADD COLUMN IF NOT EXISTS previous_rotation_attempt_hash TEXT,
    ADD COLUMN IF NOT EXISTS previous_rotation_result_enc BYTEA;
