-- 0090_pilot_orchestration.sql
-- OarChat Pilot: Multi-Agent Coding Orchestration inside Workspace Apps.
-- Outbound-only runner connections (`ocp_live_*` SHA-256 hashed Bearer tokens),
-- Project-first workspace hierarchy, Ed25519-signed permission gates, and
-- blind E2EE relay routing.

CREATE TABLE IF NOT EXISTS pilot_hosts (
    id                 TEXT PRIMARY KEY,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    name               TEXT NOT NULL,
    token_hash         TEXT NOT NULL UNIQUE,
    os_name            TEXT NOT NULL DEFAULT '',
    arch               TEXT NOT NULL DEFAULT '',
    runner_version     TEXT NOT NULL DEFAULT '',
    status             TEXT NOT NULL DEFAULT 'pending', -- 'online' | 'offline' | 'pending'
    transport_kind     TEXT NOT NULL DEFAULT 'pending', -- 'uds_local' | 'ws_relay' | 'pending'
    latency_ms         DOUBLE PRECISION,
    uds_path           TEXT,
    runner_x25519_pubkey_b64 TEXT,
    active_workspaces  INTEGER NOT NULL DEFAULT 0,
    harnesses_json     JSONB NOT NULL DEFAULT '[]'::jsonb,
    last_seen_at       TIMESTAMPTZ,
    created_by         UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_pilot_hosts_ws
    ON pilot_hosts (workspace_id, deleted_at, created_at DESC);

CREATE TABLE IF NOT EXISTS pilot_projects (
    id                 TEXT PRIMARY KEY,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    host_id            TEXT REFERENCES pilot_hosts(id) ON DELETE SET NULL,
    name               TEXT NOT NULL,
    repo_path          TEXT NOT NULL,
    icon_badge         TEXT NOT NULL DEFAULT '',
    accent_kind        TEXT NOT NULL DEFAULT 'ink',
    default_branch     TEXT NOT NULL DEFAULT 'main',
    created_by         UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    deleted_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_pilot_projects_ws
    ON pilot_projects (workspace_id, deleted_at, created_at ASC);

CREATE TABLE IF NOT EXISTS pilot_workspaces (
    id                 TEXT PRIMARY KEY,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    project_id         TEXT REFERENCES pilot_projects(id) ON DELETE SET NULL,
    host_id            TEXT REFERENCES pilot_hosts(id) ON DELETE SET NULL,
    title              TEXT NOT NULL,
    branch             TEXT NOT NULL DEFAULT '',
    base_ref           TEXT NOT NULL DEFAULT 'main',
    isolation_mode     TEXT NOT NULL DEFAULT 'worktree', -- 'worktree' | 'local' | 'existing'
    ref_mode           TEXT NOT NULL DEFAULT 'branch_off', -- 'branch_off' | 'checkout'
    launch_mode        TEXT NOT NULL DEFAULT 'chat', -- 'chat' | 'terminal'
    worktree_path      TEXT NOT NULL DEFAULT '',
    status             TEXT NOT NULL DEFAULT 'idle', -- 'working' | 'needs_input' | 'review' | 'idle' | 'done' | 'archived'
    provider           TEXT NOT NULL DEFAULT 'codex',
    model              TEXT NOT NULL DEFAULT 'gpt-5.4',
    agent_mode         TEXT NOT NULL DEFAULT 'plan',
    pinned             BOOLEAN NOT NULL DEFAULT FALSE,
    unread             BOOLEAN NOT NULL DEFAULT FALSE,
    pr_number          INTEGER,
    pr_status          TEXT, -- 'open' | 'merged' | 'draft'
    ci_status          TEXT, -- 'passed' | 'running' | 'failed' | 'none'
    additions          INTEGER NOT NULL DEFAULT 0,
    deletions          INTEGER NOT NULL DEFAULT 0,
    context_used_pct   DOUBLE PRECISION NOT NULL DEFAULT 0,
    created_by         UUID REFERENCES users(id) ON DELETE SET NULL,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    archived_at        TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_pilot_workspaces_ws
    ON pilot_workspaces (workspace_id, archived_at, updated_at DESC);

CREATE INDEX IF NOT EXISTS idx_pilot_workspaces_project
    ON pilot_workspaces (project_id, archived_at, updated_at DESC);

CREATE TABLE IF NOT EXISTS pilot_agents (
    id                 TEXT PRIMARY KEY,
    pilot_workspace_id TEXT NOT NULL REFERENCES pilot_workspaces(id) ON DELETE CASCADE,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    provider           TEXT NOT NULL DEFAULT 'codex',
    model              TEXT NOT NULL DEFAULT 'gpt-5.4',
    agent_mode         TEXT NOT NULL DEFAULT 'plan',
    status             TEXT NOT NULL DEFAULT 'idle', -- 'working' | 'needs_input' | 'idle' | 'done' | 'error'
    title              TEXT NOT NULL DEFAULT '',
    context_used_pct   DOUBLE PRECISION NOT NULL DEFAULT 0,
    worked_secs        BIGINT NOT NULL DEFAULT 0,
    started_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_pilot_agents_pws
    ON pilot_agents (pilot_workspace_id, started_at ASC);

CREATE TABLE IF NOT EXISTS pilot_timeline_events (
    id                 TEXT PRIMARY KEY,
    pilot_workspace_id TEXT NOT NULL REFERENCES pilot_workspaces(id) ON DELETE CASCADE,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    agent_id           TEXT REFERENCES pilot_agents(id) ON DELETE SET NULL,
    seq                BIGSERIAL NOT NULL,
    kind               TEXT NOT NULL, -- 'user' | 'assistant' | 'tool_trace' | 'permission' | 'system' | 'steer'
    role_label         TEXT,
    content            TEXT NOT NULL DEFAULT '',
    tool_name          TEXT,
    tool_command       TEXT,
    tool_status        TEXT,
    tool_duration_ms   BIGINT,
    permission_id      TEXT,
    file_path          TEXT,
    line_number        INTEGER,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_pilot_timeline_pws_seq
    ON pilot_timeline_events (pilot_workspace_id, seq ASC);

CREATE TABLE IF NOT EXISTS pilot_permissions (
    id                   TEXT PRIMARY KEY,
    pilot_workspace_id   TEXT NOT NULL REFERENCES pilot_workspaces(id) ON DELETE CASCADE,
    workspace_id         UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    agent_id             TEXT REFERENCES pilot_agents(id) ON DELETE SET NULL,
    tool_name            TEXT NOT NULL,
    command_preview      TEXT NOT NULL,
    command_sha256       TEXT NOT NULL,
    cwd                  TEXT NOT NULL DEFAULT '',
    risk_level           TEXT NOT NULL DEFAULT 'high', -- 'high' | 'medium' | 'low'
    status               TEXT NOT NULL DEFAULT 'pending', -- 'pending' | 'approved' | 'denied' | 'expired'
    nonce                TEXT NOT NULL,
    expires_at           TIMESTAMPTZ NOT NULL,
    signed_approval_json JSONB,
    resolved_by          UUID REFERENCES users(id) ON DELETE SET NULL,
    resolved_by_device   TEXT,
    resolved_at          TIMESTAMPTZ,
    created_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS idx_pilot_permissions_pws_status
    ON pilot_permissions (pilot_workspace_id, status, created_at DESC);

CREATE TABLE IF NOT EXISTS pilot_device_keys (
    id                 TEXT PRIMARY KEY,
    user_id            UUID NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    workspace_id       UUID NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
    device_label       TEXT NOT NULL,
    ed25519_pubkey_b64 TEXT NOT NULL,
    x25519_pubkey_b64  TEXT,
    created_at         TIMESTAMPTZ NOT NULL DEFAULT now(),
    revoked_at         TIMESTAMPTZ
);

CREATE INDEX IF NOT EXISTS idx_pilot_device_keys_user
    ON pilot_device_keys (user_id, workspace_id, revoked_at);
