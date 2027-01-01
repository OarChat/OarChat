-- 0092_issue_projects_roadmap.sql
-- Add optional start_date to issue_projects for native Roadmap timeline spans.

ALTER TABLE issue_projects
    ADD COLUMN IF NOT EXISTS start_date TEXT;
