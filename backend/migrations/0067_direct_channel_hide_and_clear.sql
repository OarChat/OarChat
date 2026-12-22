-- Per-user DM visibility (close/hide from sidebar) and one-sided chat history clear watermark.
--
-- `hidden_at`: When non-NULL on a `kind = 'direct'` channel membership, the DM is hidden from
-- that user's channel/DM list while keeping full membership so incoming messages or explicitly
-- reopening the DM automatically clears `hidden_at` and restores history seamlessly.
--
-- `cleared_before_seq`: Per-user watermark; messages with `seq <= cleared_before_seq` are hidden
-- from that user's message stream, previews, unreads, pins, mentions, search, threads, saved,
-- later, and files queries without affecting other participants or workspace compliance exports.

ALTER TABLE channel_members
    ADD COLUMN IF NOT EXISTS hidden_at timestamptz NULL,
    ADD COLUMN IF NOT EXISTS cleared_before_seq bigint NOT NULL DEFAULT 0;

DO $$
BEGIN
    IF NOT EXISTS (
        SELECT 1
        FROM pg_constraint
        WHERE conrelid = 'channel_members'::regclass
          AND conname = 'channel_members_cleared_before_seq_nonneg'
    ) THEN
        ALTER TABLE channel_members
            ADD CONSTRAINT channel_members_cleared_before_seq_nonneg
            CHECK (cleared_before_seq >= 0) NOT VALID;
    END IF;
END $$;

ALTER TABLE channel_members
    VALIDATE CONSTRAINT channel_members_cleared_before_seq_nonneg;

-- Partial index covering only hidden channel memberships so `send_message`
-- unhiding (`WHERE channel_id = $1 AND hidden_at IS NOT NULL`) stays O(hidden)
-- without scanning active memberships or duplicating `idx_channel_members_user`.
CREATE INDEX IF NOT EXISTS channel_members_channel_hidden_idx
    ON channel_members(channel_id, user_id)
    WHERE hidden_at IS NOT NULL;
