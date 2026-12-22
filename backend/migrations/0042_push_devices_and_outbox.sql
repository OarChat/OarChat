CREATE TABLE push_devices (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    platform TEXT NOT NULL CHECK (platform IN ('ios', 'android')),
    provider TEXT NOT NULL CHECK (provider IN ('apns', 'fcm')),
    token TEXT NOT NULL,
    environment TEXT NOT NULL DEFAULT 'production' CHECK (environment IN ('production', 'sandbox')),
    bundle_id TEXT NOT NULL DEFAULT '',
    locale TEXT NOT NULL DEFAULT 'zh',
    timezone_offset_minutes INTEGER NOT NULL DEFAULT 480,
    device_name TEXT NOT NULL DEFAULT '',
    app_version TEXT NOT NULL DEFAULT '',
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    last_seen_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (provider, token)
);

CREATE INDEX push_devices_user_idx ON push_devices(user_id, last_seen_at DESC);

CREATE TABLE push_outbox (
    id UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    device_id UUID NOT NULL REFERENCES push_devices(id) ON DELETE CASCADE,
    user_id UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    channel_id UUID NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    message_id UUID NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    payload JSONB NOT NULL,
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    claim_lease UUID,
    sent_at TIMESTAMPTZ,
    abandoned_at TIMESTAMPTZ,
    last_error TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (device_id, message_id)
);

CREATE INDEX push_outbox_pending_idx
    ON push_outbox(next_attempt_at ASC)
    WHERE sent_at IS NULL AND abandoned_at IS NULL;

CREATE INDEX push_outbox_cleanup_idx
    ON push_outbox(created_at ASC)
    WHERE sent_at IS NOT NULL OR abandoned_at IS NOT NULL;
