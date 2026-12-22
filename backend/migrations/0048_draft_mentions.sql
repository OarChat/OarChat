-- Persist per-span mention targets (member UUID or explicit broadcast `__all__`)
-- alongside draft text so restoring a draft across channel switches, restarts,
-- or devices never turns a personal mention of a member named `all` into a broadcast.
ALTER TABLE drafts
    ADD COLUMN IF NOT EXISTS mentions jsonb NOT NULL DEFAULT '[]'::jsonb;
