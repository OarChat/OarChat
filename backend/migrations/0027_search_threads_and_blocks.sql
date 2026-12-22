-- Upgrade full-message search index to cover both main channel messages and
-- thread replies, including optional extracted `search_text` from structured
-- `blocks` payloads.
CREATE INDEX IF NOT EXISTS idx_messages_searchable_trgm
    ON messages USING GIN ((COALESCE(body ->> 'search_text', body ->> 'text', '')) gin_trgm_ops)
    WHERE deleted_at IS NULL;
