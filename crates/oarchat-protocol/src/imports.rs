use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportJobDto {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub requested_by: Uuid,
    pub requester_name: String,
    /// `slack` | `mattermost` | `zulip` | `rocketchat` | `discord` | `oarchat`
    pub source: String,
    pub file_name: String,
    pub file_size_bytes: i64,
    /// `previewed` | `queued` | `running` | `completed` | `failed` | `canceled` | `rolled_back`
    pub status: String,
    pub progress_pct: i32,
    /// `parsing` | `mapping_users` | `creating_channels` | `writing_messages` | `syncing_files` | `completed` | `rolled_back` | `failed`
    pub stage: String,
    #[serde(default)]
    pub progress_detail: Option<String>,
    #[serde(default)]
    pub total_channels: i64,
    #[serde(default)]
    pub imported_channels: i64,
    #[serde(default)]
    pub merged_channels: i64,
    #[serde(default)]
    pub total_users: i64,
    #[serde(default)]
    pub matched_users: i64,
    #[serde(default)]
    pub placeholder_users: i64,
    #[serde(default)]
    pub total_messages: i64,
    #[serde(default)]
    pub imported_messages: i64,
    #[serde(default)]
    pub imported_threads: i64,
    #[serde(default)]
    pub total_files: i64,
    #[serde(default)]
    pub imported_files: i64,
    #[serde(default)]
    pub skipped_files: i64,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub can_rollback: bool,
    #[serde(default)]
    pub rollback_expires_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    #[serde(default)]
    pub completed_at: Option<DateTime<Utc>>,
    #[serde(default)]
    pub rolled_back_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportTeamPreviewDto {
    pub name: String,
    pub display_name: String,
    pub channel_count: i64,
    pub message_count: i64,
    pub file_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportChannelPreviewDto {
    pub source_id: String,
    pub name: String,
    /// `public` | `private` | `direct`
    pub kind: String,
    #[serde(default)]
    pub category: Option<String>,
    pub message_count: i64,
    pub file_count: i64,
    #[serde(default)]
    pub archived: bool,
    #[serde(default)]
    pub conflict_channel_id: Option<Uuid>,
    #[serde(default)]
    pub conflict_channel_name: Option<String>,
    pub default_selected: bool,
    /// `create` | `merge` | `prefix` | `skip`
    pub default_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportMemberPreviewDto {
    pub source_id: String,
    pub username: String,
    pub display_name: String,
    #[serde(default)]
    pub email: Option<String>,
    #[serde(default)]
    pub deactivated: bool,
    #[serde(default)]
    pub matched_user_id: Option<Uuid>,
    #[serde(default)]
    pub matched_display_name: Option<String>,
    /// `match` | `placeholder` | `departed`
    pub default_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportPreviewResponse {
    pub job: ImportJobDto,
    #[serde(default)]
    pub teams: Vec<ImportTeamPreviewDto>,
    #[serde(default)]
    pub channels: Vec<ImportChannelPreviewDto>,
    #[serde(default)]
    pub members: Vec<ImportMemberPreviewDto>,
    pub total_messages: i64,
    pub total_threads: i64,
    pub total_files: i64,
    pub estimated_attachment_bytes: i64,
    #[serde(default)]
    pub has_direct_messages: bool,
    #[serde(default)]
    pub encrypted: bool,
    #[serde(default)]
    pub team_filter: Option<String>,
    #[serde(default)]
    pub zulip_topic_mode: Option<String>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceImportsResponse {
    pub jobs: Vec<ImportJobDto>,
    pub can_import_external: bool,
    pub can_import_oarchat: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreviewImportRequest {
    #[serde(default)]
    pub team_filter: Option<String>,
    /// `thread` | `flat`
    #[serde(default)]
    pub zulip_topic_mode: Option<String>,
    #[serde(default)]
    pub passphrase: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportChannelOverride {
    pub source_id: String,
    pub selected: bool,
    /// `create` | `merge` | `prefix` | `skip`
    pub action: String,
    #[serde(default)]
    pub prefix: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportMemberOverride {
    pub source_id: String,
    /// `match` | `placeholder` | `departed`
    pub action: String,
    #[serde(default)]
    pub target_user_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartImportRequest {
    #[serde(default)]
    pub team_filter: Option<String>,
    /// `thread` | `flat`
    #[serde(default)]
    pub zulip_topic_mode: Option<String>,
    /// Optional transient Slack Bot Token (`xoxb-...`) for `url_private_download` — never persisted.
    #[serde(default)]
    pub slack_token: Option<String>,
    /// Optional transient AES-256-GCM passphrase for `.oar.tar.gz.enc` — never persisted.
    #[serde(default)]
    pub passphrase: Option<String>,
    /// Zero-Peek default: FALSE (DMs/private chats skipped unless Workspace Owner explicitly opts in).
    #[serde(default)]
    pub include_direct_messages: bool,
    #[serde(default = "default_true")]
    pub preserve_threads_reactions_pins: bool,
    #[serde(default = "default_true")]
    pub silent_import: bool,
    #[serde(default)]
    pub channel_overrides: Vec<ImportChannelOverride>,
    #[serde(default)]
    pub member_overrides: Vec<ImportMemberOverride>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSkippedItemDto {
    pub kind: String,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportReportResponse {
    pub job: ImportJobDto,
    pub batch_id: Uuid,
    #[serde(default)]
    pub created_channel_ids: Vec<Uuid>,
    #[serde(default)]
    pub merged_channel_ids: Vec<Uuid>,
    #[serde(default)]
    pub warnings: Vec<String>,
    #[serde(default)]
    pub skipped_items: Vec<ImportSkippedItemDto>,
}
