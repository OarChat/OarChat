ALTER TABLE channel_members
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();

ALTER TABLE memberships
    ADD COLUMN updated_at timestamptz NOT NULL DEFAULT now();
