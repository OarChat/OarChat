CREATE TABLE mail_outbox (
    id uuid PRIMARY KEY,
    kind text NOT NULL CHECK (kind IN ('password_reset', 'verify')),
    email text,
    user_id uuid REFERENCES users(id) ON DELETE CASCADE,
    base_url text NOT NULL,
    attempts integer NOT NULL DEFAULT 0,
    next_attempt_at timestamptz NOT NULL DEFAULT now(),
    sent_at timestamptz,
    abandoned_at timestamptz,
    last_error text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX mail_outbox_pending_idx
    ON mail_outbox (next_attempt_at)
    WHERE sent_at IS NULL AND abandoned_at IS NULL;
