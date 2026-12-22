-- SET-02: server-side user preferences.
--
-- The whole preference object lives in one JSONB column so new settings can be
-- added without a migration. The API rejects non-object payloads, and this
-- constraint keeps the same invariant at the storage layer.
CREATE TABLE user_preferences (
    user_id uuid PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    data jsonb NOT NULL DEFAULT '{}'::jsonb,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT user_preferences_data_is_object
        CHECK (jsonb_typeof(data) = 'object')
);
