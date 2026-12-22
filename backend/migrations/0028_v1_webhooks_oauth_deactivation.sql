-- V1.0 closure: member/account deactivation, OAuth identities, and Slack-compatible incoming webhooks.

ALTER TABLE users
    ADD COLUMN IF NOT EXISTS deactivated_at timestamptz;

ALTER TABLE memberships
    ADD COLUMN IF NOT EXISTS deactivated_at timestamptz;

CREATE TABLE IF NOT EXISTS oauth_identities (
    provider text NOT NULL CHECK (provider IN ('github', 'google')),
    provider_user_id text NOT NULL,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    email text,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (provider, provider_user_id)
);

CREATE INDEX IF NOT EXISTS oauth_identities_user_idx
    ON oauth_identities (user_id);

CREATE TABLE IF NOT EXISTS incoming_webhooks (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    channel_id uuid NOT NULL REFERENCES channels(id) ON DELETE CASCADE,
    created_by uuid NOT NULL REFERENCES users(id),
    name text NOT NULL,
    token_hash text NOT NULL UNIQUE,
    token_prefix text NOT NULL,
    last_used_at timestamptz,
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS incoming_webhooks_channel_created_idx
    ON incoming_webhooks (channel_id, created_at DESC);
