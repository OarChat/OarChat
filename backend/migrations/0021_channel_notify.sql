-- SET-09: per-channel notification overrides.
--
-- `inherit` keeps the existing global preference; `all`, `mentions`, and
-- `none` override it for this membership. Direct messages have no row by
-- default and are treated as `all` by the client policy layer.
ALTER TABLE channel_members
    ADD COLUMN notify_level text NOT NULL DEFAULT 'inherit'
    CHECK (notify_level IN ('inherit', 'all', 'mentions', 'none'));
