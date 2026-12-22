CREATE TABLE session_revocations (
    token_hash text PRIMARY KEY,
    expires_at timestamptz NOT NULL
);

CREATE INDEX session_revocations_expires_at_idx ON session_revocations (expires_at);
