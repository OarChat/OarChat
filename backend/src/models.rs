use crate::error::{ApiError, ApiResult};
pub use oarchat_protocol::Utf16Offset;
pub use oarchat_protocol::models::*;
use serde_json::{Map, Value, json};
use uuid::Uuid;

macro_rules! req {
    ($ok:expr, $c:expr, $m:expr) => {
        if !($ok) {
            return Err(ApiError::bad_request($c, $m));
        }
    };
}
macro_rules! fwd {
    ($($(#[$m:meta])* $v:vis fn $n:ident($($p:ident : $t:ty),*) $(-> $r:ty)? => $b:expr;)+) => {
        $($(#[$m])* $v fn $n($($p: $t),*) $(-> $r)? { $b })+
    };
}

pub const DEFAULT_MAX_MESSAGE_CHARS: usize = 40_000;
/// Cap `messages.body["search_text"]` indexed by PostgreSQL `gin_trgm_ops` so
/// 40,000-char messages or pasted logs never bloat trigram inverted lists while
/// preserving full lossless text in `body["text"]`.
pub const MAX_SEARCH_TEXT_INDEX_CHARS: usize = 16_000;

fwd! {
    pub fn normalize_body(text: &str) -> ApiResult<Value> => normalize_body_with_attachments(text, &[]);
    pub fn normalize_body_with_attachments(text: &str, att: &[AttachmentRequest]) -> ApiResult<Value> => normalize_body_full(text, att, None);
    pub fn normalize_body_full(t: &str, att: &[AttachmentRequest], blk: Option<&[Value]>) -> ApiResult<Value> => normalize_body_full_with_limits(t, att, blk, DEFAULT_MAX_MESSAGE_CHARS, 10);
    pub fn attach_mention_user_ids(body: &mut Value, ids: &[Uuid]) => if !ids.is_empty() && let Some(m) = body.as_object_mut() { m.insert("mention_user_ids".into(), Value::Array(ids.iter().take(50).map(|id| json!(id.to_string())).collect())); };
    pub fn attach_mention_all(body: &mut Value, all: bool) => if all && let Some(m) = body.as_object_mut() { m.insert("mention_all".into(), Value::Bool(true)); };
    pub fn attach_reply_to_message_id(body: &mut Value, rid: Option<Uuid>) => if let (Some(id), Some(m)) = (rid, body.as_object_mut()) { m.insert("reply_to_message_id".into(), Value::String(id.to_string())); };
    fn push_fields(obj: &Map<String, Value>, keys: &[&str], out: &mut Vec<String>) => for &k in keys { if let Some(s) = obj.get(k).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) { out.push(s.to_string()); } };
}

pub fn normalize_body_full_with_limits_and_card(
    t: &str,
    att: &[AttachmentRequest],
    blk: Option<&[Value]>,
    has_notebook_card: bool,
    mc: usize,
    ma: usize,
) -> ApiResult<Value> {
    let (text, blocks) = (t.trim(), blk.unwrap_or(&[]));
    req!(
        !text.is_empty() || !att.is_empty() || !blocks.is_empty() || has_notebook_card,
        "message_empty",
        "消息不能为空"
    );
    let (mc, ma) = (mc.clamp(1, 100_000), ma.clamp(1, 50));
    req!(
        text.chars().count() <= mc,
        "message_too_long",
        format!("消息不能超过 {mc} 个字符")
    );
    req!(
        att.len() <= ma,
        "attachment_limit",
        format!("一条消息最多 {ma} 个附件")
    );
    req!(
        blocks.len() <= 20,
        "block_limit",
        "一条消息最多 20 个结构化区块"
    );
    let mut bytes = 0usize;
    for b in blocks {
        let obj = b
            .as_object()
            .ok_or_else(|| ApiError::bad_request("block_invalid", "结构化区块必须是 JSON 对象"))?;
        let k = obj
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .ok_or_else(|| {
                ApiError::bad_request("block_invalid", "结构化区块缺少合法的 type 字段")
            })?;
        req!(
            !k.is_empty()
                && k.len() <= 48
                && k.bytes().all(|c| c.is_ascii_lowercase()
                    || c.is_ascii_digit()
                    || matches!(c, b'_' | b'-' | b'.')),
            "block_invalid",
            "结构化区块 type 格式不合法"
        );
        bytes += serde_json::to_vec(b).map_or(0, |v| v.len());
        req!(
            bytes <= 32 * 1024,
            "blocks_too_large",
            "结构化区块总大小不能超过 32KB"
        );
    }
    let mut body = json!({ "text": text });
    if !att.is_empty() {
        body["attachments"] = Value::Array(att.iter().map(|a| json!({ "file_id": a.file_id, "name": a.name, "mime": a.mime, "size": a.size })).collect());
    }
    if !blocks.is_empty() {
        body["blocks"] = Value::Array(blocks.to_vec());
    }
    refresh_message_search_text(&mut body);
    Ok(body)
}

pub fn normalize_body_full_with_limits(
    t: &str,
    att: &[AttachmentRequest],
    blk: Option<&[Value]>,
    mc: usize,
    ma: usize,
) -> ApiResult<Value> {
    normalize_body_full_with_limits_and_card(t, att, blk, false, mc, ma)
}

/// Attaches a validated 4-template structured card onto `messages.body` and updates `search_text`.
pub fn attach_structured_card(
    body: &mut Value,
    card: &oarchat_protocol::StructuredCardDto,
) -> ApiResult<()> {
    attach_structured_card_with_opts(body, card, false)
}

pub const MAX_STRUCTURED_CARD_JSON_BYTES: usize = 16 * 1024;

/// Same as `attach_structured_card`, optionally allowing localhost `http://` callback URLs
/// strictly in non-deployed dev/test environments (always paired with `slash_commands::validate_callback_url`).
pub fn attach_structured_card_with_opts(
    body: &mut Value,
    card: &oarchat_protocol::StructuredCardDto,
    allow_http_local: bool,
) -> ApiResult<()> {
    card.validate_with_local_http(allow_http_local)
        .map_err(|(code, msg)| ApiError::bad_request(code, msg))?;
    let serialized = serde_json::to_vec(card)
        .map_err(|_| ApiError::bad_request("invalid_structured_card", "卡片序列化失败"))?;
    if serialized.len() > MAX_STRUCTURED_CARD_JSON_BYTES {
        return Err(ApiError::bad_request(
            "invalid_structured_card",
            "结构化卡片体积超出 16 KB 上限",
        ));
    }
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::from_slice::<Value>(&serialized)
    {
        m.insert("card".into(), v);
        refresh_message_search_text(body);
    }
    Ok(())
}

/// Attaches cleaned Email-to-Channel metadata onto `messages.body` and updates `search_text`.
pub fn attach_email_meta(body: &mut Value, meta: &oarchat_protocol::EmailMessageMetaDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(meta)
    {
        m.insert("email_meta".into(), v);
        refresh_message_search_text(body);
    }
}

/// Marks a message as internal-only (`/note`), invisible to external guest accounts.
pub fn attach_internal_only(body: &mut Value, internal_only: bool) {
    if internal_only && let Some(m) = body.as_object_mut() {
        m.insert("internal_only".into(), Value::Bool(true));
    }
}

/// Attaches an ID-only E2EE notebook reference card onto `messages.body`.
/// Deliberately NEVER adds any title or plaintext into `search_text`.
pub fn attach_notebook_card(body: &mut Value, card: &oarchat_protocol::NotebookCardDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(card)
    {
        m.insert("notebook_card".into(), v);
    }
}

/// Attaches a server-generated Pulse analytics card onto `messages.body`.
/// Deliberately NEVER indexes card metrics into `search_text` so Guest search
/// cannot match or extract hidden analytics metrics (P0-1).
pub fn attach_analytics_card(body: &mut Value, card: &oarchat_protocol::AnalyticsCardDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(card)
    {
        m.insert("analytics_card".into(), v);
    }
}

/// Replaces any `analytics_card` inside `messages.body` with a stripped
/// `AnalyticsCardDto::redacted_placeholder()` before delivering to a Guest user (P0-1).
pub fn redact_analytics_card_in_body(body: &mut Value) -> bool {
    if let Some(m) = body.as_object_mut()
        && m.contains_key("analytics_card")
        && let Ok(placeholder) =
            serde_json::to_value(oarchat_protocol::AnalyticsCardDto::redacted_placeholder())
    {
        m.insert("analytics_card".into(), placeholder);
        return true;
    }
    false
}

/// Attaches a server-generated Beacon monitor card onto `messages.body`.
/// Deliberately NEVER indexes telemetry metrics into `search_text` so Guest search
/// cannot match or extract hidden server/infrastructure details (P0-1).
pub fn attach_monitor_card(body: &mut Value, card: &oarchat_protocol::MonitorCardDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(card)
    {
        m.insert("monitor_card".into(), v);
    }
}

/// Replaces any `monitor_card` inside `messages.body` with a stripped
/// `MonitorCardDto::redacted_placeholder()` before delivering to a Guest user (P0-1).
pub fn redact_monitor_card_in_body(body: &mut Value) -> bool {
    if let Some(m) = body.as_object_mut()
        && m.contains_key("monitor_card")
        && let Ok(placeholder) =
            serde_json::to_value(oarchat_protocol::MonitorCardDto::redacted_placeholder())
    {
        m.insert("monitor_card".into(), placeholder);
        return true;
    }
    false
}

pub fn attach_issue_card(body: &mut Value, card: &oarchat_protocol::IssueCardDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(card)
    {
        m.insert("issue_card".into(), v);
        refresh_message_search_text(body);
    }
}

/// Redacts internal Beacon-sourced, Triage, or workspace-unscoped `issue_card` payloads
/// for Guest viewers while preserving channel-scoped normal issue cards.
/// Always refreshes `search_text` after redaction so no restricted issue title/key leaks.
pub fn redact_issue_card_in_body(body: &mut Value) -> bool {
    let mut needs_refresh = false;
    let mut replaced = false;
    if let Some(m) = body.as_object_mut()
        && let Some(card_val) = m.get("issue_card")
        && let Ok(card) = serde_json::from_value::<oarchat_protocol::IssueCardDto>(card_val.clone())
        && card.is_restricted_for_guest()
    {
        if !card.redacted
            && let Ok(v) =
                serde_json::to_value(oarchat_protocol::IssueCardDto::redacted_placeholder())
        {
            m.insert("issue_card".into(), v);
            replaced = true;
            needs_refresh = true;
        } else if m.contains_key("search_text") {
            needs_refresh = true;
        }
    }
    if needs_refresh {
        refresh_message_search_text(body);
    }
    replaced
}

fn detect_meeting_provider(host: &str) -> &'static str {
    let h = host.to_ascii_lowercase();
    if h == "meet.google.com" {
        "google_meet"
    } else if h == "zoom.us" || h.ends_with(".zoom.us") {
        "zoom"
    } else if h == "teams.microsoft.com" || h == "teams.live.com" {
        "teams"
    } else if h == "meet.jit.si" || h.ends_with(".jitsi.net") {
        "jitsi"
    } else {
        "custom"
    }
}

fn default_meeting_title(provider: &str) -> &'static str {
    match provider {
        "google_meet" => "Google Meet",
        "zoom" => "Zoom Meeting",
        "teams" => "Microsoft Teams",
        "jitsi" => "Jitsi Meet",
        _ => "External Meeting",
    }
}

/// Validates and normalizes an external meeting URL (`https://` ONLY — rejects `javascript:`, `http://`, etc.).
pub fn validate_https_meeting_url(raw: &str) -> ApiResult<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 1024
        || trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(ApiError::bad_request(
            "invalid_meeting_url",
            "会议链接无效或长度超出限制",
        ));
    }
    let parsed = reqwest::Url::parse(trimmed).map_err(|_| {
        ApiError::bad_request(
            "invalid_meeting_url",
            "会议链接格式不正确，仅支持 https:// 链接",
        )
    })?;
    if parsed.scheme() != "https" {
        return Err(ApiError::bad_request(
            "invalid_meeting_url",
            "安全策略要求外部会议链接必须使用 https:// 协议",
        ));
    }
    let Some(host) = parsed.host_str().filter(|h| !h.is_empty()) else {
        return Err(ApiError::bad_request(
            "invalid_meeting_url",
            "会议链接缺少有效主机名",
        ));
    };
    Ok((parsed.to_string(), host.to_ascii_lowercase()))
}

/// Resolves an explicit `meeting` DTO or `/meet [url] [title]` slash command into a normalized
/// `(fallback_text, MeetingCardDto)` pair. Available on ALL plans including Community.
pub fn resolve_meeting_card(
    text: &str,
    explicit: Option<&MeetingCardDto>,
) -> ApiResult<Option<(String, MeetingCardDto)>> {
    if let Some(m) = explicit {
        let (url, host) = validate_https_meeting_url(&m.url)?;
        let provider = if m.provider.trim().is_empty() {
            detect_meeting_provider(&host).to_string()
        } else {
            m.provider.trim().chars().take(32).collect()
        };
        let title = {
            let t = m.title.trim();
            if t.is_empty() {
                default_meeting_title(&provider).to_string()
            } else {
                t.chars().take(120).collect()
            }
        };
        let host_name = m
            .host_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect())
            .or(Some(host));
        let fallback_text = if text.trim().is_empty() {
            format!("{title}\n{url}")
        } else {
            text.trim().to_string()
        };
        return Ok(Some((
            fallback_text,
            MeetingCardDto {
                url,
                title,
                provider,
                host_name,
            },
        )));
    }

    let trimmed = text.trim();
    let rest = if trimmed.eq_ignore_ascii_case("/meet") {
        ""
    } else if let Some(after) = trimmed.strip_prefix("/meet") {
        if after.chars().next().is_some_and(char::is_whitespace) {
            after.trim()
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };

    let (url, host, title_raw) = if rest.is_empty() {
        let slug = Uuid::new_v4().simple().to_string();
        let url = format!("https://meet.jit.si/oarchat-{}", &slug[..12]);
        (url, "meet.jit.si".to_string(), "")
    } else {
        let mut parts = rest.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or_default().trim();
        let tail = parts.next().unwrap_or_default().trim();
        let lower_first = first.to_ascii_lowercase();
        if lower_first.starts_with("https://") {
            let (u, h) = validate_https_meeting_url(first)?;
            (u, h, tail)
        } else if lower_first.starts_with("http://")
            || lower_first.starts_with("javascript:")
            || lower_first.starts_with("data:")
            || lower_first.starts_with("file:")
        {
            return Err(ApiError::bad_request(
                "invalid_meeting_url",
                "安全策略要求外部会议链接必须使用 https:// 协议",
            ));
        } else {
            let slug = Uuid::new_v4().simple().to_string();
            let url = format!("https://meet.jit.si/oarchat-{}", &slug[..12]);
            (url, "meet.jit.si".to_string(), rest)
        }
    };

    let provider = detect_meeting_provider(&host).to_string();
    let title = if title_raw.is_empty() {
        default_meeting_title(&provider).to_string()
    } else {
        title_raw.chars().take(120).collect()
    };
    let card = MeetingCardDto {
        url: url.clone(),
        title: title.clone(),
        provider,
        host_name: Some(host),
    };
    let fallback_text = format!("{title}\n{url}");
    Ok(Some((fallback_text, card)))
}

pub fn attach_meeting_card(body: &mut Value, card: &MeetingCardDto) {
    if let Some(m) = body.as_object_mut()
        && let Ok(v) = serde_json::to_value(card)
    {
        m.insert("meeting".into(), v);
        refresh_message_search_text(body);
    }
}

pub(crate) fn refresh_message_search_text(body: &mut Value) {
    let mut terms = Vec::new();
    if let Some(bs) = body.get("blocks").and_then(Value::as_array) {
        for b in bs.iter().filter_map(Value::as_object) {
            push_fields(
                b,
                &["title", "subtitle", "text", "summary", "status"],
                &mut terms,
            );
            if let Some(fs) = b.get("fields").and_then(Value::as_array) {
                for f in fs.iter().filter_map(Value::as_object) {
                    push_fields(f, &["label", "value"], &mut terms);
                }
            }
        }
    }
    if let Some(mt) = body.get("meeting").and_then(Value::as_object) {
        push_fields(mt, &["title", "provider", "host_name"], &mut terms);
    }
    if let Some(ic_val) = body.get("issue_card")
        && let Ok(card) = serde_json::from_value::<oarchat_protocol::IssueCardDto>(ic_val.clone())
        && !card.is_restricted_for_guest()
        && let Some(ic) = ic_val.as_object()
    {
        push_fields(ic, &["issue_key", "title", "status", "pr_ref"], &mut terms);
    }
    if let Some(card_val) = body.get("card")
        && let Ok(card) =
            serde_json::from_value::<oarchat_protocol::StructuredCardDto>(card_val.clone())
    {
        let summary = card.search_summary();
        if !summary.is_empty() {
            terms.push(summary);
        }
    }
    if let Some(em) = body.get("email_meta").and_then(Value::as_object) {
        push_fields(
            em,
            &["subject", "from_email", "from_name", "to_address"],
            &mut terms,
        );
    }
    let Some(m) = body.as_object_mut() else {
        return;
    };
    let txt = m.get("text").and_then(Value::as_str).unwrap_or_default();
    let txt_chars = txt.chars().count();
    let bounded_txt: String = if txt_chars > MAX_SEARCH_TEXT_INDEX_CHARS {
        txt.chars().take(MAX_SEARCH_TEXT_INDEX_CHARS).collect()
    } else {
        txt.to_string()
    };
    if terms.is_empty() {
        if txt_chars > MAX_SEARCH_TEXT_INDEX_CHARS {
            m.insert("search_text".into(), Value::String(bounded_txt));
        } else {
            m.remove("search_text");
        }
        return;
    }
    let joined = terms.join(" ");
    m.insert(
        "search_text".into(),
        Value::String(if bounded_txt.is_empty() {
            joined
        } else {
            format!("{bounded_txt} {joined}")
        }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn empty_body_is_rejected() {
        assert!(normalize_body("   ").is_err());
    }

    #[test]
    fn body_is_trimmed_and_limited() {
        let value = normalize_body("  hello  ").expect("valid body");
        assert_eq!(value["text"], "hello");
        assert!(value.get("search_text").is_none());

        let exact_max = "x".repeat(DEFAULT_MAX_MESSAGE_CHARS);
        let ok_max = normalize_body(&exact_max).expect("40,000-char body must succeed");
        assert_eq!(
            ok_max["text"].as_str().unwrap().chars().count(),
            DEFAULT_MAX_MESSAGE_CHARS
        );
        assert_eq!(
            ok_max["search_text"].as_str().unwrap().chars().count(),
            MAX_SEARCH_TEXT_INDEX_CHARS,
            "gin_trgm_ops search_text must be bounded at 16,000 chars while text stays lossless"
        );

        let too_long = "x".repeat(DEFAULT_MAX_MESSAGE_CHARS + 1);
        assert!(normalize_body(&too_long).is_err());
    }

    #[test]
    fn blocks_payload_validates_and_extracts_search_text() {
        let blocks = vec![serde_json::json!({
            "type": "agent_task",
            "title": "PR #142 Ready for Review",
            "fields": [{ "label": "Branch", "value": "feat/blocks-v1" }]
        })];
        let body = normalize_body_full("", &[], Some(&blocks)).expect("valid blocks body");
        assert_eq!(body["blocks"].as_array().unwrap().len(), 1);
        assert!(
            body["search_text"]
                .as_str()
                .unwrap()
                .contains("PR #142 Ready for Review")
        );

        let invalid = vec![serde_json::json!({ "title": "missing-type" })];
        assert!(normalize_body_full("", &[], Some(&invalid)).is_err());
    }

    #[test]
    fn patch_me_request_distinguishes_omitted_vs_null_vs_value_title() {
        let omitted: PatchMeRequest = serde_json::from_str(r#"{"display_name":"Alice"}"#).unwrap();
        assert_eq!(omitted.title, None);

        let cleared_null: PatchMeRequest = serde_json::from_str(r#"{"title":null}"#).unwrap();
        assert_eq!(cleared_null.title, Some(None));

        let cleared_empty: PatchMeRequest = serde_json::from_str(r#"{"title":"   "}"#).unwrap();
        assert_eq!(cleared_empty.title, Some(Some("   ".to_string())));

        let set: PatchMeRequest = serde_json::from_str(r#"{"title":"Design System"}"#).unwrap();
        assert_eq!(set.title, Some(Some("Design System".to_string())));
    }

    #[test]
    fn patch_me_request_distinguishes_omitted_vs_null_vs_value_avatar() {
        let omitted: PatchMeRequest = serde_json::from_str(r#"{"display_name":"Alice"}"#).unwrap();
        assert_eq!(omitted.avatar_file_id, None);

        let cleared: PatchMeRequest = serde_json::from_str(r#"{"avatar_file_id":null}"#).unwrap();
        assert_eq!(cleared.avatar_file_id, Some(None));

        let id = Uuid::new_v4();
        let set: PatchMeRequest =
            serde_json::from_str(&format!(r#"{{"avatar_file_id":"{id}"}}"#)).unwrap();
        assert_eq!(set.avatar_file_id, Some(Some(id)));
    }

    #[test]
    fn normalize_title_trims_limits_and_rejects_control_chars() {
        assert_eq!(
            crate::db::normalize_title("  Design   System \n ").unwrap(),
            Some("Design System".to_string())
        );
        assert_eq!(crate::db::normalize_title("   ").unwrap(), None);
        assert_eq!(
            crate::db::normalize_title(&"a".repeat(32)).unwrap(),
            Some("a".repeat(32))
        );
        assert_eq!(
            crate::db::normalize_title(&"a".repeat(33))
                .unwrap_err()
                .code(),
            "title_length"
        );
        assert_eq!(
            crate::db::normalize_title("bad\u{0000}title")
                .unwrap_err()
                .code(),
            "title_invalid"
        );
    }

    #[test]
    fn normalize_workspace_name_trims_collapses_limits_and_rejects_invalid() {
        assert_eq!(
            crate::db::normalize_workspace_name("  Acme   Studio \n\t ").unwrap(),
            "Acme Studio"
        );
        assert_eq!(
            crate::db::normalize_workspace_name("   \n\t  ")
                .unwrap_err()
                .code(),
            "workspace_name_empty"
        );
        assert_eq!(
            crate::db::normalize_workspace_name(&"a".repeat(60)).unwrap(),
            "a".repeat(60)
        );
        assert_eq!(
            crate::db::normalize_workspace_name(&"a".repeat(61))
                .unwrap_err()
                .code(),
            "workspace_name_length"
        );
        assert_eq!(
            crate::db::normalize_workspace_name("bad\u{0000}ws")
                .unwrap_err()
                .code(),
            "workspace_name_invalid"
        );
    }

    #[test]
    fn ws_reply_events_serialize_parent_reply_count_only_when_present() {
        let ch = Uuid::new_v4();
        let msg_id = Uuid::new_v4();
        let parent_id = Uuid::new_v4();
        let client_id = Uuid::new_v4();
        let now = Utc::now();

        let ack_top = serde_json::to_value(WsServerEvent::MessageAck {
            client_msg_id: client_id,
            message_id: msg_id,
            channel_id: ch,
            seq: 1,
            created_at: now,
            parent_reply_count: None,
        })
        .unwrap();
        assert!(ack_top.get("parent_reply_count").is_none());

        let ack_reply = serde_json::to_value(WsServerEvent::MessageAck {
            client_msg_id: client_id,
            message_id: msg_id,
            channel_id: ch,
            seq: 2,
            created_at: now,
            parent_reply_count: Some(1),
        })
        .unwrap();
        assert_eq!(ack_reply["parent_reply_count"], 1);

        let deleted_reply = serde_json::to_value(WsServerEvent::MessageDeleted {
            channel_id: ch,
            message_id: msg_id,
            parent_id: Some(parent_id),
            parent_reply_count: Some(0),
        })
        .unwrap();
        assert_eq!(deleted_reply["parent_reply_count"], 0);
    }

    #[test]
    fn search_query_defaults_empty_q_for_filter_only_browse() {
        let sender = Uuid::new_v4();
        let channel = Uuid::new_v4();
        let omitted: SearchQuery = serde_json::from_value(serde_json::json!({
            "sender_id": sender,
            "channel_id": channel,
        }))
        .expect("omitted q should default to empty string");
        assert!(omitted.q.is_empty());
        assert_eq!(omitted.sender_id, Some(sender));
        assert_eq!(omitted.channel_id, Some(channel));

        let empty: SearchQuery = serde_json::from_value(serde_json::json!({
            "q": "",
            "sender_id": sender,
        }))
        .expect("empty q with sender_id should deserialize");
        assert!(empty.q.is_empty());
        assert_eq!(empty.sender_id, Some(sender));
    }

    #[test]
    fn redact_issue_card_protects_beacon_and_triage_while_preserving_channel_issue() {
        let mut beacon_body = json!({ "text": "" });
        attach_issue_card(
            &mut beacon_body,
            &oarchat_protocol::IssueCardDto {
                redacted: false,
                issue_id: Uuid::new_v4(),
                issue_key: "OAR-151".into(),
                title: "prod-eu-01 WAL stall".into(),
                status: "todo".into(),
                priority: "urgent".into(),
                assignee_id: None,
                assignee_name: Some("Lin Su".into()),
                channel_id: None,
                channel_name: None,
                cycle_name: Some("Cycle 12".into()),
                pr_ref: None,
                source_type: Some("beacon".into()),
                subtask_done: 0,
                subtask_total: 1,
                updated_at: None,
            },
        );
        assert!(
            beacon_body.get("search_text").is_none(),
            "restricted Beacon issue_card must never populate search_text"
        );
        // Even if legacy rows had pre-populated search_text, redaction strips it.
        beacon_body["search_text"] = json!("OAR-151 prod-eu-01 WAL stall");
        assert!(redact_issue_card_in_body(&mut beacon_body));
        assert_eq!(beacon_body["issue_card"]["redacted"], true);
        assert_eq!(beacon_body["issue_card"]["title"], "");
        assert_eq!(beacon_body["issue_card"]["issue_key"], "");
        assert!(beacon_body["issue_card"].get("source_type").is_none());
        assert!(
            beacon_body.get("search_text").is_none(),
            "redact_issue_card_in_body must strip leaked search_text"
        );

        let mut ch_body = json!({ "text": "" });
        attach_issue_card(
            &mut ch_body,
            &oarchat_protocol::IssueCardDto {
                redacted: false,
                issue_id: Uuid::new_v4(),
                issue_key: "OAR-142".into(),
                title: "Fix WAL race".into(),
                status: "in_progress".into(),
                priority: "urgent".into(),
                assignee_id: None,
                assignee_name: Some("Alex Chen".into()),
                channel_id: Some(Uuid::new_v4()),
                channel_name: Some("engineering".into()),
                cycle_name: Some("Cycle 12".into()),
                pr_ref: Some("PR #418".into()),
                source_type: Some("chat".into()),
                subtask_done: 2,
                subtask_total: 3,
                updated_at: None,
            },
        );
        assert!(
            ch_body["search_text"]
                .as_str()
                .is_some_and(|s| s.contains("OAR-142") && s.contains("Fix WAL race"))
        );
        assert!(!redact_issue_card_in_body(&mut ch_body));
        assert_eq!(ch_body["issue_card"]["redacted"], false);
        assert_eq!(ch_body["issue_card"]["title"], "Fix WAL race");
    }

    #[test]
    fn refresh_search_text_caps_oversized_text_and_blocks_at_16k_chars() {
        let mut body = json!({
            "text": "a".repeat(25_000),
            "blocks": [
                { "type": "section", "text": { "type": "mrkdwn", "text": "b".repeat(8_000) } }
            ]
        });
        refresh_message_search_text(&mut body);
        let st = body["search_text"].as_str().expect("search_text present");
        assert_eq!(st.chars().count(), MAX_SEARCH_TEXT_INDEX_CHARS);
        assert_eq!(body["text"].as_str().unwrap().chars().count(), 25_000);
    }
}
