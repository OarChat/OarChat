//! Shared wire DTOs for OarChat V1.0–V1.2 Integrations & Automation:
//! - Minimal 4-template Structured Cards (`kv_summary`, `status_alert`, `kpi_metric`, `action_card`)
//! - Unified Bot REST API (channel-scoped tokens, messages, threads, R2 file upload)
//! - Email-to-Channel (inbound addresses, cleaned email card metadata, direct reply-by-email)
//! - Scheduled Messages & `/remind` recurring schedules (PG16 native)
//! - Custom Slash Commands & one-time `response_url` callbacks

use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const BOT_SCOPE_MESSAGES_WRITE: &str = "messages:write";
pub const BOT_SCOPE_FILES_WRITE: &str = "files:write";
pub const BOT_SCOPE_EPHEMERAL_WRITE: &str = "ephemeral:write";
pub const BOT_SCOPE_CARDS_ACTION: &str = "cards:action";

pub const ALL_BOT_SCOPES: &[&str] = &[
    BOT_SCOPE_MESSAGES_WRITE,
    BOT_SCOPE_FILES_WRITE,
    BOT_SCOPE_EPHEMERAL_WRITE,
    BOT_SCOPE_CARDS_ACTION,
];

pub const CARD_TEMPLATE_KV_SUMMARY: &str = "kv_summary";
pub const CARD_TEMPLATE_STATUS_ALERT: &str = "status_alert";
pub const CARD_TEMPLATE_KPI_METRIC: &str = "kpi_metric";
pub const CARD_TEMPLATE_ACTION_CARD: &str = "action_card";

pub const ALL_CARD_TEMPLATES: &[&str] = &[
    CARD_TEMPLATE_KV_SUMMARY,
    CARD_TEMPLATE_STATUS_ALERT,
    CARD_TEMPLATE_KPI_METRIC,
    CARD_TEMPLATE_ACTION_CARD,
];

pub const SCHEDULE_RECURRENCE_NONE: &str = "none";
pub const SCHEDULE_RECURRENCE_DAILY: &str = "daily";
pub const SCHEDULE_RECURRENCE_WEEKDAYS: &str = "weekdays";
pub const SCHEDULE_RECURRENCE_WEEKLY: &str = "weekly";
pub const SCHEDULE_RECURRENCE_MONTHLY: &str = "monthly";

pub const ALL_SCHEDULE_RECURRENCES: &[&str] = &[
    SCHEDULE_RECURRENCE_NONE,
    SCHEDULE_RECURRENCE_DAILY,
    SCHEDULE_RECURRENCE_WEEKDAYS,
    SCHEDULE_RECURRENCE_WEEKLY,
    SCHEDULE_RECURRENCE_MONTHLY,
];

dto! {
    struct CardFieldDto [PartialEq, Eq] {
        label: String,
        value: String,
    }
    struct CardStatusItemDto [PartialEq, Eq] {
        label: String,
        value: String,
        /// `"green" | "amber" | "red"`
        tone: String,
    }
    struct CardKpiItemDto [PartialEq, Eq] {
        label: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta: Option<String>,
        /// `"positive" | "negative" | "neutral"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        delta_tone: Option<String>,
    }
    struct CardActionButtonDto [PartialEq, Eq] {
        id: String,
        label: String,
        /// `"primary" | "secondary" | "danger"` (at most 1 primary per card)
        #[serde(default = "default_secondary")]
        style: String,
    }
    struct CardResolvedStateDto [PartialEq, Eq] {
        action_id: String,
        action_label: String,
        actor_id: Uuid,
        actor_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status_text: Option<String>,
        resolved_at: DateTime<Utc>,
    }
    struct StructuredCardDto [PartialEq, Eq, Default] {
        /// One of `kv_summary`, `status_alert`, `kpi_metric`, `action_card`.
        template: String,
        /// `"neutral" | "accent" | "success" | "warning" | "danger"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tone: Option<String>,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtitle: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        url: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        fields: Vec<CardFieldDto>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        status_items: Vec<CardStatusItemDto>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        kpis: Vec<CardKpiItemDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        callback_url: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        actions: Vec<CardActionButtonDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved: Option<CardResolvedStateDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        footer: Option<String>,
    }

    // ---- Email-to-Channel ----
    struct EmailMessageMetaDto [PartialEq, Eq] {
        from_email: String,
        #[serde(default)]
        from_name: String,
        to_address: String,
        subject: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        external_message_id: Option<String>,
        #[serde(default)]
        provider: String,
        #[serde(default)]
        stripped_quotes_count: u32,
        #[serde(default)]
        can_reply: bool,
    }
    struct ChannelEmailInboxDto [PartialEq, Eq] {
        channel_id: Uuid,
        enabled: bool,
        address: String,
        allow_outbound_reply: bool,
        #[serde(default)]
        allowed_sender_domains: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_received_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    }
    struct UpdateChannelEmailInboxRequest [Default] {
        #[serde(default)]
        enabled: Option<bool>,
        #[serde(default)]
        allow_outbound_reply: Option<bool>,
        #[serde(default)]
        allowed_sender_domains: Option<Vec<String>>,
    }
    struct SendEmailReplyRequest {
        parent_message_id: Uuid,
        text: String,
    }
    struct SendEmailReplyResponse [PartialEq] {
        ok: bool,
        message: crate::MessageDto,
        recipient_email: String,
        queued_outbox_id: Option<Uuid>,
    }

    // ---- Unified Bot REST API ----
    struct WorkspaceBotDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_emoji: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar_file_id: Option<Uuid>,
        #[serde(default)]
        description: String,
        token_prefix: String,
        #[serde(default)]
        channel_ids: Vec<Uuid>,
        #[serde(default)]
        scopes: Vec<String>,
        enabled: bool,
        #[serde(default)]
        has_signing_secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_used_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    }
    struct CreatedWorkspaceBotDto [PartialEq, Eq] {
        bot: WorkspaceBotDto,
        token: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signing_secret: Option<String>,
    }
    struct CreateWorkspaceBotRequest {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_emoji: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        avatar_file_id: Option<Uuid>,
        #[serde(default)]
        description: String,
        #[serde(default)]
        channel_ids: Vec<Uuid>,
        #[serde(default)]
        scopes: Vec<String>,
    }
    struct UpdateWorkspaceBotRequest [Default] {
        #[serde(default)]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        icon_emoji: Option<String>,
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::deserialize_double_option"
        )]
        avatar_file_id: Option<Option<Uuid>>,
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        channel_ids: Option<Vec<Uuid>>,
        #[serde(default)]
        scopes: Option<Vec<String>>,
        #[serde(default)]
        enabled: Option<bool>,
    }
    struct BotPostMessageRequest [Default] {
        channel_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<Uuid>,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ephemeral_user_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        internal_only: bool,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachment_file_ids: Vec<Uuid>,
    }
    struct BotPatchMessageRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
    }
    struct BotMessageResponse [PartialEq] {
        ok: bool,
        ephemeral: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<crate::MessageDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ephemeral_id: Option<Uuid>,
    }

    // ---- Scheduled Messages & /remind ----
    struct ScheduledMessageDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        channel_id: Uuid,
        #[serde(default)]
        channel_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<Uuid>,
        author_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_ephemeral_user_id: Option<Uuid>,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
        recurrence: String,
        timezone: String,
        next_run_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_run_at: Option<DateTime<Utc>>,
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_error: Option<String>,
        created_at: DateTime<Utc>,
    }
    struct CreateScheduledMessageRequest {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_ephemeral_user_id: Option<Uuid>,
        #[serde(default = "default_recurrence_none")]
        recurrence: String,
        #[serde(default = "default_timezone")]
        timezone: String,
        next_run_at: DateTime<Utc>,
    }
    struct UpdateScheduledMessageRequest [Default] {
        #[serde(default)]
        text: Option<String>,
        #[serde(default)]
        recurrence: Option<String>,
        #[serde(default)]
        timezone: Option<String>,
        #[serde(default)]
        next_run_at: Option<DateTime<Utc>>,
        #[serde(default)]
        status: Option<String>,
    }

    // ---- Custom Slash Commands & Card Actions ----
    struct CustomSlashCommandDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        command: String,
        description: String,
        #[serde(default)]
        usage_hint: String,
        callback_url: String,
        default_ephemeral: bool,
        enabled: bool,
        has_signing_secret: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_latency_ms: Option<i32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_status_code: Option<i32>,
        created_at: DateTime<Utc>,
    }
    struct CreatedCustomSlashCommandDto [PartialEq, Eq] {
        command: CustomSlashCommandDto,
        signing_secret: String,
    }
    struct CreateCustomSlashCommandRequest {
        command: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        usage_hint: String,
        callback_url: String,
        #[serde(default = "default_true")]
        default_ephemeral: bool,
    }
    struct UpdateCustomSlashCommandRequest [Default] {
        #[serde(default)]
        description: Option<String>,
        #[serde(default)]
        usage_hint: Option<String>,
        #[serde(default)]
        callback_url: Option<String>,
        #[serde(default)]
        default_ephemeral: Option<bool>,
        #[serde(default)]
        enabled: Option<bool>,
    }
    struct InvokeSlashCommandRequest {
        command: String,
        #[serde(default)]
        args: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_id: Option<Uuid>,
    }
    struct InvokeSlashCommandResponse [PartialEq] {
        ok: bool,
        ephemeral: bool,
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<crate::MessageDto>,
        #[serde(default)]
        deferred: bool,
    }
    struct SlashResponseCallbackRequest [Default] {
        #[serde(default)]
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card: Option<StructuredCardDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ephemeral: Option<bool>,
    }
    struct CardActionRequest {
        action_id: String,
    }
    struct CardActionResponse [PartialEq] {
        ok: bool,
        message: crate::MessageDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ephemeral_text: Option<String>,
    }
    struct TestWebhookResponse [PartialEq] {
        ok: bool,
        message_id: Uuid,
        seq: i64,
    }
}

fn default_secondary() -> String {
    "secondary".into()
}
fn default_recurrence_none() -> String {
    SCHEDULE_RECURRENCE_NONE.into()
}
fn default_timezone() -> String {
    "Asia/Shanghai".into()
}
fn default_true() -> bool {
    true
}

fn is_safe_local_http_url(u: &str) -> bool {
    let Some(rest) = u.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or(rest);
    if authority.contains('@') {
        return false;
    }
    let check_host = |host: &str| {
        authority == host
            || authority
                .strip_prefix(host)
                .is_some_and(|after| after.starts_with(':'))
    };
    check_host("127.0.0.1") || check_host("localhost")
}

impl StructuredCardDto {
    /// Returns `true` when this card uses interactive buttons or external callback URLs
    /// and therefore requires the `cards:action` Bot scope.
    pub fn requires_cards_action_scope(&self) -> bool {
        self.template.trim() == CARD_TEMPLATE_ACTION_CARD
            || !self.actions.is_empty()
            || self
                .callback_url
                .as_deref()
                .is_some_and(|u| !u.trim().is_empty())
    }

    /// Strict lightweight validation ensuring OarChat stays free of Block Kit bloat
    /// and enforces Quiet Precision v5.0 (at most 2 action buttons, at most 1 primary CTA).
    pub fn validate(&self) -> Result<(), (&'static str, &'static str)> {
        self.validate_with_local_http(false)
    }

    /// Same as `validate`, optionally allowing `http://127.0.0.1` / `http://localhost`
    /// callback URLs strictly in non-deployed local development & test environments.
    pub fn validate_with_local_http(
        &self,
        allow_http_local: bool,
    ) -> Result<(), (&'static str, &'static str)> {
        if !ALL_CARD_TEMPLATES.contains(&self.template.as_str()) {
            return Err((
                "invalid_card_template",
                "卡片模板仅支持 kv_summary / status_alert / kpi_metric / action_card",
            ));
        }
        if self.title.chars().count() > 160 {
            return Err(("invalid_card_title", "卡片标题需在 1–160 个字符之间"));
        }
        let title = self.title.trim();
        if title.is_empty() {
            return Err(("invalid_card_title", "卡片标题需在 1–160 个字符之间"));
        }
        if let Some(ref sub) = self.subtitle
            && sub.chars().count() > 240
        {
            return Err(("invalid_structured_card", "卡片副标题不能超过 240 个字符"));
        }
        if let Some(ref badge) = self.badge
            && badge.chars().count() > 48
        {
            return Err(("invalid_structured_card", "卡片徽章文案不能超过 48 个字符"));
        }
        if let Some(ref footer) = self.footer
            && footer.chars().count() > 240
        {
            return Err(("invalid_structured_card", "卡片页脚文案不能超过 240 个字符"));
        }
        if let Some(ref tone) = self.tone
            && !matches!(
                tone.as_str(),
                "neutral" | "accent" | "success" | "warning" | "danger"
            )
        {
            return Err((
                "invalid_card_tone",
                "卡片语义色仅支持 neutral / accent / success / warning / danger",
            ));
        }
        if self.fields.len() > 12 {
            return Err(("card_fields_limit", "键值摘要字段最多 12 项"));
        }
        for f in &self.fields {
            if f.label.chars().count() > 80 || f.value.chars().count() > 240 {
                return Err((
                    "invalid_structured_card",
                    "键值字段标签需 <= 80 字符、值需 <= 240 字符",
                ));
            }
        }
        if self.status_items.len() > 8 {
            return Err(("card_status_limit", "状态灯列表最多 8 项"));
        }
        for s in &self.status_items {
            if s.label.chars().count() > 80 || s.value.chars().count() > 240 {
                return Err((
                    "invalid_structured_card",
                    "状态项标签需 <= 80 字符、值需 <= 240 字符",
                ));
            }
            if !matches!(s.tone.as_str(), "green" | "amber" | "red") {
                return Err((
                    "invalid_card_status_tone",
                    "状态灯颜色仅支持 green / amber / red",
                ));
            }
        }
        if self.kpis.len() > 4 {
            return Err(("card_kpi_limit", "KPI 数字卡片最多展示 4 项指标"));
        }
        for k in &self.kpis {
            if k.label.chars().count() > 80 || k.value.chars().count() > 240 {
                return Err((
                    "invalid_structured_card",
                    "KPI 标签需 <= 80 字符、数值需 <= 240 字符",
                ));
            }
            if let Some(ref delta) = k.delta
                && delta.chars().count() > 48
            {
                return Err(("invalid_structured_card", "KPI 变化值不能超过 48 个字符"));
            }
            if let Some(ref dt) = k.delta_tone
                && !matches!(dt.as_str(), "positive" | "negative" | "neutral")
            {
                return Err((
                    "invalid_structured_card",
                    "KPI 趋势色仅支持 positive / negative / neutral",
                ));
            }
        }
        if self.actions.len() > 2 {
            return Err(("card_actions_limit", "动作卡片最多支持 2 个按钮"));
        }
        let primary_cnt = self.actions.iter().filter(|a| a.style == "primary").count();
        if primary_cnt > 1 {
            return Err((
                "card_primary_action_limit",
                "每张动作卡片至多允许 1 个主按钮",
            ));
        }
        for a in &self.actions {
            if a.id.trim().is_empty()
                || a.id.len() > 64
                || a.label.trim().is_empty()
                || a.label.chars().count() > 32
            {
                return Err(("invalid_card_action", "卡片按钮 ID 或文案格式不合法"));
            }
            if !matches!(a.style.as_str(), "primary" | "secondary" | "danger") {
                return Err((
                    "invalid_card_action_style",
                    "按钮样式仅支持 primary / secondary / danger",
                ));
            }
        }
        if self.template == CARD_TEMPLATE_ACTION_CARD
            && self.actions.is_empty()
            && self.resolved.is_none()
        {
            return Err(("card_actions_required", "动作卡片需至少包含 1 个按钮"));
        }
        if let Some(ref r) = self.resolved
            && (r.action_id.len() > 64
                || r.action_label.chars().count() > 64
                || r.actor_name.chars().count() > 120
                || r.status_text
                    .as_deref()
                    .is_some_and(|s| s.chars().count() > 240))
        {
            return Err((
                "invalid_structured_card",
                "动作卡片已完成状态字段超出长度限制",
            ));
        }
        if let Some(ref url) = self.url {
            if url.len() > 1024 {
                return Err((
                    "invalid_card_url",
                    "卡片跳转链接必须使用合法的 HTTP/HTTPS 协议且不超过 1024 字节",
                ));
            }
            let u = url.trim();
            if !u.is_empty()
                && (u.chars().any(|c| c.is_whitespace() || c.is_control())
                    || !(u.starts_with("https://") || u.starts_with("http://")))
            {
                return Err((
                    "invalid_card_url",
                    "卡片跳转链接必须使用合法的 HTTP/HTTPS 协议且不超过 1024 字节",
                ));
            }
        }
        if let Some(ref cb) = self.callback_url {
            if cb.len() > 1024 {
                return Err((
                    "invalid_callback_url",
                    "回调 URL 必须使用安全的 https:// 协议且不超过 1024 字节",
                ));
            }
            let u = cb.trim();
            if !u.is_empty() {
                let local_http_ok = allow_http_local && is_safe_local_http_url(u);
                if u.chars().any(|c| c.is_whitespace() || c.is_control())
                    || (!u.starts_with("https://") && !local_http_ok)
                {
                    return Err((
                        "invalid_callback_url",
                        "回调 URL 必须使用安全的 https:// 协议且不超过 1024 字节",
                    ));
                }
            }
        }
        Ok(())
    }

    /// Plain-text projection for full-text search indexing & push notifications.
    pub fn search_summary(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if !self.title.trim().is_empty() {
            parts.push(self.title.trim());
        }
        if let Some(ref sub) = self.subtitle
            && !sub.trim().is_empty()
        {
            parts.push(sub.trim());
        }
        for f in &self.fields {
            if !f.label.trim().is_empty() {
                parts.push(f.label.trim());
            }
            if !f.value.trim().is_empty() {
                parts.push(f.value.trim());
            }
        }
        for s in &self.status_items {
            if !s.label.trim().is_empty() {
                parts.push(s.label.trim());
            }
            if !s.value.trim().is_empty() {
                parts.push(s.value.trim());
            }
        }
        for k in &self.kpis {
            if !k.label.trim().is_empty() {
                parts.push(k.label.trim());
            }
            if !k.value.trim().is_empty() {
                parts.push(k.value.trim());
            }
        }
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structured_card_enforces_quiet_precision_limits() {
        let ok_card = StructuredCardDto {
            template: CARD_TEMPLATE_ACTION_CARD.into(),
            tone: Some("accent".into()),
            title: "Release v1.0.10".into(),
            actions: vec![
                CardActionButtonDto {
                    id: "approve".into(),
                    label: "Approve".into(),
                    style: "primary".into(),
                },
                CardActionButtonDto {
                    id: "reject".into(),
                    label: "Reject".into(),
                    style: "secondary".into(),
                },
            ],
            callback_url: Some("https://ci.example.com/hook".into()),
            ..Default::default()
        };
        assert!(ok_card.validate().is_ok());

        let two_primaries = StructuredCardDto {
            actions: vec![
                CardActionButtonDto {
                    id: "a".into(),
                    label: "A".into(),
                    style: "primary".into(),
                },
                CardActionButtonDto {
                    id: "b".into(),
                    label: "B".into(),
                    style: "primary".into(),
                },
            ],
            ..ok_card.clone()
        };
        assert_eq!(
            two_primaries.validate().unwrap_err().0,
            "card_primary_action_limit"
        );

        let three_actions = StructuredCardDto {
            actions: vec![
                CardActionButtonDto {
                    id: "a".into(),
                    label: "A".into(),
                    style: "primary".into(),
                },
                CardActionButtonDto {
                    id: "b".into(),
                    label: "B".into(),
                    style: "secondary".into(),
                },
                CardActionButtonDto {
                    id: "c".into(),
                    label: "C".into(),
                    style: "danger".into(),
                },
            ],
            ..ok_card
        };
        assert_eq!(
            three_actions.validate().unwrap_err().0,
            "card_actions_limit"
        );
    }

    #[test]
    fn structured_card_enforces_raw_untrimmed_lengths_and_resolved_bounds() {
        let base = StructuredCardDto {
            template: CARD_TEMPLATE_KV_SUMMARY.into(),
            title: "OK".into(),
            ..Default::default()
        };
        let padded_title = StructuredCardDto {
            title: format!("{}OK", " ".repeat(200)),
            ..base.clone()
        };
        assert_eq!(padded_title.validate().unwrap_err().0, "invalid_card_title");

        let padded_url = StructuredCardDto {
            url: Some(" ".repeat(2048)),
            ..base.clone()
        };
        assert_eq!(padded_url.validate().unwrap_err().0, "invalid_card_url");

        let padded_cb = StructuredCardDto {
            callback_url: Some(" ".repeat(2048)),
            ..base.clone()
        };
        assert_eq!(padded_cb.validate().unwrap_err().0, "invalid_callback_url");

        let oversized_resolved = StructuredCardDto {
            resolved: Some(CardResolvedStateDto {
                action_id: "approve".into(),
                action_label: "Approve".into(),
                actor_id: Uuid::new_v4(),
                actor_name: "A".repeat(121),
                resolved_at: Utc::now(),
                status_text: None,
            }),
            ..base
        };
        assert_eq!(
            oversized_resolved.validate().unwrap_err().0,
            "invalid_structured_card"
        );
    }
}
