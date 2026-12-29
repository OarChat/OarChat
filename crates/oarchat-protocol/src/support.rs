use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportRoutingMode {
    RoundRobin,
    Pool,
    #[default]
    #[serde(other)]
    Single,
}

impl SupportRoutingMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::RoundRobin => "round_robin",
            Self::Pool => "pool",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.trim() {
            "round_robin" => Self::RoundRobin,
            "pool" => Self::Pool,
            _ => Self::Single,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportWidgetPosition {
    Left,
    #[default]
    #[serde(other)]
    Right,
}

impl SupportWidgetPosition {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Right => "right",
            Self::Left => "left",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("left") {
            Self::Left
        } else {
            Self::Right
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportSessionStatus {
    Resolved,
    #[default]
    #[serde(other)]
    Open,
}

impl SupportSessionStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Resolved => "resolved",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        if raw.trim().eq_ignore_ascii_case("resolved") {
            Self::Resolved
        } else {
            Self::Open
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportSenderKind {
    Agent,
    Internal,
    #[default]
    #[serde(other)]
    Visitor,
}

impl SupportSenderKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Visitor => "visitor",
            Self::Agent => "agent",
            Self::Internal => "internal",
        }
    }

    pub fn from_db(raw: &str) -> Self {
        match raw.trim() {
            "agent" => Self::Agent,
            "internal" => Self::Internal,
            _ => Self::Visitor,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportAgentDto {
    pub user_id: Uuid,
    pub display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar_file_id: Option<Uuid>,
    #[serde(default)]
    pub role: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub duty_online: bool,
    pub is_primary: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportConfigDto {
    pub workspace_id: Uuid,
    pub enabled: bool,
    pub can_manage: bool,
    #[serde(default)]
    pub is_agent: bool,
    /// True when a non-agent workspace member has been `@mentioned` in an internal note
    /// of one or more support sessions so they can collaborate on those sessions.
    #[serde(default)]
    pub has_mentioned_sessions: bool,
    pub my_duty_online: bool,
    #[serde(default)]
    pub open_unread_count: i64,
    #[serde(default)]
    pub unassigned_count: i64,
    #[serde(default)]
    pub site_key: String,
    #[serde(default)]
    pub brand_name: String,
    #[serde(default)]
    pub greeting: String,
    #[serde(default)]
    pub response_hint: String,
    #[serde(default)]
    pub position: SupportWidgetPosition,
    #[serde(default = "default_true")]
    pub require_prechat: bool,
    #[serde(default)]
    pub custom_launcher: bool,
    #[serde(default = "default_style_preset")]
    pub style_preset: String,
    #[serde(default)]
    pub custom_css: String,
    #[serde(default)]
    pub allowed_domains: Vec<String>,
    #[serde(default)]
    pub routing_mode: SupportRoutingMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_agent_id: Option<Uuid>,
    #[serde(default)]
    pub agents: Vec<SupportAgentDto>,
    #[serde(default)]
    pub has_hmac_secret: bool,
    /// Workspace HMAC-SHA256 secret for `OarChatSupport.identify(...)`.
    /// Returned exclusively to workspace Owners/Admins (`can_manage == true`);
    /// always omitted for non-admin agents and public endpoints.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hmac_secret: Option<String>,
}

impl std::fmt::Debug for SupportConfigDto {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupportConfigDto")
            .field("workspace_id", &self.workspace_id)
            .field("enabled", &self.enabled)
            .field("can_manage", &self.can_manage)
            .field("is_agent", &self.is_agent)
            .field("has_mentioned_sessions", &self.has_mentioned_sessions)
            .field("my_duty_online", &self.my_duty_online)
            .field("open_unread_count", &self.open_unread_count)
            .field("unassigned_count", &self.unassigned_count)
            .field("site_key", &self.site_key)
            .field("brand_name", &self.brand_name)
            .field("greeting", &self.greeting)
            .field("response_hint", &self.response_hint)
            .field("position", &self.position)
            .field("require_prechat", &self.require_prechat)
            .field("custom_launcher", &self.custom_launcher)
            .field("style_preset", &self.style_preset)
            .field("custom_css", &self.custom_css)
            .field("allowed_domains", &self.allowed_domains)
            .field("routing_mode", &self.routing_mode)
            .field("primary_agent_id", &self.primary_agent_id)
            .field("agents", &self.agents)
            .field("has_hmac_secret", &self.has_hmac_secret)
            .field(
                "hmac_secret",
                &self.hmac_secret.as_ref().map(|_| "[REDACTED]"),
            )
            .finish()
    }
}

fn default_true() -> bool {
    true
}

fn default_style_preset() -> String {
    "oarchat".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateSupportConfigRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub enabled: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub brand_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub greeting: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response_hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<SupportWidgetPosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_prechat: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_launcher: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style_preset: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub custom_css: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allowed_domains: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing_mode: Option<SupportRoutingMode>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::deserialize_double_option"
    )]
    pub primary_agent_id: Option<Option<Uuid>>,
    #[serde(default)]
    pub rotate_hmac_secret: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSupportAgentRequest {
    pub is_agent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duty_online: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateSupportDutyRequest {
    pub duty_online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportPageTrailItem {
    pub path: String,
    pub time: String,
    #[serde(default)]
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportSessionDto {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub visitor_name: String,
    #[serde(default)]
    pub visitor_email: String,
    pub verified: bool,
    pub status: SupportSessionStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assignee_id: Option<Uuid>,
    #[serde(default)]
    pub unread_count: i32,
    #[serde(default)]
    pub visitor_online: bool,
    #[serde(default)]
    pub current_page: String,
    #[serde(default)]
    pub page_full: String,
    #[serde(default)]
    pub referrer: String,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub location: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub page_trail: Vec<SupportPageTrailItem>,
    #[serde(default)]
    pub last_message_preview: String,
    pub last_message_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportAttachmentDto {
    pub id: Uuid,
    pub file_name: String,
    pub content_type: String,
    pub size_bytes: i64,
    pub url: String,
    #[serde(default)]
    pub is_image: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportMessageDto {
    pub id: Uuid,
    pub session_id: Uuid,
    pub workspace_id: Uuid,
    pub sender_kind: SupportSenderKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_user_id: Option<Uuid>,
    pub author_name: String,
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<SupportAttachmentDto>,
    #[serde(default)]
    pub mentioned_user_ids: Vec<Uuid>,
    #[serde(default)]
    pub is_internal: bool,
    pub created_at: DateTime<Utc>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportSessionsResponse {
    pub sessions: Vec<SupportSessionDto>,
    pub open_unread_count: i64,
    pub unassigned_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SupportMessagesResponse {
    pub session: SupportSessionDto,
    pub messages: Vec<SupportMessageDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SendSupportMessageRequest {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub is_internal: bool,
    #[serde(default)]
    pub attachments: Vec<SupportAttachmentDto>,
    #[serde(default)]
    pub mentioned_user_ids: Vec<Uuid>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct UpdateSupportSessionRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<SupportSessionStatus>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::deserialize_double_option"
    )]
    pub assignee_id: Option<Option<Uuid>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSupportAgentSummaryDto {
    pub display_name: String,
    pub online: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSupportWidgetConfigDto {
    pub enabled: bool,
    #[serde(default)]
    pub brand_name: String,
    #[serde(default)]
    pub greeting: String,
    #[serde(default)]
    pub response_hint: String,
    #[serde(default)]
    pub position: SupportWidgetPosition,
    #[serde(default = "default_true")]
    pub require_prechat: bool,
    #[serde(default)]
    pub custom_launcher: bool,
    #[serde(default = "default_style_preset")]
    pub style_preset: String,
    #[serde(default)]
    pub custom_css: String,
    #[serde(default)]
    pub any_agent_online: bool,
    #[serde(default)]
    pub agents: Vec<PublicSupportAgentSummaryDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSupportSessionRequest {
    pub site_key: String,
    #[serde(default)]
    pub visitor_name: String,
    #[serde(default)]
    pub visitor_email: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity_hash: Option<String>,
    /// Optional prior session credentials from the same browser so visitors editing
    /// pre-chat info or reopening a resolved conversation resume their existing thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_session_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_visitor_token: Option<String>,
    #[serde(default)]
    pub initial_message: String,
    #[serde(default)]
    pub current_page: String,
    #[serde(default)]
    pub page_full: String,
    #[serde(default)]
    pub referrer: String,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub location: String,
}

/// Stripped public visitor message DTO — omits workspace IDs, internal agent user IDs,
/// `@mention` recipient lists, and internal-note flags.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSupportMessageDto {
    pub id: Uuid,
    pub session_id: Uuid,
    pub sender_kind: SupportSenderKind,
    pub author_name: String,
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<SupportAttachmentDto>,
    pub created_at: DateTime<Utc>,
}

impl From<&SupportMessageDto> for PublicSupportMessageDto {
    fn from(m: &SupportMessageDto) -> Self {
        Self {
            id: m.id,
            session_id: m.session_id,
            sender_kind: m.sender_kind,
            author_name: m.author_name.clone(),
            body: m.body.clone(),
            attachments: m.attachments.clone(),
            created_at: m.created_at,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CreateSupportSessionResponse {
    pub session_id: Uuid,
    pub visitor_token: String,
    pub visitor_name: String,
    pub visitor_email: String,
    pub verified: bool,
    pub messages: Vec<PublicSupportMessageDto>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PublicSupportMessageRequest {
    #[serde(default)]
    pub body: String,
    #[serde(default)]
    pub attachments: Vec<SupportAttachmentDto>,
    #[serde(default)]
    pub current_page: String,
    #[serde(default)]
    pub page_full: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PublicSupportPageUpdateRequest {
    #[serde(default)]
    pub current_page: String,
    #[serde(default)]
    pub page_full: String,
    #[serde(default)]
    pub referrer: String,
}

pub fn support_widget_preset_css(preset: &str) -> &'static str {
    match preset {
        "minimal-dark" => concat!(
            ":root {\n",
            "  --oarchat-primary: #141413;\n",
            "  --oarchat-primary-hover: #2C2C2A;\n",
            "  --oarchat-on-primary: #FFFFFF;\n",
            "  --oarchat-bg: #FFFFFF;\n",
            "  --oarchat-stream-bg: #FAFAFA;\n",
            "  --oarchat-header-bg: #FFFFFF;\n",
            "  --oarchat-header-text: #09090B;\n",
            "  --oarchat-header-muted: #71717A;\n",
            "  --oarchat-header-border: rgba(9, 9, 11, 0.08);\n",
            "  --oarchat-close-bg: transparent;\n",
            "  --oarchat-close-hover: rgba(9, 9, 11, 0.06);\n",
            "  --oarchat-close-color: #52525B;\n",
            "  --oarchat-launcher-bg: #141413;\n",
            "  --oarchat-launcher-text: #FFFFFF;\n",
            "  --oarchat-launcher-border: #141413;\n",
            "  --oarchat-launcher-icon-bg: rgba(255, 255, 255, 0.16);\n",
            "  --oarchat-launcher-icon-fg: #FFFFFF;\n",
            "  --oarchat-text: #09090B;\n",
            "  --oarchat-muted: #71717A;\n",
            "  --oarchat-border: rgba(9, 9, 11, 0.14);\n",
            "  --oarchat-radius: 8px;\n",
            "  --oarchat-bubble-radius: 6px;\n",
            "  --oarchat-launcher-radius: 8px;\n",
            "  --oarchat-font: \"Inter\", -apple-system, BlinkMacSystemFont, sans-serif;\n",
            "}"
        ),
        "warm-editorial" => concat!(
            ":root {\n",
            "  --oarchat-primary: #A44A2A;\n",
            "  --oarchat-primary-hover: #8B3D22;\n",
            "  --oarchat-on-primary: #FFFDF9;\n",
            "  --oarchat-bg: #FFFDF9;\n",
            "  --oarchat-stream-bg: #F6EFE6;\n",
            "  --oarchat-header-bg: #FFFDF9;\n",
            "  --oarchat-header-text: #2B231D;\n",
            "  --oarchat-header-muted: #7A6B5E;\n",
            "  --oarchat-header-border: rgba(43, 35, 29, 0.09);\n",
            "  --oarchat-close-bg: transparent;\n",
            "  --oarchat-close-hover: rgba(164, 74, 42, 0.08);\n",
            "  --oarchat-close-color: #6B5C50;\n",
            "  --oarchat-launcher-bg: #FFFDF9;\n",
            "  --oarchat-launcher-text: #2B231D;\n",
            "  --oarchat-launcher-border: rgba(43, 35, 29, 0.16);\n",
            "  --oarchat-launcher-icon-bg: rgba(164, 74, 42, 0.12);\n",
            "  --oarchat-launcher-icon-fg: #A44A2A;\n",
            "  --oarchat-text: #2B231D;\n",
            "  --oarchat-muted: #7A6B5E;\n",
            "  --oarchat-border: rgba(43, 35, 29, 0.14);\n",
            "  --oarchat-radius: 18px;\n",
            "  --oarchat-bubble-radius: 14px;\n",
            "  --oarchat-launcher-radius: 16px;\n",
            "  --oarchat-font: \"Inter\", Georgia, \"PingFang SC\", serif;\n",
            "}"
        ),
        "brand-emerald" => concat!(
            ":root {\n",
            "  --oarchat-primary: #0F766E;\n",
            "  --oarchat-primary-hover: #0D5F59;\n",
            "  --oarchat-on-primary: #FFFFFF;\n",
            "  --oarchat-bg: #FFFFFF;\n",
            "  --oarchat-stream-bg: #F5FAF9;\n",
            "  --oarchat-header-bg: linear-gradient(135deg, #0F766E 0%, #059669 100%);\n",
            "  --oarchat-header-text: #FFFFFF;\n",
            "  --oarchat-header-muted: rgba(255, 255, 255, 0.84);\n",
            "  --oarchat-header-border: transparent;\n",
            "  --oarchat-close-bg: rgba(255, 255, 255, 0.14);\n",
            "  --oarchat-close-hover: rgba(255, 255, 255, 0.24);\n",
            "  --oarchat-close-color: #FFFFFF;\n",
            "  --oarchat-launcher-bg: linear-gradient(135deg, #0F766E 0%, #059669 100%);\n",
            "  --oarchat-launcher-text: #FFFFFF;\n",
            "  --oarchat-launcher-border: rgba(15, 118, 110, 0.35);\n",
            "  --oarchat-launcher-icon-bg: rgba(255, 255, 255, 0.20);\n",
            "  --oarchat-launcher-icon-fg: #FFFFFF;\n",
            "  --oarchat-text: #141413;\n",
            "  --oarchat-muted: #5F6B68;\n",
            "  --oarchat-border: rgba(15, 118, 110, 0.18);\n",
            "  --oarchat-radius: 18px;\n",
            "  --oarchat-bubble-radius: 14px;\n",
            "  --oarchat-launcher-radius: 999px;\n",
            "  --oarchat-font: \"Inter\", -apple-system, BlinkMacSystemFont, sans-serif;\n",
            "}"
        ),
        _ => concat!(
            ":root {\n",
            "  --oarchat-primary: #2B5B84;\n",
            "  --oarchat-primary-hover: #214869;\n",
            "  --oarchat-on-primary: #FFFFFF;\n",
            "  --oarchat-bg: #FFFFFF;\n",
            "  --oarchat-stream-bg: #FAF9F6;\n",
            "  --oarchat-header-bg: #FFFFFF;\n",
            "  --oarchat-header-text: #141413;\n",
            "  --oarchat-header-muted: #8A8883;\n",
            "  --oarchat-header-border: rgba(20, 20, 19, 0.085);\n",
            "  --oarchat-close-bg: transparent;\n",
            "  --oarchat-close-hover: rgba(20, 20, 19, 0.05);\n",
            "  --oarchat-close-color: #555450;\n",
            "  --oarchat-launcher-bg: linear-gradient(180deg, #FFFFFF 0%, #FDFCFA 100%);\n",
            "  --oarchat-launcher-text: #141413;\n",
            "  --oarchat-launcher-border: rgba(20, 20, 19, 0.14);\n",
            "  --oarchat-launcher-icon-bg: rgba(43, 91, 132, 0.10);\n",
            "  --oarchat-launcher-icon-fg: #2B5B84;\n",
            "  --oarchat-text: #141413;\n",
            "  --oarchat-muted: #8A8883;\n",
            "  --oarchat-border: rgba(20, 20, 19, 0.14);\n",
            "  --oarchat-radius: 14px;\n",
            "  --oarchat-bubble-radius: 12px;\n",
            "  --oarchat-launcher-radius: 999px;\n",
            "  --oarchat-font: \"Inter\", -apple-system, BlinkMacSystemFont, \"PingFang SC\", sans-serif;\n",
            "}"
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublicSupportMessagesResponse {
    pub session_id: Uuid,
    pub visitor_name: String,
    pub visitor_email: String,
    pub status: SupportSessionStatus,
    pub messages: Vec<PublicSupportMessageDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_session_request_tristate_assignee_preserves_none_vs_null() {
        let keep = UpdateSupportSessionRequest {
            status: Some(SupportSessionStatus::Resolved),
            assignee_id: None,
            tags: None,
        };
        let keep_json = serde_json::to_string(&keep).unwrap();
        assert!(
            !keep_json.contains("assignee_id"),
            "None assignee_id must be omitted so resolve does not unassign"
        );
        let keep_back: UpdateSupportSessionRequest = serde_json::from_str(&keep_json).unwrap();
        assert_eq!(keep_back.assignee_id, None);

        let unassign = UpdateSupportSessionRequest {
            status: None,
            assignee_id: Some(None),
            tags: None,
        };
        let unassign_json = serde_json::to_string(&unassign).unwrap();
        assert!(unassign_json.contains(r#""assignee_id":null"#));
        let unassign_back: UpdateSupportSessionRequest =
            serde_json::from_str(&unassign_json).unwrap();
        assert_eq!(unassign_back.assignee_id, Some(None));

        let uid = Uuid::new_v4();
        let assign = UpdateSupportSessionRequest {
            status: None,
            assignee_id: Some(Some(uid)),
            tags: None,
        };
        let assign_back: UpdateSupportSessionRequest =
            serde_json::from_str(&serde_json::to_string(&assign).unwrap()).unwrap();
        assert_eq!(assign_back.assignee_id, Some(Some(uid)));
    }

    #[test]
    fn support_widget_presets_include_launcher_close_and_surface_tokens() {
        for preset in ["oarchat", "minimal-dark", "warm-editorial", "brand-emerald"] {
            let css = support_widget_preset_css(preset);
            for var in [
                "--oarchat-primary",
                "--oarchat-close-color",
                "--oarchat-launcher-bg",
                "--oarchat-launcher-text",
                "--oarchat-text",
                "--oarchat-muted",
                "--oarchat-border",
                "--oarchat-font",
            ] {
                assert!(css.contains(var), "preset {preset} missing {var}");
            }
        }
    }

    #[test]
    fn support_enums_fallback_forward_compatibly_on_unknown_variants() {
        assert_eq!(
            serde_json::from_str::<SupportRoutingMode>("\"weighted_future\"").unwrap(),
            SupportRoutingMode::Single
        );
        assert_eq!(
            serde_json::to_string(&SupportRoutingMode::Single).unwrap(),
            "\"single\""
        );
        assert_eq!(
            serde_json::from_str::<SupportWidgetPosition>("\"center_future\"").unwrap(),
            SupportWidgetPosition::Right
        );
        assert_eq!(
            serde_json::to_string(&SupportWidgetPosition::Right).unwrap(),
            "\"right\""
        );
        assert_eq!(
            serde_json::from_str::<SupportSessionStatus>("\"snoozed_future\"").unwrap(),
            SupportSessionStatus::Open
        );
        assert_eq!(
            serde_json::to_string(&SupportSessionStatus::Open).unwrap(),
            "\"open\""
        );
        assert_eq!(
            serde_json::from_str::<SupportSenderKind>("\"bot_future\"").unwrap(),
            SupportSenderKind::Visitor
        );
        assert_eq!(
            serde_json::to_string(&SupportSenderKind::Visitor).unwrap(),
            "\"visitor\""
        );
    }
}
