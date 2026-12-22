-- Durably record deferred email-targeted workspace invites for accounts that
-- registered or signed in before verifying email ownership, so completing
-- email verification on any device or after restarting a native client grants
-- the invited workspace membership without storing plaintext invite codes.
CREATE TABLE IF NOT EXISTS pending_invite_acceptances (
    user_id uuid NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    invite_id uuid NOT NULL REFERENCES workspace_invites(id) ON DELETE CASCADE,
    created_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (user_id, invite_id)
);

CREATE INDEX IF NOT EXISTS pending_invite_acceptances_user_idx
    ON pending_invite_acceptances (user_id, created_at ASC);
