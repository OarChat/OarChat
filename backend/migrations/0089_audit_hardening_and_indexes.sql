-- Wave 2 audit hardening: missing expression, partial, and FK cascade indexes
-- for OAuth/SSO revocation purges, active webhook listings, pending upload scans,
-- and message/channel cascade deletes (S1-7 & S2-6).

CREATE INDEX IF NOT EXISTS idx_oauth_login_attempts_email_lower
    ON oauth_login_attempts ((lower(identity->'email'->>'address')))
    WHERE lower(identity->'email'->>'address') IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_sso_auth_attempts_verified_email_lower
    ON sso_auth_attempts ((lower(verified_email)))
    WHERE verified_email IS NOT NULL;

CREATE INDEX IF NOT EXISTS incoming_webhooks_ws_active_created_idx
    ON incoming_webhooks (workspace_id, created_at DESC, id DESC)
    WHERE revoked_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_saved_messages_message_id
    ON saved_messages (message_id);

CREATE INDEX IF NOT EXISTS idx_later_items_message_id
    ON later_items (message_id);

CREATE INDEX IF NOT EXISTS idx_files_pending_uploads
    ON files (COALESCE(upload_started_at, presign_expires_at) ASC)
    WHERE uploaded_at IS NULL;

CREATE INDEX IF NOT EXISTS idx_push_outbox_message_id
    ON push_outbox (message_id);

CREATE INDEX IF NOT EXISTS idx_push_outbox_channel_id
    ON push_outbox (channel_id);

CREATE INDEX IF NOT EXISTS idx_drafts_channel_id
    ON drafts (channel_id);

CREATE INDEX IF NOT EXISTS idx_drafts_thread_id
    ON drafts (thread_id)
    WHERE thread_id IS NOT NULL;

CREATE INDEX IF NOT EXISTS idx_thread_reads_root_message_id
    ON thread_reads (root_message_id);
