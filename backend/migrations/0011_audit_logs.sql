CREATE TABLE audit_logs (
    id bigserial PRIMARY KEY,
    workspace_id uuid REFERENCES workspaces(id) ON DELETE CASCADE,
    actor_id uuid REFERENCES users(id) ON DELETE SET NULL,
    action text NOT NULL,
    target_type text NOT NULL,
    target_id text NOT NULL,
    meta jsonb NOT NULL DEFAULT '{}'::jsonb,
    ip text,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX audit_logs_workspace_created_idx
    ON audit_logs(workspace_id, created_at DESC, id DESC);

CREATE INDEX audit_logs_workspace_action_idx
    ON audit_logs(workspace_id, action, id DESC);
