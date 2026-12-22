ALTER TABLE channels DROP CONSTRAINT channels_kind_check;
ALTER TABLE channels
    ADD CONSTRAINT channels_kind_check
    CHECK (kind IN ('public', 'private', 'direct'));

ALTER TABLE channels ADD COLUMN dm_key text;

CREATE UNIQUE INDEX channels_workspace_dm_key_idx
    ON channels(workspace_id, dm_key)
    WHERE kind = 'direct';

ALTER TABLE channels
    ADD CONSTRAINT channels_direct_dm_key_check
    CHECK ((kind = 'direct') = (dm_key IS NOT NULL));
