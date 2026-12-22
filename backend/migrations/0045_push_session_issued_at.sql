ALTER TABLE push_devices
    ADD COLUMN IF NOT EXISTS session_issued_at TIMESTAMPTZ;
