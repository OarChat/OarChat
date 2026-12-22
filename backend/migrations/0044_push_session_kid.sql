ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS session_jwt_kid TEXT;

UPDATE push_devices
SET session_jwt_kid = COALESCE(
    (SELECT NULLIF(config_public->>'active_jwt_kid', '')
     FROM platform_settings
     WHERE domain = 'auth'
     LIMIT 1),
    'kid_bootstrap_primary'
)
WHERE session_jwt_kid IS NULL;

CREATE INDEX IF NOT EXISTS push_devices_session_jwt_kid_idx
    ON push_devices(session_jwt_kid)
    WHERE session_jwt_kid IS NOT NULL;
