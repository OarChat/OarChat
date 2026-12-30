pub const LEGACY_MIGRATION_PREF_KEY: &str = "oarchat.nsh_legacy_drift_migrated_v1";
pub const KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY: &str = "oarchat.cred_keychain_unsynced_v1";

pub mod endpoint_router;
pub mod engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod legacy_migration;
pub mod link_parser;
pub mod notebook_crypto;
pub mod notebook_index;
pub mod notebook_model;
pub mod notify;
pub mod pilot_crypto;
pub mod store;
pub mod traits;

pub use endpoint_router::{EndpointCandidate, EndpointRouter, EndpointRouterConfig};
pub use engine::{AppEngine, EngineSnapshot, SessionPersistenceMode};
pub use link_parser::{ParsedOarChatLink, parse_oarchat_link};
pub use notebook_crypto::{
    BlobCryptoContext, EncryptedBlobPayload, EncryptedFolderMaterials, EncryptedNoteMaterials,
    FolderCryptoContext, KdfParams, NoteCryptoContext, NotebookCryptoError, PassphraseAssessment,
    PassphraseStrength, VaultSecrets, is_valid_x25519_public_key,
};
pub use notebook_index::NotebookSearchIndex;
pub use notebook_model::{
    FolderPlaintextPayload, LiveMarkdownTransform, NOTEBOOK_FOLDER_MAX_DEPTH, NoteBlock,
    NoteImageItem, NotePlaintextPayload, NotebookFolderColor, contains_rich_markdown,
    detect_live_markdown_block_trigger,
};
pub use notify::{
    ChannelNotifyLevel, FocusModeState, NotificationDecision, NotificationPolicy, QuietHours,
    effective_channel_notify_level,
};
pub use pilot_crypto::{PilotDeviceIdentity, PilotE2eeChannel, generate_pilot_master_seed};
pub use traits::{
    CoreError, CoreResult, CredentialStore, HttpRequest, HttpResponse, LocalDraftRecord,
    LocalStore, OutboxEntry, StoredCredentials, TaskExecutor, Transport,
};
