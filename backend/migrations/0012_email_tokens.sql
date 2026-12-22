ALTER TABLE users
    ADD COLUMN email_verified boolean NOT NULL DEFAULT false;

CREATE TABLE email_tokens (
    id uuid PRIMARY KEY,
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind text NOT NULL CHECK (kind IN ('verify', 'reset')),
    token_hash text NOT NULL UNIQUE,
    expires_at timestamptz NOT NULL,
    used_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX email_tokens_user_kind_idx
    ON email_tokens(user_id, kind, created_at DESC);

CREATE INDEX email_tokens_expiry_idx
    ON email_tokens(expires_at);
