-- 0090_issues.sql
-- OarChat Issues: Native Linear-style Issue Tracking, Triage, Cycles & Projects
-- deeply integrated with Channels, Notebook, Beacon & Live Support under 4-Role RBAC.

CREATE TABLE IF NOT EXISTS workspace_issue_counters (
    workspace_id  UUID PRIMARY KEY REFERENCES workspaces(id) ON DELETE CASCADE,
    prefix        TEXT NOT NULL DEFAULT 'OAR',
    next_number   INTEGER NOT NULL DEFAULT 1,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS issue_projects (
    id                UUID PRIMARY KEY,
    workspace_id      UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name              TEXT NOT NULL,
    description       TEXT NOT NULL DEFAULT '',
    status            TEXT NOT NULL DEFAULT 'in_progress',
    lead_id           UUID REFERENCES users(id) ON DELETE SET NULL,
    target_date       TEXT,
    channel_id        UUID REFERENCES channels(id) ON DELETE SET NULL,
    notebook_note_id  UUID,
    notebook_title    TEXT,
    created_by        UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at        TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at        TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_issue_projects_ws
    ON issue_projects (workspace_id, deleted_at, created_at DESC);

CREATE TABLE IF NOT EXISTS issue_cycles (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name          TEXT NOT NULL,
    status        TEXT NOT NULL DEFAULT 'active', -- 'active' | 'upcoming' | 'completed'
    starts_at     TIMESTAMPTZ NOT NULL,
    ends_at       TIMESTAMPTZ NOT NULL,
    created_by    UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_issue_cycles_ws
    ON issue_cycles (workspace_id, starts_at DESC);

CREATE TABLE IF NOT EXISTS issues (
    id                         UUID PRIMARY KEY,
    workspace_id               UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    number                     INTEGER NOT NULL,
    issue_key                  TEXT NOT NULL,
    title                      TEXT NOT NULL,
    description                TEXT NOT NULL DEFAULT '',
    status                     TEXT NOT NULL DEFAULT 'todo',
    priority                   TEXT NOT NULL DEFAULT 'medium',
    assignee_id                UUID REFERENCES users(id) ON DELETE SET NULL,
    creator_id                 UUID REFERENCES users(id) ON DELETE SET NULL,
    channel_id                 UUID REFERENCES channels(id) ON DELETE SET NULL,
    project_id                 UUID REFERENCES issue_projects(id) ON DELETE SET NULL,
    cycle_id                   UUID REFERENCES issue_cycles(id) ON DELETE SET NULL,
    labels_json                JSONB NOT NULL DEFAULT '[]'::jsonb,
    source_type                TEXT, -- 'chat' | 'beacon' | 'support' | 'github'
    source_label               TEXT,
    source_quote               TEXT,
    source_message_id          UUID REFERENCES messages(id) ON DELETE SET NULL,
    source_beacon_node_id      TEXT,
    source_support_session_id  UUID,
    notebook_note_id           UUID,
    notebook_title             TEXT,
    git_branch                 TEXT NOT NULL DEFAULT '',
    pr_ref                     TEXT,
    card_message_id            UUID REFERENCES messages(id) ON DELETE SET NULL,
    snoozed_until              TIMESTAMPTZ,
    created_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at                 TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at                 TIMESTAMPTZ,
    UNIQUE (workspace_id, number)
);

CREATE INDEX IF NOT EXISTS idx_issues_ws_active
    ON issues (workspace_id, deleted_at, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_issues_ws_channel
    ON issues (workspace_id, channel_id, deleted_at, updated_at DESC)
    WHERE channel_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_issues_ws_key
    ON issues (workspace_id, issue_key)
    WHERE deleted_at IS NULL;

CREATE TABLE IF NOT EXISTS issue_subtasks (
    id          UUID PRIMARY KEY,
    issue_id    UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    title       TEXT NOT NULL,
    done        BOOLEAN NOT NULL DEFAULT FALSE,
    sort_order  INTEGER NOT NULL DEFAULT 0,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_issue_subtasks_issue
    ON issue_subtasks (issue_id, sort_order ASC, created_at ASC);

CREATE TABLE IF NOT EXISTS issue_activities (
    id          UUID PRIMARY KEY,
    issue_id    UUID NOT NULL REFERENCES issues(id) ON DELETE CASCADE,
    actor_id    UUID REFERENCES users(id) ON DELETE SET NULL,
    actor_name  TEXT NOT NULL DEFAULT '',
    kind        TEXT NOT NULL DEFAULT 'system', -- 'comment' | 'system'
    body        TEXT NOT NULL,
    created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_issue_activities_issue
    ON issue_activities (issue_id, created_at DESC);

CREATE TABLE IF NOT EXISTS issue_git_webhooks (
    id            UUID PRIMARY KEY,
    workspace_id  UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name          TEXT NOT NULL DEFAULT 'Git Auto-State',
    token_hash    TEXT NOT NULL UNIQUE,
    created_by    UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at    TIMESTAMPTZ
);
