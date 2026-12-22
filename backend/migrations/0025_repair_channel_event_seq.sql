-- Repair channel event sequences left ahead of `channels.last_seq`.
--
-- Tests and ad-hoc scripts have inserted messages plus `channel_events` rows and
-- later deleted only the messages. The surviving events keep owning their seq,
-- so `create_message` could not insert its next event and every send was rolled
-- back with a duplicate-key error on `channel_events_channel_seq_idx`.
DELETE FROM channel_events e
WHERE e.event_type = 'message.created'
  AND NOT EXISTS (
    SELECT 1
    FROM messages m
    WHERE m.channel_id = e.channel_id
      AND m.id = CASE
        WHEN (e.payload->>'message_id') ~* '^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$'
        THEN (e.payload->>'message_id')::uuid
      END
  );

-- Keep the allocator ahead of anything still in the event log or message table,
-- touching only rows whose `last_seq` actually needs to advance.
WITH repaired AS (
  SELECT
    c.id,
    GREATEST(
      c.last_seq,
      COALESCE((SELECT MAX(m.seq) FROM messages m WHERE m.channel_id = c.id), 0),
      COALESCE((SELECT MAX(e.seq) FROM channel_events e WHERE e.channel_id = c.id), 0)
    ) AS target_seq
  FROM channels c
)
UPDATE channels c
SET last_seq = repaired.target_seq
FROM repaired
WHERE c.id = repaired.id
  AND c.last_seq < repaired.target_seq;
