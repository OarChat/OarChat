-- H07: leading user_id indexes for frequent membership lookups.
CREATE INDEX IF NOT EXISTS idx_channel_members_user
    ON channel_members (user_id);

CREATE INDEX IF NOT EXISTS idx_memberships_user_joined
    ON memberships (user_id, joined_at);

-- M14: GIN index for attachment file_id containment checks on active messages.
CREATE INDEX IF NOT EXISTS idx_messages_attachments_gin
    ON messages USING gin ((body -> 'attachments'))
    WHERE deleted_at IS NULL;

-- M15: partial index on avatar_file_id for download visibility and FK ON DELETE SET NULL.
CREATE INDEX IF NOT EXISTS idx_users_avatar_file_id
    ON users (avatar_file_id)
    WHERE avatar_file_id IS NOT NULL;

-- M16: leading message_id index on pinned_messages for message hydration and deletion.
CREATE INDEX IF NOT EXISTS idx_pinned_messages_message_id
    ON pinned_messages (message_id);
