-- 0091_issues_git_branch_config.sql
-- Adds workspace-level Git branch naming convention settings to `workspace_issue_counters`
-- and per-issue manual override tracking (`git_branch_custom`) to `issues`.

ALTER TABLE workspace_issue_counters
    ADD COLUMN IF NOT EXISTS branch_format TEXT NOT NULL DEFAULT 'type_key_slug',
    ADD COLUMN IF NOT EXISTS branch_default_prefix TEXT NOT NULL DEFAULT 'feat',
    ADD COLUMN IF NOT EXISTS branch_auto_fix_for_bug BOOLEAN NOT NULL DEFAULT TRUE,
    ADD COLUMN IF NOT EXISTS branch_cjk_key_only BOOLEAN NOT NULL DEFAULT TRUE;

ALTER TABLE issues
    ADD COLUMN IF NOT EXISTS git_branch_custom BOOLEAN NOT NULL DEFAULT FALSE;
