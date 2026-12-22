CREATE TABLE oauth_login_attempts (
    id uuid PRIMARY KEY,
    provider text NOT NULL CHECK (provider IN ('github', 'google')),
    invite_code text,
    redirect_uri text NOT NULL,
    client_challenge text NOT NULL,
    client_kind text NOT NULL DEFAULT 'manual' CHECK (client_kind IN ('manual', 'web')),
    provider_verifier text,
    callback_started boolean NOT NULL DEFAULT false,
    handoff_hash text,
    identity jsonb,
    failed_attempts integer NOT NULL DEFAULT 0,
    expires_at timestamptz NOT NULL DEFAULT (now() + interval '10 minutes')
);

CREATE INDEX oauth_login_attempts_expires_at_idx ON oauth_login_attempts (expires_at);
