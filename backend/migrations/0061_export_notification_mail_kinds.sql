-- Extend mail_outbox.kind to deliver real Zero-Peek DM consent reminders and
-- workspace migration export notifications asynchronously via the persistent mail worker.
ALTER TABLE mail_outbox
    DROP CONSTRAINT IF EXISTS mail_outbox_kind_check,
    ADD CONSTRAINT mail_outbox_kind_check
        CHECK (kind IN (
            'password_reset',
            'verify',
            'workspace_invite',
            'password_changed_notice',
            'export_consent_reminder',
            'workspace_migration_notice'
        ));

-- Also ensure data_import_batch_items allows tracking batch-added channel_member rows for rollback.
ALTER TABLE data_import_batch_items
    DROP CONSTRAINT IF EXISTS data_import_batch_items_entity_type_check,
    ADD CONSTRAINT data_import_batch_items_entity_type_check
        CHECK (entity_type IN ('category', 'channel', 'channel_member', 'message', 'file', 'user', 'membership', 'reaction', 'pin'));
