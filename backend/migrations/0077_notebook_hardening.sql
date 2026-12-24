-- Notebook E2EE hardening:
-- 1. Single-flight upload leases and explicit 15-minute presign expiry on
--    `notebook_blobs` so concurrent retries use unique object keys and expired
--    pending reservations cannot bypass workspace storage quotas.
-- 2. `notebook_note_tombstones` for incremental `since_version` sync of
--    permanent deletions, unshares, channel deletions, and channel removals.
--    Intentionally avoids an FK to `workspaces(id)` so tombstone inserts from
--    membership/guest triggers never acquire an implicit `workspaces FOR KEY SHARE`
--    lock after `memberships` (preventing AB-BA deadlocks with workspace seat ops).
-- 3. Deterministic canonical lock order + per-workspace `sync_seq` advisory
--    serialization across triggers (`demote_notebook_notes_on_channel_delete`
--    and `FOR EACH STATEMENT` transition-table triggers on `channel_members`)
--    to eliminate out-of-order commit gaps and multi-channel AB-BA deadlocks.

ALTER TABLE notebook_blobs
    ADD COLUMN IF NOT EXISTS upload_started_at timestamptz,
    ADD COLUMN IF NOT EXISTS upload_lease uuid,
    ADD COLUMN IF NOT EXISTS presign_expires_at timestamptz NOT NULL DEFAULT (now() + interval '15 minutes');

UPDATE notebook_blobs
   SET presign_expires_at = created_at + interval '15 minutes'
 WHERE uploaded_at IS NULL
   AND presign_expires_at > created_at + interval '15 minutes';

CREATE INDEX IF NOT EXISTS notebook_blobs_pending_idx
    ON notebook_blobs (presign_expires_at ASC)
    WHERE uploaded_at IS NULL;

CREATE TABLE IF NOT EXISTS notebook_note_tombstones (
    id uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    workspace_id uuid NOT NULL,
    note_id uuid NOT NULL,
    target_user_id uuid,
    channel_id uuid,
    sync_seq bigint NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS notebook_note_tombstones_ws_sync_idx
    ON notebook_note_tombstones (workspace_id, sync_seq ASC);

CREATE INDEX IF NOT EXISTS notebook_note_tombstones_created_idx
    ON notebook_note_tombstones (created_at ASC);

CREATE OR REPLACE FUNCTION demote_notebook_notes_on_channel_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    v_has_notes boolean;
BEGIN
    -- Short-circuit when the parent workspace itself is being cascade-deleted.
    IF NOT EXISTS (SELECT 1 FROM workspaces WHERE id = OLD.workspace_id) THEN
        RETURN OLD;
    END IF;

    SELECT EXISTS (
        SELECT 1 FROM notebook_notes WHERE channel_id = OLD.id
    ) INTO v_has_notes;
    IF NOT v_has_notes THEN
        RETURN OLD;
    END IF;

    -- Lock affected notes in deterministic id order BEFORE taking the
    -- per-workspace sync_seq advisory lock to preserve canonical lock order.
    PERFORM 1
      FROM notebook_notes
     WHERE channel_id = OLD.id
     ORDER BY id ASC
     FOR UPDATE;

    PERFORM pg_advisory_xact_lock(
        hashtext('oarchat_nb_sync_seq'),
        hashtext(OLD.workspace_id::text)
    );

    -- Fan out per-user tombstones to all channel members and envelope holders
    -- (excluding note owner) so clients still receive deletions after channel removal.
    INSERT INTO notebook_note_tombstones (workspace_id, note_id, target_user_id, channel_id, sync_seq)
    SELECT r.workspace_id, r.note_id, r.target_user_id, NULL, nextval('notebook_sync_seq')
      FROM (
          SELECT DISTINCT n.workspace_id, n.id AS note_id, u.user_id AS target_user_id
            FROM notebook_notes n
            JOIN (
                SELECT cm.user_id, cm.channel_id AS ch_id, NULL::uuid AS note_id
                  FROM channel_members cm
                 WHERE cm.channel_id = OLD.id
                UNION
                SELECT e.recipient_user_id AS user_id, n2.channel_id AS ch_id, e.note_id
                  FROM notebook_note_envelopes e
                  JOIN notebook_notes n2 ON n2.id = e.note_id
                 WHERE n2.channel_id = OLD.id
            ) u ON (u.note_id IS NULL AND u.ch_id = n.channel_id) OR u.note_id = n.id
           WHERE n.channel_id = OLD.id
             AND u.user_id <> n.owner_id
      ) r
     ORDER BY r.note_id ASC, r.target_user_id ASC;

    DELETE FROM notebook_note_envelopes e
     USING notebook_notes n
     WHERE e.note_id = n.id
       AND n.channel_id = OLD.id
       AND e.recipient_user_id <> n.owner_id;

    UPDATE notebook_notes
       SET scope = 'private',
           channel_id = NULL,
           archived_channel_id = OLD.id,
           version = version + 1,
           sync_seq = nextval('notebook_sync_seq'),
           updated_at = now()
     WHERE channel_id = OLD.id;

    RETURN OLD;
END;
$$;

CREATE OR REPLACE FUNCTION sync_notebook_on_channel_member_insert()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    v_note_ids uuid[];
    v_ws_ids uuid[];
    v_ws_id uuid;
BEGIN
    -- Statement-level lock: lock ALL affected notes across ALL inserted
    -- channels in a single deterministic `id ASC` pass BEFORE acquiring any
    -- per-workspace `sync_seq` advisory lock (eliminates multi-channel AB-BA
    -- and prevents READ COMMITTED phantom rows during the subsequent UPDATE).
    SELECT array_agg(locked.id ORDER BY locked.id ASC),
           array_agg(DISTINCT locked.workspace_id ORDER BY locked.workspace_id ASC)
      INTO v_note_ids, v_ws_ids
      FROM (
          SELECT n.id, n.workspace_id
            FROM notebook_notes n
           WHERE n.channel_id IN (SELECT DISTINCT channel_id FROM new_rows)
           ORDER BY n.id ASC
           FOR UPDATE
      ) locked;

    IF v_note_ids IS NULL OR array_length(v_note_ids, 1) IS NULL THEN
        RETURN NULL;
    END IF;

    FOREACH v_ws_id IN ARRAY v_ws_ids
    LOOP
        PERFORM pg_advisory_xact_lock(
            hashtext('oarchat_nb_sync_seq'),
            hashtext(v_ws_id::text)
        );
    END LOOP;

    UPDATE notebook_notes
       SET sync_seq = nextval('notebook_sync_seq')
     WHERE id = ANY(v_note_ids);

    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS trg_sync_notebook_on_channel_member_insert ON channel_members;
CREATE TRIGGER trg_sync_notebook_on_channel_member_insert
    AFTER INSERT ON channel_members
    REFERENCING NEW TABLE AS new_rows
    FOR EACH STATEMENT
    EXECUTE FUNCTION sync_notebook_on_channel_member_insert();

CREATE OR REPLACE FUNCTION tombstone_notebook_on_channel_member_delete()
RETURNS trigger
LANGUAGE plpgsql
AS $$
DECLARE
    v_ws_ids uuid[];
    v_ws_id uuid;
BEGIN
    -- Collect target workspaces directly from `old_rows JOIN channels` BEFORE
    -- reading `notebook_notes` so a concurrent 0->1 note insert/share in the
    -- same channel cannot slip past an unlocked `notebook_notes` pre-check.
    -- When `DELETE FROM channels` / `DELETE FROM workspaces` cascades here, the
    -- `channels` row is already gone so `v_ws_ids` is NULL and this short-circuits.
    SELECT array_agg(DISTINCT c.workspace_id ORDER BY c.workspace_id ASC)
      INTO v_ws_ids
      FROM old_rows o
      JOIN channels c ON c.id = o.channel_id
     WHERE EXISTS (SELECT 1 FROM workspaces w WHERE w.id = c.workspace_id);

    IF v_ws_ids IS NULL OR array_length(v_ws_ids, 1) IS NULL THEN
        RETURN NULL;
    END IF;

    -- Acquire per-workspace `sync_seq` advisory locks in deterministic
    -- `workspace_id ASC` order BEFORE reading `notebook_notes` or advancing
    -- `notebook_sync_seq`.
    FOREACH v_ws_id IN ARRAY v_ws_ids
    LOOP
        PERFORM pg_advisory_xact_lock(
            hashtext('oarchat_nb_sync_seq'),
            hashtext(v_ws_id::text)
        );
    END LOOP;

    INSERT INTO notebook_note_tombstones (workspace_id, note_id, target_user_id, channel_id, sync_seq)
    SELECT r.workspace_id, r.note_id, r.user_id, NULL, nextval('notebook_sync_seq')
      FROM (
          SELECT DISTINCT n.workspace_id, n.id AS note_id, o.user_id
            FROM notebook_notes n
            JOIN old_rows o ON o.channel_id = n.channel_id
           WHERE n.workspace_id = ANY(v_ws_ids)
      ) r
     ORDER BY r.workspace_id ASC, r.note_id ASC, r.user_id ASC;

    RETURN NULL;
END;
$$;

DROP TRIGGER IF EXISTS trg_tombstone_notebook_on_channel_member_delete ON channel_members;
CREATE TRIGGER trg_tombstone_notebook_on_channel_member_delete
    AFTER DELETE ON channel_members
    REFERENCING OLD TABLE AS old_rows
    FOR EACH STATEMENT
    EXECUTE FUNCTION tombstone_notebook_on_channel_member_delete();
