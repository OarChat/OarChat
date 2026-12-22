pub const LEGACY_MIGRATION_PREF_KEY: &str = "oarchat.nsh_legacy_drift_migrated_v1";

pub mod endpoint_router;
pub mod engine;
#[cfg(not(target_arch = "wasm32"))]
pub mod legacy_migration;
pub mod link_parser;
pub mod notify;
pub mod store;
pub mod traits;

pub use endpoint_router::{EndpointCandidate, EndpointRouter, EndpointRouterConfig};
pub use engine::{AppEngine, EngineSnapshot, SessionPersistenceMode};
pub use link_parser::{ParsedOarChatLink, parse_oarchat_link};
pub use notify::{
    ChannelNotifyLevel, FocusModeState, NotificationDecision, NotificationPolicy, QuietHours,
    effective_channel_notify_level,
};
pub use traits::{
    CoreError, CoreResult, CredentialStore, HttpRequest, HttpResponse, LocalDraftRecord,
    LocalStore, OutboxEntry, StoredCredentials, TaskExecutor, Transport,
};
