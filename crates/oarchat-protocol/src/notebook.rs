use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

dto! {
    /// Zero-knowledge encrypted vault record stored per user on the server.
    ///
    /// The user's Notebook Password is kept strictly separate from the account
    /// login password and never leaves the client. Recovery code wrapping is
    /// completely optional (`has_recovery_code == false` when skipped).
    struct NotebookVaultDto [PartialEq, Eq] {
        user_id: Uuid,
        kdf_algorithm: String,
        kdf_salt_b64: String,
        kdf_mem_kib: u32,
        kdf_iters: u32,
        kdf_parallelism: u32,
        wrapped_master_key_b64: String,
        wrapped_master_key_nonce_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_nonce_b64: Option<String>,
        #[serde(default)]
        has_recovery_code: bool,
        x25519_public_key_b64: String,
        wrapped_x25519_private_key_b64: String,
        wrapped_x25519_private_key_nonce_b64: String,
        key_fingerprint: String,
        vault_version: i64,
        updated_at: DateTime<Utc>,
    }

    struct NotebookVaultResponse [PartialEq, Eq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        vault: Option<NotebookVaultDto>,
    }

    struct SetupNotebookVaultRequest [PartialEq, Eq] {
        kdf_algorithm: String,
        kdf_salt_b64: String,
        kdf_mem_kib: u32,
        kdf_iters: u32,
        kdf_parallelism: u32,
        wrapped_master_key_b64: String,
        wrapped_master_key_nonce_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_nonce_b64: Option<String>,
        x25519_public_key_b64: String,
        wrapped_x25519_private_key_b64: String,
        wrapped_x25519_private_key_nonce_b64: String,
        key_fingerprint: String,
    }

    /// Re-wraps the existing 256-bit Master Key under a new password KEK
    /// without needing to re-encrypt any notes.
    struct RotateNotebookPasswordRequest [PartialEq, Eq] {
        expected_vault_version: i64,
        kdf_algorithm: String,
        kdf_salt_b64: String,
        kdf_mem_kib: u32,
        kdf_iters: u32,
        kdf_parallelism: u32,
        wrapped_master_key_b64: String,
        wrapped_master_key_nonce_b64: String,
    }

    /// Creates, rotates, or removes the optional recovery-code wrap of the Master Key.
    struct UpdateNotebookRecoveryRequest [PartialEq, Eq] {
        expected_vault_version: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recovery_wrapped_master_key_nonce_b64: Option<String>,
    }

    /// Destructively resets a forgotten vault, deleting unreadable personal
    /// notes and installing a newly generated Master Key + X25519 keypair.
    struct ResetNotebookVaultRequest [PartialEq, Eq] {
        setup: SetupNotebookVaultRequest,
    }

    struct NotebookMemberKeyDto [PartialEq, Eq] {
        user_id: Uuid,
        display_name: String,
        x25519_public_key_b64: String,
        key_fingerprint: String,
    }

    struct NotebookChannelMemberKeysResponse [PartialEq, Eq] {
        channel_id: Uuid,
        members: Vec<NotebookMemberKeyDto>,
    }

    /// Per-recipient X25519-ECDH + HKDF-SHA256 + XChaCha20-Poly1305 wrapped DEK.
    struct NotebookNoteEnvelopeDto [PartialEq, Eq] {
        recipient_user_id: Uuid,
        ephemeral_public_key_b64: String,
        wrapped_dek_b64: String,
        wrapped_dek_nonce_b64: String,
        key_epoch: i32,
    }

    /// Zero-knowledge encrypted note DTO. The server never receives plaintext
    /// title, body, tags, captions, or image filenames.
    struct NotebookNoteDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        owner_id: Uuid,
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        archived_channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_id: Option<Uuid>,
        #[serde(default)]
        is_pinned: bool,
        #[serde(default)]
        is_starred: bool,
        #[serde(default)]
        is_locked: bool,
        key_epoch: i32,
        cipher_alg: String,
        ciphertext_b64: String,
        ciphertext_nonce_b64: String,
        content_size_bytes: i64,
        version: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        trashed_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelope: Option<NotebookNoteEnvelopeDto>,
        #[serde(default)]
        member_count: i64,
    }

    struct CreateNotebookNoteRequest [PartialEq, Eq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        folder_id: Option<Uuid>,
        #[serde(default)]
        is_pinned: bool,
        #[serde(default)]
        is_starred: bool,
        #[serde(default)]
        is_locked: bool,
        key_epoch: i32,
        cipher_alg: String,
        ciphertext_b64: String,
        ciphertext_nonce_b64: String,
        envelopes: Vec<NotebookNoteEnvelopeDto>,
    }

    struct UpdateNotebookNoteRequest [PartialEq, Eq] {
        expected_version: i64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_pinned: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_starred: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        is_locked: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cipher_alg: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ciphertext_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ciphertext_nonce_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_epoch: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        envelopes: Option<Vec<NotebookNoteEnvelopeDto>>,
    }

    struct ShareNotebookNoteRequest [PartialEq, Eq] {
        expected_version: i64,
        scope: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        key_epoch: i32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cipher_alg: Option<String>,
        ciphertext_b64: String,
        ciphertext_nonce_b64: String,
        envelopes: Vec<NotebookNoteEnvelopeDto>,
    }

    struct NotebookListResponse [PartialEq, Eq] {
        notes: Vec<NotebookNoteDto>,
        sync_version: i64,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        folders: Vec<NotebookFolderDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        has_more: Option<bool>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        deleted_note_ids: Vec<Uuid>,
    }

    /// Zero-knowledge encrypted personal folder metadata stored per
    /// `(workspace_id, owner_id)`. The server never sees plaintext folder
    /// names or icon colors; `parent_folder_id` allows up to 3 nesting levels.
    struct NotebookFolderDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        owner_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_folder_id: Option<Uuid>,
        #[serde(default)]
        sort_order: i32,
        cipher_alg: String,
        ciphertext_b64: String,
        ciphertext_nonce_b64: String,
        version: i64,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    struct NotebookFoldersListResponse [PartialEq, Eq] {
        folders: Vec<NotebookFolderDto>,
    }

    struct CreateNotebookFolderRequest [PartialEq, Eq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_folder_id: Option<Uuid>,
        #[serde(default)]
        sort_order: i32,
        cipher_alg: String,
        ciphertext_b64: String,
        ciphertext_nonce_b64: String,
    }

    struct UpdateNotebookFolderRequest [PartialEq, Eq] {
        expected_version: i64,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::deserialize_double_option"
        )]
        parent_folder_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sort_order: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ciphertext_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ciphertext_nonce_b64: Option<String>,
    }

    /// Assigns (or clears when `None`) the caller's personal encrypted folder
    /// for a note (supports both personal private and channel-shared notes).
    struct SetNotebookNoteFolderRequest [PartialEq, Eq] {
        #[serde(default)]
        folder_id: Option<Uuid>,
    }

    struct CreateNotebookBlobRequest [PartialEq, Eq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<Uuid>,
        kind: String,
        size_bytes: i64,
        sha256_hex: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<i32>,
        nonce_b64: String,
    }

    struct NotebookBlobDto [PartialEq, Eq] {
        id: Uuid,
        note_id: Uuid,
        workspace_id: Uuid,
        kind: String,
        size_bytes: i64,
        sha256_hex: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        width: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        height: Option<i32>,
        nonce_b64: String,
        upload_url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uploaded_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    }

    /// ID-only encrypted note reference card embedded inside a chat message.
    /// Contains ZERO plaintext title or snippet so channel DB & push alerts
    /// never leak E2EE content.
    struct NotebookCardDto [PartialEq, Eq] {
        note_id: Uuid,
        workspace_id: Uuid,
        scope: String,
        key_epoch: i32,
    }
}

#[derive(Debug, Default, Clone, Deserialize, Serialize)]
pub struct NotebookListQuery {
    #[serde(default)]
    pub since_version: Option<i64>,
    #[serde(default)]
    pub include_trashed: Option<bool>,
    #[serde(default)]
    pub limit: Option<i64>,
}
