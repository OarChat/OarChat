-- 0093_issue_labels.sql
-- Workspace-scoped reusable issue label catalog with semantic color tokens & descriptions.

CREATE TABLE IF NOT EXISTS issue_labels (
    id           UUID PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name         TEXT NOT NULL,
    name_lower   TEXT NOT NULL,
    color_token  TEXT NOT NULL DEFAULT 'blue',
    description  TEXT NOT NULL DEFAULT '',
    created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    UNIQUE (workspace_id, name_lower)
);

CREATE INDEX IF NOT EXISTS idx_issue_labels_workspace
    ON issue_labels (workspace_id, name_lower);
