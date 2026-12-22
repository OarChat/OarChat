-- SET-20: workspace invite codes.
--
-- Only the SHA-256 hash of the 8-character code is stored; the plaintext code
-- is returned once at creation time. `used_count` is incremented with a
-- guarded UPDATE so concurrent accepts cannot exceed `max_uses`.
CREATE TABLE workspace_invites (
    id uuid PRIMARY KEY,
    workspace_id uuid NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    code_hash text NOT NULL UNIQUE,
    role text NOT NULL DEFAULT 'member' CHECK (role IN ('admin', 'member')),
    created_by uuid NOT NULL REFERENCES users(id),
    expires_at timestamptz NOT NULL,
    max_uses integer NOT NULL DEFAULT 20 CHECK (max_uses > 0),
    used_count integer NOT NULL DEFAULT 0 CHECK (used_count >= 0 AND used_count <= max_uses),
    revoked_at timestamptz,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX workspace_invites_workspace_created_idx
    ON workspace_invites (workspace_id, created_at DESC);
