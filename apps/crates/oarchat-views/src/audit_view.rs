//! 1:1 Quiet Precision v5.0 (Tide Slate) Workspace Audit Log settings view.
//! Mirrors the reference Flutter `AuditLogPage` across desktop, tablet, mobile,
//! and ultra-compact (`320px @ 130%`) viewports with server-filtered queries,
//! RFC 4180 UTF-8 BOM CSV export, rich change summaries, and mobile filter sheet.

use crate::live_api::{self, AuditExportFetchOutcome};
use crate::live_api_ext;
use crate::local_cache::current_session_generation;
use crate::state::{ActiveOverlay as Ov, AuditLogItem, ClientStore, reactive_avatar};
use crate::{
    icon_btn_press_wash, row_hover_wash, with_icon_btn_feedback_store,
    with_row_press_feedback_touch, with_sheet_row_feedback,
};
use chrono::{Local, NaiveDate, Utc};
use nsh_core::element::{ClipboardWrite, Composition, ElementRef, input};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::{
    format_chat_time, format_local_date, format_local_datetime, format_local_short_datetime,
};
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R};
use oarchat_ui::{
    OarChatButtonVariant as BVar, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, enter_modal_sheet, enter_popover, fade_backdrop, oarchat_action_button,
    oarchat_tooltip, skeleton_pulse, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s).text_size(px(sz)).text_color(c)
}

fn tmono(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    tc(s, sz, c).font_family(F::MONO)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn copy_clip(store: ClientStore, val: String, ok_key: &'static str) {
    store.copy_text_with_toast(val, store.tr(ok_key));
}

/// Escapes a CSV cell according to RFC 4180 and neutralizes spreadsheet formula
/// injection (`=`, `+`, `-`, `@`, leading whitespace/control chars + formula trigger).
pub fn escape_audit_csv_cell(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() + 4);
    let trimmed = raw.trim_start_matches(|c: char| c.is_whitespace() || c.is_control());
    let pfx = raw.chars().next().is_some_and(char::is_control)
        || trimmed.starts_with(['=', '+', '-', '@']);
    let qt = raw.contains([',', '"', '\n', '\r']);
    if qt {
        out.push('"');
    }
    if pfx {
        out.push('\'');
    }
    if qt && raw.contains('"') {
        for ch in raw.chars() {
            if ch == '"' {
                out.push_str("\"\"");
            } else {
                out.push(ch);
            }
        }
    } else {
        out.push_str(raw);
    }
    if qt {
        out.push('"');
    }
    out
}

fn append_audit_csv_row(csv: &mut String, log: &AuditLogItem) {
    let created = log
        .created_at_dt
        .map(|dt| dt.to_rfc3339())
        .unwrap_or_else(|| log.timestamp.clone());
    let actor_id = log.actor_id.map_or_else(String::new, |u| u.to_string());
    let meta = if log.meta_json.trim().is_empty() {
        "{}"
    } else {
        log.meta_json.as_str()
    };
    let ip = if log.ip == "-" { "" } else { log.ip.as_str() };
    let cells = [
        log.id.as_str(),
        created.as_str(),
        actor_id.as_str(),
        log.actor.as_str(),
        log.event_code.as_str(),
        log.target_type.as_str(),
        log.target_id.as_str(),
        ip,
        meta,
    ];
    for (i, cell) in cells.into_iter().enumerate() {
        if i > 0 {
            csv.push(',');
        }
        csv.push_str(&escape_audit_csv_cell(cell));
    }
    csv.push('\n');
}

/// Builds a UTF-8 BOM CSV matching Flutter's 9-column schema for Excel compatibility.
pub fn build_audit_logs_csv(logs: &[AuditLogItem]) -> String {
    let mut csv = String::with_capacity(80 + logs.len().saturating_mul(160));
    csv.push('\u{FEFF}');
    csv.push_str("id,created_at,actor_id,actor_name,action,target_type,target_id,ip,meta_json\n");
    for log in logs {
        append_audit_csv_row(&mut csv, log);
    }
    csv
}

#[cfg(target_arch = "wasm32")]
async fn build_audit_logs_csv_cooperative(
    logs: &[AuditLogItem],
    still_same_context: impl Fn() -> bool,
) -> Option<String> {
    let mut csv = String::with_capacity(80 + logs.len().saturating_mul(160));
    csv.push('\u{FEFF}');
    csv.push_str("id,created_at,actor_id,actor_name,action,target_type,target_id,ip,meta_json\n");
    let perf = web_sys::window().and_then(|w| w.performance());
    let mut slice_start = perf.as_ref().map_or(0.0, |p| p.now());
    for (idx, log) in logs.iter().enumerate() {
        append_audit_csv_row(&mut csv, log);
        if (idx + 1) % 32 == 0 {
            let should_yield = perf
                .as_ref()
                .map_or((idx + 1) % 128 == 0, |p| p.now() - slice_start >= 3.0);
            if should_yield {
                nsh_core::prelude::next_frame().await;
                if !still_same_context() {
                    return None;
                }
                slice_start = perf.as_ref().map_or(0.0, |p| p.now());
            }
        }
    }
    Some(csv)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AuditRisk {
    Positive,
    Warning,
    Danger,
    Neutral,
}

fn risk_for_action(action: &str) -> AuditRisk {
    match action {
        "workspace.member_removed"
        | "workspace.member_deactivated"
        | "workspace.invite_revoked"
        | "channel.delete"
        | "channel.deleted"
        | "channel.member_removed"
        | "message.delete"
        | "file.delete"
        | "webhook.revoked"
        | "auth.login_failed"
        | "auth.refresh_reuse_detected"
        | "auth.session_revoked"
        | "auth.other_sessions_revoked" => AuditRisk::Danger,
        "workspace.role_changed"
        | "member.role_changed"
        | "workspace.renamed"
        | "workspace.invite_reset"
        | "channel.privacy_changed"
        | "channel.updated"
        | "channel.update"
        | "channel.group_dm_renamed"
        | "user.password_changed"
        | "auth.password_reset" => AuditRisk::Warning,
        "workspace.member_added"
        | "workspace.member_reactivated"
        | "workspace.invite_created"
        | "invite.created"
        | "workspace.invite_accepted"
        | "channel.create"
        | "channel.created"
        | "channel.member_added"
        | "channel.self_joined"
        | "webhook.created"
        | "auth.register" => AuditRisk::Positive,
        _ => AuditRisk::Neutral,
    }
}

fn risk_color(risk: AuditRisk) -> AdaptiveColor {
    match risk {
        AuditRisk::Positive => P::green_dot(),
        AuditRisk::Warning => P::amber(),
        AuditRisk::Danger => P::red(),
        AuditRisk::Neutral => P::ink4(),
    }
}

fn tag_label_for_action(store: ClientStore, action: &str) -> String {
    let key = if action.starts_with("workspace.invite") || action.starts_with("invite.") {
        "auditTagInvite"
    } else if action.starts_with("workspace.member")
        || action == "workspace.role_changed"
        || action.starts_with("member.")
    {
        "auditTagMembers"
    } else if action.starts_with("workspace.") {
        "auditTagWorkspace"
    } else if action.starts_with("channel.") {
        "auditTagChannel"
    } else if action.starts_with("message.") {
        "auditTagMessage"
    } else if action.starts_with("file.") {
        "auditTagFile"
    } else if action.starts_with("webhook.") {
        "auditTagIntegration"
    } else if action.starts_with("billing.") {
        "auditTagBilling"
    } else if action.starts_with("auth.") || action.starts_with("user.") {
        "auditTagSecurity"
    } else {
        "auditTagWorkspace"
    };
    store.tr(key)
}

fn localized_role(store: ClientStore, raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "owner" => store.tr("settingsRoleOwner"),
        "admin" => store.tr("settingsRoleAdmin"),
        "member" => store.tr("settingsRoleMember"),
        _ => raw.to_string(),
    }
}

fn localized_privacy(store: ClientStore, raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "public" => store.tr("public"),
        "private" => store.tr("private"),
        _ => raw.to_string(),
    }
}

#[derive(Default)]
struct ParsedMeta {
    strings: HashMap<String, String>,
    is_private: Option<bool>,
}

impl ParsedMeta {
    fn is_empty(&self) -> bool {
        self.strings.is_empty() && self.is_private.is_none()
    }
}

/// Lightweight O(n) single-pass scanner for flat top-level JSON metadata fields,
/// avoiding synchronous `serde_json::from_str::<Value>` DOM allocations on the UI thread.
fn parse_json_string(bytes: &[u8], i: &mut usize) -> Option<String> {
    if *i >= bytes.len() || bytes[*i] != b'"' {
        return None;
    }
    *i += 1;
    let mut out = String::new();
    while *i < bytes.len() {
        let b = bytes[*i];
        if b == b'"' {
            *i += 1;
            return Some(out);
        }
        if b == b'\\' {
            *i += 1;
            if *i >= bytes.len() {
                return None;
            }
            match bytes[*i] {
                b'"' => {
                    out.push('"');
                    *i += 1;
                }
                b'\\' => {
                    out.push('\\');
                    *i += 1;
                }
                b'/' => {
                    out.push('/');
                    *i += 1;
                }
                b'b' => {
                    out.push('\u{0008}');
                    *i += 1;
                }
                b'f' => {
                    out.push('\u{000C}');
                    *i += 1;
                }
                b'n' => {
                    out.push('\n');
                    *i += 1;
                }
                b'r' => {
                    out.push('\r');
                    *i += 1;
                }
                b't' => {
                    out.push('\t');
                    *i += 1;
                }
                b'u' if *i + 5 <= bytes.len() => {
                    let hex = std::str::from_utf8(&bytes[*i + 1..*i + 5]).ok()?;
                    let code = u16::from_str_radix(hex, 16).ok()?;
                    *i += 5;
                    if (0xD800..=0xDBFF).contains(&code)
                        && *i + 6 <= bytes.len()
                        && bytes[*i] == b'\\'
                        && bytes[*i + 1] == b'u'
                    {
                        let low_hex = std::str::from_utf8(&bytes[*i + 2..*i + 6]).ok()?;
                        if let Ok(low) = u16::from_str_radix(low_hex, 16)
                            && (0xDC00..=0xDFFF).contains(&low)
                        {
                            *i += 6;
                            let cp =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            if let Some(ch) = char::from_u32(cp) {
                                out.push(ch);
                            }
                            continue;
                        }
                    }
                    if let Some(ch) = char::from_u32(code as u32) {
                        out.push(ch);
                    }
                }
                other => {
                    out.push(other as char);
                    *i += 1;
                }
            }
        } else {
            let start = *i;
            while *i < bytes.len() && bytes[*i] != b'"' && bytes[*i] != b'\\' {
                *i += 1;
            }
            if let Ok(seg) = std::str::from_utf8(&bytes[start..*i]) {
                out.push_str(seg);
            } else {
                return None;
            }
        }
    }
    None
}

fn skip_json_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn skip_json_value(bytes: &[u8], i: &mut usize) {
    skip_json_ws(bytes, i);
    if *i >= bytes.len() {
        return;
    }
    match bytes[*i] {
        b'"' => {
            let _ = parse_json_string(bytes, i);
        }
        b'{' | b'[' => {
            let mut depth = 0usize;
            while *i < bytes.len() {
                match bytes[*i] {
                    b'"' => {
                        let _ = parse_json_string(bytes, i);
                    }
                    b'{' | b'[' => {
                        depth += 1;
                        *i += 1;
                    }
                    b'}' | b']' => {
                        depth = depth.saturating_sub(1);
                        *i += 1;
                        if depth == 0 {
                            break;
                        }
                    }
                    _ => *i += 1,
                }
            }
        }
        _ => {
            while *i < bytes.len() && !matches!(bytes[*i], b',' | b'}' | b']') {
                *i += 1;
            }
        }
    }
}

fn parse_meta(log: &AuditLogItem) -> ParsedMeta {
    let raw = log.meta_json.trim();
    if raw.is_empty() || !raw.starts_with('{') {
        return ParsedMeta::default();
    }
    let bytes = raw.as_bytes();
    let mut i = 1;
    let mut out = ParsedMeta::default();
    loop {
        skip_json_ws(bytes, &mut i);
        if i >= bytes.len() || bytes[i] == b'}' {
            break;
        }
        let Some(key) = parse_json_string(bytes, &mut i) else {
            break;
        };
        skip_json_ws(bytes, &mut i);
        if i >= bytes.len() || bytes[i] != b':' {
            break;
        }
        i += 1;
        skip_json_ws(bytes, &mut i);
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'"' {
            if let Some(val) = parse_json_string(bytes, &mut i) {
                out.strings.insert(key, val);
            } else {
                break;
            }
        } else if key == "is_private" && bytes[i..].starts_with(b"true") {
            out.is_private = Some(true);
            i += 4;
        } else if key == "is_private" && bytes[i..].starts_with(b"false") {
            out.is_private = Some(false);
            i += 5;
        } else {
            skip_json_value(bytes, &mut i);
        }
        skip_json_ws(bytes, &mut i);
        if i < bytes.len() && bytes[i] == b',' {
            i += 1;
        } else {
            break;
        }
    }
    out
}

fn meta_str(meta: &ParsedMeta, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|k| {
        meta.strings
            .get(*k)
            .map(String::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
    })
}

fn short_id(id: &str) -> String {
    let trimmed = id.trim();
    if trimmed.chars().count() <= 16 {
        trimmed.to_string()
    } else {
        let prefix: String = trimmed.chars().take(12).collect();
        format!("{prefix}\u{2026}")
    }
}

fn resolve_target_subject(
    store: ClientStore,
    log: &AuditLogItem,
    meta: &ParsedMeta,
    channel_names: &HashMap<String, String>,
) -> Option<String> {
    if log.event_code.starts_with("workspace.invite") || log.event_code.starts_with("invite.") {
        if let Some(code) = meta_str(meta, &["code", "invite_code"]) {
            return Some(code);
        }
        if let Some(email) = meta_str(meta, &["target_email", "email"]) {
            return Some(email);
        }
    }
    if log.event_code == "channel.group_dm_renamed"
        && let Some(title) = meta_str(meta, &["title"])
    {
        return Some(title);
    }
    if matches!(log.target_type.as_str(), "user" | "member") {
        if let Ok(uid) = Uuid::parse_str(log.target_id.trim())
            && let Some(name) = store
                .member_index_memo
                .with_untracked(|idx| idx.by_id(uid).map(|m| m.display_name.clone()))
            && !name.trim().is_empty()
        {
            return Some(name);
        }
        if let Some(name) = meta_str(
            meta,
            &[
                "display_name",
                "member_name",
                "target_name",
                "target_email",
                "email",
            ],
        ) {
            return Some(name);
        }
    }
    if log.target_type == "channel" {
        if let Some(ch_name) = channel_names.get(&log.target_id)
            && !ch_name.trim().is_empty()
        {
            return Some(format!("#{}", ch_name.trim()));
        }
        if let Some(name) = meta_str(meta, &["name", "channel_name", "new_name"]) {
            return Some(if name.starts_with('#') {
                name
            } else {
                format!("#{name}")
            });
        }
    }
    if log.target_type == "file"
        && let Some(name) = meta_str(meta, &["filename", "name", "file_name"])
    {
        return Some(name);
    }
    if log.target_type == "webhook"
        && let Some(name) = meta_str(meta, &["name", "webhook_name"])
    {
        return Some(name);
    }
    if log.target_type == "workspace"
        && let Some(name) = meta_str(meta, &["to", "new_name", "name"])
    {
        return Some(name);
    }
    let fallback = log.target.trim();
    (!fallback.is_empty() && fallback != log.target_type).then(|| fallback.to_string())
}

fn extract_change_summary(
    store: ClientStore,
    log: &AuditLogItem,
    meta: &ParsedMeta,
) -> Option<String> {
    if meta.is_empty() {
        return None;
    }
    if log.event_code == "channel.privacy_changed"
        && let (Some(f), Some(t)) = (meta_str(meta, &["from"]), meta_str(meta, &["to"]))
        && f != t
    {
        return Some(format!(
            "{} \u{2192} {}",
            localized_privacy(store, &f),
            localized_privacy(store, &t)
        ));
    }
    if log.event_code == "workspace.renamed"
        && let (Some(f), Some(t)) = (
            meta_str(meta, &["from", "old_name", "previous_name"]),
            meta_str(meta, &["to", "new_name", "name"]),
        )
        && f != t
    {
        return Some(format!("{f} \u{2192} {t}"));
    }
    let old_role = meta_str(meta, &["old_role", "from_role", "from"]);
    let new_role = meta_str(meta, &["new_role", "to_role", "to", "role"]);
    if let (Some(o), Some(n)) = (&old_role, &new_role)
        && o != n
    {
        return Some(format!(
            "{} \u{2192} {}",
            localized_role(store, o),
            localized_role(store, n)
        ));
    }
    if matches!(
        log.event_code.as_str(),
        "workspace.role_changed" | "member.role_changed"
    ) && let Some(n) = new_role
    {
        return Some(localized_role(store, &n));
    }
    if let (Some(o), Some(n)) = (
        meta_str(meta, &["old_name", "previous_name"]),
        meta_str(meta, &["new_name", "name"]),
    ) && o != n
    {
        return Some(format!("{o} \u{2192} {n}"));
    }
    if let Some(is_priv) = meta.is_private {
        return Some(store.tr(if is_priv { "private" } else { "public" }));
    }
    if let Some(topic) = meta_str(meta, &["topic"]) {
        return Some(topic);
    }
    if let Some(email) = meta_str(meta, &["target_email", "email"]) {
        return Some(email);
    }
    meta_str(meta, &["code", "invite_code"])
}

fn resolve_actor_display(store: ClientStore, log: &AuditLogItem) -> (String, Option<String>, bool) {
    let mem = log
        .actor_id
        .and_then(|id| {
            store
                .member_index_memo
                .with_untracked(|idx| idx.by_id(id).cloned())
        })
        .or_else(|| {
            (!log.actor.trim().is_empty()).then(|| {
                store
                    .member_index_memo
                    .with_untracked(|idx| idx.by_name(log.actor.trim()).cloned())
            })?
        });
    let is_system = log.actor_id.is_none() && log.actor.trim().is_empty();
    let name = if let Some(ref m) = mem
        && !m.display_name.trim().is_empty()
    {
        m.display_name.clone()
    } else if !log.actor.trim().is_empty() {
        log.actor.trim().to_string()
    } else {
        store.tr("auditActorSystem")
    };
    let avatar_url = mem
        .and_then(|m| m.avatar_url.clone())
        .or_else(|| log.actor_avatar_url.clone());
    (name, avatar_url, is_system)
}

fn format_audit_day_header(store: ClientStore, day: NaiveDate, today: NaiveDate) -> String {
    let diff = (today - day).num_days();
    if diff == 0 {
        return store.tr("today");
    }
    if diff == 1 {
        return store.tr("yesterday");
    }
    let dt = day
        .and_hms_opt(12, 0, 0)
        .and_then(|n| n.and_local_timezone(Local).single())
        .map(|l| l.with_timezone(&Utc));
    match dt {
        Some(utc) => format_local_date(store.locale.get_untracked(), utc),
        None => day.format("%Y-%m-%d").to_string(),
    }
}

fn format_audit_row_time(store: ClientStore, log: &AuditLogItem, today: NaiveDate) -> String {
    let Some(dt) = log.created_at_dt else {
        return log.timestamp.clone();
    };
    let local = dt.with_timezone(&Local);
    let diff = (today - local.date_naive()).num_days();
    if diff == 0 {
        format_chat_time(dt)
    } else if diff == 1 {
        format!("{} {}", store.tr("yesterday"), format_chat_time(dt))
    } else {
        format_local_short_datetime(store.locale.get_untracked(), dt)
    }
}

fn format_audit_summary_copy(store: ClientStore, log: &AuditLogItem, actor_name: &str) -> String {
    let locale = store.locale.get_untracked();
    let when = log
        .created_at_dt
        .map(|dt| format_local_datetime(locale, dt))
        .unwrap_or_else(|| log.timestamp.clone());
    let target = if log.target_type.is_empty() {
        log.target.clone()
    } else {
        format!("{}: {}", log.target_type, log.target_id)
    };
    let meta = if log.meta_json.trim().is_empty() {
        "{}"
    } else {
        log.meta_json.as_str()
    };
    let ip_part = if !log.ip.trim().is_empty() && log.ip.trim() != "-" {
        format!(" | ip={}", log.ip.trim())
    } else {
        String::new()
    };
    format!(
        "[{when}] {actor_name} | {} | {target}{ip_part} | {meta}",
        log.event_code
    )
}

pub(crate) fn filter_audit_logs_local(store: ClientStore) -> Vec<AuditLogItem> {
    let cat = store.audit_category.get_untracked();
    let sys_only = store.audit_system_only.get_untracked();
    let actor = store.audit_actor_filter.get_untracked();
    let tf = store.audit_time_filter.get_untracked();
    let q = store
        .audit_query
        .get_untracked()
        .trim()
        .to_ascii_lowercase();
    let now = Utc::now();
    let cutoff = match tf.as_str() {
        "7d" => Some(now - chrono::Duration::days(7)),
        "30d" => Some(now - chrono::Duration::days(30)),
        "90d" => Some(now - chrono::Duration::days(90)),
        _ => None,
    };
    let actor_uid = Uuid::parse_str(actor.trim()).ok();

    let locale = store.locale.get_untracked();
    store.audit_logs.with_untracked(|logs| {
        logs.iter()
            .filter(|a| {
                let derived_cat = live_api::audit_category_for_action(&a.event_code);
                let cat_ok = cat == "all" || a.category == cat || derived_cat == cat;
                let actor_ok = if sys_only {
                    a.actor_id.is_none() && a.actor.trim().is_empty()
                } else if actor == "all" {
                    true
                } else if let Some(uid) = actor_uid {
                    a.actor_id == Some(uid)
                } else {
                    a.actor == actor
                };
                let time_ok = cutoff.zip(a.created_at_dt).is_none_or(|(m, d)| d >= m);
                let localized_verb = if q.is_empty() {
                    String::new()
                } else {
                    live_api::audit_action_label(locale, &a.event_code)
                };
                let q_ok = q.is_empty()
                    || [
                        a.actor.as_str(),
                        localized_verb.as_str(),
                        a.verb_key.as_str(),
                        a.target.as_str(),
                        a.target_id.as_str(),
                        a.event_code.as_str(),
                        a.ip.as_str(),
                        a.meta_json.as_str(),
                    ]
                    .iter()
                    .any(|s| s.to_ascii_lowercase().contains(&q));
                cat_ok && actor_ok && time_ok && q_ok
            })
            .cloned()
            .collect()
    })
}

fn export_audit_logs_csv_with_target(store: ClientStore, copy_to_clipboard: bool) {
    if store.audit_exporting.get_untracked() {
        return;
    }
    let sgen = current_session_generation();
    let me_id = store.current_user_id.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let still_same_context = move || {
        current_session_generation() == sgen
            && store.current_user_id.get_untracked() == me_id
            && store.active_workspace_id.get_untracked() == ws_id
    };
    store.audit_exporting.set(true);
    live_api::spawn_app(async move {
        let items = match live_api::fetch_filtered_audit_logs_for_export(store).await {
            AuditExportFetchOutcome::Loaded(live_items) => live_items,
            AuditExportFetchOutcome::Offline => {
                if !still_same_context() {
                    store.audit_exporting.set(false);
                    return;
                }
                filter_audit_logs_local(store)
            }
            AuditExportFetchOutcome::Stale => {
                store.audit_exporting.set(false);
                return;
            }
            AuditExportFetchOutcome::Failed(err) => {
                store.audit_exporting.set(false);
                if still_same_context() {
                    live_api_ext::toast_err(store, &err);
                }
                return;
            }
        };
        if !still_same_context() {
            store.audit_exporting.set(false);
            return;
        }
        let count = items.len();
        if count == 0 {
            store.audit_exporting.set(false);
            store.show_toast(store.tr("auditExportEmptyToast"), OpsToastTone::Info);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        let csv = blocking(move || build_audit_logs_csv(&items))
            .await
            .unwrap_or_default();
        #[cfg(target_arch = "wasm32")]
        let Some(csv) = build_audit_logs_csv_cooperative(&items, still_same_context).await else {
            store.audit_exporting.set(false);
            return;
        };
        if !still_same_context() {
            store.audit_exporting.set(false);
            return;
        }
        if copy_to_clipboard {
            let plain_csv = csv.strip_prefix('\u{FEFF}').unwrap_or(&csv).to_string();
            let res = set_clipboard_text(plain_csv).await;
            store.audit_exporting.set(false);
            if !still_same_context() {
                return;
            }
            if matches!(res, ClipboardWrite::Failed) {
                store.show_toast(store.tr("toastCopyFailed"), OpsToastTone::Warning);
            } else {
                let cs = count.to_string();
                store.show_toast(
                    store.tr_args("auditExportedToast", &[("count", &cs)]),
                    OpsToastTone::Success,
                );
            }
        } else {
            let filename = format!(
                "oarchat-audit-logs-{}.csv",
                Local::now().format("%Y%m%d-%H%M%S")
            );
            let saved = live_api_ext::save_downloaded_bytes(
                store,
                filename,
                ws_id,
                "text/csv;charset=utf-8",
                csv.into_bytes(),
            )
            .await;
            store.audit_exporting.set(false);
            if saved && still_same_context() {
                let cs = count.to_string();
                store.show_toast(
                    store.tr_args("auditExportedToast", &[("count", &cs)]),
                    OpsToastTone::Success,
                );
            }
        }
    });
}

pub(crate) fn export_audit_logs_csv_action(store: ClientStore) {
    export_audit_logs_csv_with_target(store, false);
}

fn has_active_filters(store: ClientStore) -> bool {
    store.audit_category.with(|c| c != "all")
        || store.audit_system_only.get()
        || store.audit_actor_filter.with(|a| a != "all")
        || store.audit_time_filter.with(|t| t != "all")
        || store.audit_query.with(|q| !q.trim().is_empty())
}

fn secondary_filter_count(store: ClientStore) -> usize {
    let has_actor = store.audit_system_only.get() || store.audit_actor_filter.with(|a| a != "all");
    let has_range = store.audit_time_filter.with(|t| t != "all");
    usize::from(has_actor) + usize::from(has_range)
}

fn reset_audit_filters(store: ClientStore, committed_query: Signal<String>) {
    batch(|| {
        store.audit_category.set("all".to_string());
        store.audit_actor_filter.set("all".to_string());
        store.audit_system_only.set(false);
        store.audit_time_filter.set("all".to_string());
        store.audit_query.set(String::new());
        committed_query.set(String::new());
    });
    live_api::fetch_audit_logs(store);
}

fn range_label(store: ClientStore, key: &str) -> String {
    store.tr(match key {
        "7d" => "auditRange7d",
        "30d" => "auditRange30d",
        "90d" => "auditRange90d",
        _ => "auditRangeAll",
    })
}

fn actor_filter_display(store: ClientStore) -> String {
    if store.audit_system_only.get() {
        return store.tr("auditActorSystem");
    }
    let val = store.audit_actor_filter.get();
    if val == "all" {
        return store.tr("auditActorAll");
    }
    if let Ok(uid) = Uuid::parse_str(val.trim())
        && let Some(name) = store
            .member_index_memo
            .with(|idx| idx.by_id(uid).map(|m| m.display_name.clone()))
    {
        return name;
    }
    val
}

#[allow(clippy::too_many_arguments)]
fn anchored_filter_menu(
    store: ClientStore,
    anchor: &ElementRef,
    width: f32,
    touch: bool,
    reduce_motion: bool,
    tid: &str,
    close: impl Fn() + Copy + 'static,
    body: View,
) -> Overlay {
    let card = enter_popover(
        view()
            .test_id(tid)
            .w(px(width))
            .p(px(5.0))
            .rounded(px(if touch { R::LG } else { R::MD }))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .flex_col()
            .on_press(|_: &()| {})
            .child(
                scroll()
                    .w_full()
                    .max_h(px(290.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(body),
            ),
        reduce_motion,
    );
    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(4.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            close();
        })
        .child(card)
}

fn dropdown_menu_row(
    id: &str,
    label: String,
    selected: bool,
    touch: bool,
    cb: impl Fn() + 'static,
) -> View {
    let mut row = ui_pressable(id, cb)
        .w_full()
        .min_h(px(if touch { 44.0 } else { 34.0 }))
        .px(px(if touch { 11.0 } else { 9.0 }))
        .py(px(if touch { 8.0 } else { 5.0 }))
        .rounded(px(if touch { R::SM } else { R::XS }))
        .bg(P::transparent())
        .hover(|s| s.bg(P::subtle()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_txt(
                label,
                if touch { 14.0 } else { 13.0 },
                if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                P::ink(),
            )
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
        );
    if selected {
        row = row.child(tide_icon(
            I::Check,
            if touch { 16.0 } else { 14.5 },
            P::ink(),
        ));
    }
    row
}

fn audit_card_shell(narrow: bool) -> View {
    let mut card = view()
        .w_full()
        .rounded(px(if narrow { R::LG } else { R::MD }))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col();
    if narrow {
        card = card.shadow_sm();
    }
    card
}

fn loading_skeleton(narrow: bool) -> View {
    let row = |w1: f32, w2: f32| {
        ui_row(12.0)
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::MD))
                    .bg(P::well()),
            )
            .child(
                ui_col(6.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .w(relative(w1))
                            .h(px(13.0))
                            .rounded(px(R::SM))
                            .bg(P::well()),
                    )
                    .child(
                        view()
                            .w(relative(w2))
                            .h(px(11.0))
                            .rounded(px(R::SM))
                            .bg(P::well()),
                    ),
            )
    };
    skeleton_pulse(
        audit_card_shell(narrow)
            .test_id("audit-loading-skeleton")
            .child(row(0.72, 0.42))
            .child(ui_divider())
            .child(row(0.64, 0.36))
            .child(ui_divider())
            .child(row(0.78, 0.48)),
        false,
    )
}

#[allow(clippy::too_many_arguments)]
fn build_expanded_detail_card(
    store: ClientStore,
    log: &AuditLogItem,
    change_summary: Option<&str>,
    target_subject: Option<&str>,
    summary_copy: String,
    narrow: bool,
    touch: bool,
    vp: ViewportProfile,
) -> View {
    let lid = log.id.clone();
    let target_display = match target_subject {
        Some(subj) if !log.target_id.trim().is_empty() && subj != log.target_id.trim() => {
            format!("{subj} ({})", short_id(&log.target_id))
        }
        Some(subj) => subj.to_string(),
        None if !log.target_type.is_empty() => format!("{} · {}", log.target_type, log.target_id),
        None => log.target.clone(),
    };
    let ip_opt =
        (!log.ip.trim().is_empty() && log.ip.trim() != "-").then(|| log.ip.trim().to_string());

    let mut fields: Vec<(String, String, bool)> = Vec::with_capacity(4);
    if let Some(chg) = change_summary {
        fields.push((store.tr("auditFieldChanges"), chg.to_string(), true));
    }
    fields.push((
        store.tr("auditFieldEventCode"),
        log.event_code.clone(),
        false,
    ));
    if let Some(ip) = ip_opt {
        fields.push((store.tr("auditFieldSourceIp"), ip, false));
    }
    fields.push((store.tr("auditFieldTarget"), target_display, false));

    let build_field_row = |(label, value, emphasize): &(String, String, bool)| {
        let val_el = ui_txt(
            value.clone(),
            12.0,
            if *emphasize {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            P::ink(),
        )
        .tabular_nums()
        .line_height(px(17.0));
        if narrow {
            view()
                .w_full()
                .pb(px(6.0))
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_start()
                .gap(px(8.0))
                .child(
                    tc(label.clone(), 12.0, P::ink3())
                        .flex_shrink_0()
                        .line_height(px(17.0)),
                )
                .child(val_el)
        } else {
            view()
                .w_full()
                .pb(px(6.0))
                .flex_row()
                .items_start()
                .gap(px(8.0))
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(72.0))
                        .child(tc(label.clone(), 12.0, P::ink3()).line_height(px(17.0))),
                )
                .child(val_el.flex_1().min_w(px(0.0)))
        }
    };

    let fields_widget = if narrow || fields.len() <= 2 {
        fields
            .iter()
            .fold(ui_col(0.0).w_full(), |c, f| c.child(build_field_row(f)))
    } else {
        let mut left = ui_col(0.0).flex_1().min_w(px(0.0));
        let mut right = ui_col(0.0).flex_1().min_w(px(0.0));
        for (i, f) in fields.iter().enumerate() {
            if i % 2 == 0 {
                left = left.child(build_field_row(f));
            } else {
                right = right.child(build_field_row(f));
            }
        }
        view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(20.0))
            .child(left)
            .child(right)
    };

    let lid_raw_toggle = lid.clone();
    let lid_raw_toggle_lbl = lid.clone();
    let lid_raw_block = lid.clone();
    let raw_json_text = log.raw_json.clone();

    let raw_toggle = ui_pressable(&format!("audit-raw-toggle-{lid}"), move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        store.audit_raw_json_ids.update(|set| {
            if !set.insert(lid_raw_toggle.clone()) {
                set.remove(&lid_raw_toggle);
            }
        });
    })
    .min_h(px(if touch { 44.0 } else { 28.0 }))
    .px(px(4.0))
    .py(px(4.0))
    .rounded(px(R::XS))
    .hover(|s| s.bg(P::subtle()))
    .child(dynamic(move || {
        let raw_expanded = store
            .audit_raw_json_ids
            .with(|set| set.contains(lid_raw_toggle_lbl.as_str()));
        view()
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tm(
                store.tr(if raw_expanded {
                    "auditHideRawJson"
                } else {
                    "auditViewRawJson"
                }),
                12.0,
                P::ink3(),
            ))
            .child(tide_icon(
                if raw_expanded {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                },
                13.0,
                P::ink3(),
            ))
    }));

    let btn_vp = ViewportProfile {
        is_touch: touch,
        ..vp
    };
    let sum_cp = summary_copy;
    let json_cp = log.raw_json.clone();
    let copy_sum_btn = oarchat_action_button(
        &format!("audit-copy-summary-{lid}"),
        None,
        store.t("auditCopySummary"),
        BVar::Secondary,
        btn_vp,
        true,
        narrow,
        false,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            copy_clip(store, sum_cp.clone(), "copiedLogDetailToast");
        },
    );
    let copy_json_btn = oarchat_action_button(
        &format!("audit-copy-json-{lid}"),
        None,
        store.t("auditCopyJson"),
        BVar::Secondary,
        btn_vp,
        true,
        narrow,
        false,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            copy_clip(store, json_cp.clone(), "auditCopiedJsonToast");
        },
    );

    let raw_json_block = dynamic(move || {
        let raw_expanded = store
            .audit_raw_json_ids
            .with(|set| set.contains(lid_raw_block.as_str()));
        if !raw_expanded {
            return view();
        }
        view()
            .test_id(&format!("audit-raw-json-{lid_raw_block}"))
            .w_full()
            .mt(px(6.0))
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .child(tmono(raw_json_text.clone(), 11.5, P::ink2()).line_height(px(16.5)))
    });

    let mut card = ui_col(0.0)
        .test_id(&format!("audit-detail-{lid}"))
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::canvas())
        .border_1()
        .border_color(P::line())
        .child(fields_widget)
        .child(raw_json_block);

    card = card.child(view().w_full().py(px(8.0)).child(ui_divider()));

    if narrow {
        card = card
            .child(view().w_full().items_start().child(raw_toggle))
            .child(
                ui_row(8.0)
                    .w_full()
                    .pt(px(8.0))
                    .child(view().flex_1().min_w(px(0.0)).child(copy_sum_btn))
                    .child(view().flex_1().min_w(px(0.0)).child(copy_json_btn)),
            );
    } else {
        card = card.child(
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(raw_toggle)
                .child(ui_row(8.0).child(copy_sum_btn).child(copy_json_btn)),
        );
    }
    card
}

#[allow(clippy::too_many_arguments)]
fn build_timeline_row(
    store: ClientStore,
    log: &AuditLogItem,
    channel_names: &HashMap<String, String>,
    today: NaiveDate,
    narrow: bool,
    touch: bool,
    vp: ViewportProfile,
    top_div: bool,
) -> View {
    let lid = log.id.clone();
    let (actor_name, avatar_url, is_system) = resolve_actor_display(store, log);
    let meta = parse_meta(log);
    let target_subject = resolve_target_subject(store, log, &meta, channel_names);
    let change_summary = extract_change_summary(store, log, &meta);
    let tag_label = tag_label_for_action(store, &log.event_code);
    let risk_c = risk_color(risk_for_action(&log.event_code));
    let time_label = format_audit_row_time(store, log, today);
    let summary_copy = format_audit_summary_copy(store, log, &actor_name);
    let verb = live_api::audit_action_label(store.locale.get_untracked(), &log.event_code);

    let av_base = if is_system {
        center_v(
            view()
                .test_id(&format!("audit-system-avatar-{lid}"))
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::FULL))
                .bg(P::well())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(I::Settings, 15.0, P::ink3()))
    } else {
        reactive_avatar(store, &actor_name, avatar_url.as_deref(), 32.0, false, None)
    };
    let dot = view()
        .absolute()
        .right(px(-1.0))
        .bottom(px(-1.0))
        .w(px(10.0))
        .h(px(10.0))
        .rounded(px(R::FULL))
        .bg(risk_c)
        .border_1()
        .border_color(P::surface());
    let avatar = view()
        .relative()
        .flex_shrink_0()
        .w(px(32.0))
        .h(px(32.0))
        .child(av_base)
        .child(dot);

    let body_sz = if narrow { 14.0 } else { 13.5 };
    let mut sentence = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0))
        .child(tsb(actor_name, body_sz, P::ink()).line_height(px(19.5)))
        .child(tc(verb, body_sz, P::ink2()).line_height(px(19.5)));
    if let Some(ref subj) = target_subject {
        sentence = sentence.child(tsb(subj.clone(), body_sz, P::ink()).line_height(px(19.5)));
    }
    if !narrow
        && let Some(ref chg) = change_summary
        && target_subject.as_deref() != Some(chg.as_str())
    {
        sentence = sentence
            .child(tc("\u{00B7}", body_sz, P::ink4()))
            .child(tm(chg.clone(), body_sz, P::ink2()).line_height(px(19.5)));
    }

    let mut text_col = ui_col(3.0).flex_1().min_w(px(0.0)).child(sentence);
    if narrow {
        text_col = text_col.child(
            tc(
                format!("{tag_label} \u{00B7} {time_label}"),
                12.0,
                P::ink3(),
            )
            .tabular_nums()
            .truncate(),
        );
    }

    let lid_chev = lid.clone();
    let chev = dynamic(move || {
        let expanded = store
            .audit_expanded_ids
            .with(|s| s.contains(lid_chev.as_str()));
        tide_icon(
            if expanded {
                I::ChevronUp
            } else {
                I::ChevronDown
            },
            16.0,
            P::ink3(),
        )
    });

    let mut hdr_row = view()
        .w_full()
        .px(px(16.0))
        .py(px(if narrow { 12.0 } else { 11.0 }))
        .flex_row()
        .gap(px(12.0));
    hdr_row = if narrow {
        hdr_row.items_start()
    } else {
        hdr_row.items_center()
    };
    hdr_row = hdr_row
        .child(view().pt(px(if narrow { 1.0 } else { 0.0 })).child(avatar))
        .child(text_col);
    if !narrow {
        let tag_pill = view()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(2.5))
            .rounded(px(R::FULL))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(tm(tag_label, 11.0, P::ink3()).line_height(px(14.0)));
        hdr_row = hdr_row.child(tag_pill).child(
            tc(time_label, 12.0, P::ink3())
                .tabular_nums()
                .flex_shrink_0(),
        );
    }
    hdr_row = hdr_row.child(
        view()
            .flex_shrink_0()
            .pt(px(if narrow { 4.0 } else { 0.0 }))
            .child(chev),
    );

    let lid_toggle = lid.clone();
    let head_btn = with_row_press_feedback_touch(
        ui_pressable(&format!("audit-{lid}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.audit_expanded_ids.update(|set| {
                if !set.insert(lid_toggle.clone()) {
                    set.remove(&lid_toggle);
                    store.audit_raw_json_ids.update(|raw| {
                        raw.remove(&lid_toggle);
                    });
                }
            });
        })
        .w_full(),
        touch,
    )
    .child(hdr_row);

    let mut wrap = ui_col(0.0).w_full();
    if top_div {
        wrap = wrap.child(view().w_full().px(px(16.0)).child(ui_divider()));
    }
    wrap = wrap.child(head_btn);

    let lid_detail = lid;
    let log_owned = log.clone();
    let detail_slot = dynamic(move || {
        let expanded = store
            .audit_expanded_ids
            .with(|s| s.contains(lid_detail.as_str()));
        if !expanded {
            return view();
        }
        let detail = build_expanded_detail_card(
            store,
            &log_owned,
            change_summary.as_deref(),
            target_subject.as_deref(),
            summary_copy.clone(),
            narrow,
            touch,
            vp,
        );
        view()
            .w_full()
            .pl(px(if narrow { 16.0 } else { 60.0 }))
            .pr(px(16.0))
            .pb(px(if narrow { 14.0 } else { 12.0 }))
            .child(detail)
    });
    wrap.child(detail_slot)
}

fn build_search_box(store: ClientStore, committed_query: Signal<String>, touch: bool) -> View {
    let composing = signal(false);
    let search_seq = signal(0u64);
    let flush_fetch = move || {
        search_seq.set(search_seq.get_untracked().wrapping_add(1));
        live_api::fetch_audit_logs(store);
    };
    let schedule_debounced_fetch = move || {
        let seq = search_seq.get_untracked().wrapping_add(1);
        search_seq.set(seq);
        if !store.is_live_connected_untracked() {
            return;
        }
        live_api::spawn_app(async move {
            timer(Duration::from_millis(280)).await;
            if search_seq.try_get() == Some(seq) {
                live_api::fetch_audit_logs(store);
            }
        });
    };
    let inp = input()
        .test_id("audit-search-input")
        .flex_1()
        .min_w(px(0.0))
        .value(move || store.audit_query.get())
        .placeholder(store.tr("auditSearchHint"))
        .text_size(px(if touch { 14.0 } else { 13.0 }))
        .text_color(P::ink())
        .on_composition_change(move |c: &Composition| {
            composing.set(c.composing);
            if !c.composing {
                let q = store.audit_query.get_untracked();
                committed_query.set(q);
                flush_fetch();
            }
        })
        .on_change(move |v: &str| {
            store.audit_query.set(v.to_string());
            if !composing.get_untracked() {
                committed_query.set(v.to_string());
                schedule_debounced_fetch();
            }
        })
        .on_key_down(move |ev: &KeyEvent| {
            if (ev.key == "Enter" || ev.key == "Return") && !composing.get_untracked() {
                committed_query.set(store.audit_query.get_untracked());
                flush_fetch();
            }
        });

    let clear_btn = dynamic(move || {
        if store.audit_query.with(String::is_empty) {
            return view();
        }
        let sz = if touch { 44.0 } else { 28.0 };
        center_v(
            ui_pressable("audit-search-clear", move || {
                store.audit_query.set(String::new());
                committed_query.set(String::new());
                flush_fetch();
            })
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(R::SM))
            .hover(|s| s.bg(P::subtle())),
        )
        .tooltip(oarchat_tooltip(store.t("freeCopyClear")))
        .child(tide_icon(I::Close, 14.0, P::ink3()))
    });

    ui_row(if touch { 8.0 } else { 6.0 })
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(if touch { 44.0 } else { 36.0 }))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(if touch { R::MD } else { R::SM }))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .focus_within(|s| s.border_color(P::accent()))
        .child(view().flex_shrink_0().child(tide_icon(
            I::Search,
            if touch { 16.0 } else { 14.5 },
            P::ink3(),
        )))
        .child(inp)
        .child(clear_btn)
}

pub(crate) fn desktop_audit_header_actions(store: ClientStore, vp: ViewportProfile) -> View {
    if !store.is_workspace_admin_or_owner() {
        return view();
    }
    let btn_vp = ViewportProfile {
        is_touch: false,
        ..vp
    };
    let refresh_btn = dynamic(move || {
        let loading = store.audit_loading.get();
        if loading {
            center_v(
                view()
                    .test_id("audit-refresh-btn")
                    .role(AccessibilityRole::Button)
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::SM))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .opacity(0.5),
            )
            .child(tide_icon(I::RefreshCw, 15.0, P::ink3()))
        } else {
            center_v(
                ui_pressable("audit-refresh-btn", move || {
                    live_api::fetch_audit_logs(store);
                })
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
                .active(|s| s.opacity(1.0).bg(icon_btn_press_wash())),
            )
            .tooltip(oarchat_tooltip(store.t("settingsBillingRefresh")))
            .child(tide_icon(I::RefreshCw, 15.0, P::ink2()))
        }
    });

    let export_btn = dynamic(move || {
        let exporting = store.audit_exporting.get();
        oarchat_action_button(
            "audit-export-csv",
            Some(I::Download),
            store.t("auditExportCsv"),
            BVar::Secondary,
            btn_vp,
            !exporting,
            false,
            false,
            move || export_audit_logs_csv_action(store),
        )
    });
    let more_open = signal(false);
    let more_ref = element_ref();
    let more_pop_ref = more_ref;
    let more_pop = when(
        move || more_open.get(),
        move || {
            let col = ui_col(2.0)
                .w_full()
                .child(dropdown_menu_row(
                    "audit-export-download-csv",
                    store.tr("auditExportDownloadCsv"),
                    false,
                    false,
                    move || {
                        more_open.set(false);
                        export_audit_logs_csv_action(store);
                    },
                ))
                .child(dropdown_menu_row(
                    "audit-export-download-jsonl",
                    store.tr("auditExportDownloadJsonl"),
                    false,
                    false,
                    move || {
                        more_open.set(false);
                        live_api_ext::download_audit_logs_file(store, "jsonl");
                    },
                ))
                .child(ui_divider())
                .child(dropdown_menu_row(
                    "audit-export-copy-csv",
                    store.tr("auditExportCopyCsv"),
                    false,
                    false,
                    move || {
                        more_open.set(false);
                        export_audit_logs_csv_with_target(store, true);
                    },
                ));
            anchored_filter_menu(
                store,
                &more_pop_ref,
                220.0,
                false,
                vp.reduce_motion,
                "audit-export-menu",
                move || more_open.set(false),
                col,
            )
        },
    );
    let more_btn = center_v(
        ui_pressable("audit-export-more", move || {
            if !store.audit_exporting.get_untracked() {
                more_open.set(!more_open.get_untracked());
            }
        })
        .element_ref(&more_ref)
        .w(px(32.0))
        .h(px(32.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
        .active(|s| s.opacity(1.0).bg(icon_btn_press_wash())),
    )
    .tooltip(oarchat_tooltip(store.t("auditExportMenuBtn")))
    .child(tide_icon(I::ChevronDown, 14.0, P::ink2()))
    .child(more_pop);
    ui_row(8.0)
        .child(refresh_btn)
        .child(export_btn)
        .child(more_btn)
}

pub(crate) fn mobile_audit_export_header_btn(store: ClientStore) -> View {
    if !store.is_workspace_admin_or_owner() {
        return view();
    }
    let exporting = store.audit_exporting.get();
    let ring = center_v(
        view()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(R::FULL))
            .bg(P::surface())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(
        I::Download,
        16.0,
        if exporting { P::ink3() } else { P::ink2() },
    ));
    let btn = if exporting {
        view()
            .test_id("settings-narrow-audit-export")
            .role(AccessibilityRole::Button)
            .opacity(0.5)
    } else {
        with_icon_btn_feedback_store(
            ui_pressable("settings-narrow-audit-export", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                export_audit_logs_csv_action(store);
            }),
            store,
        )
    };
    center_v(
        btn.flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::FULL))
            .tooltip(oarchat_tooltip(store.t("auditExportCsv"))),
    )
    .child(ring)
}

pub(crate) fn overlay_audit_filter_sheet(store: ClientStore, vp: ViewportProfile) -> View {
    let draft_actor: Signal<String> = signal(store.audit_actor_filter.get_untracked());
    let draft_sys: Signal<bool> = signal(store.audit_system_only.get_untracked());
    let draft_range: Signal<String> = signal(store.audit_time_filter.get_untracked());

    let close = move || store.overlay.set(None);
    let members = store.members.get_untracked();
    let btn_vp = ViewportProfile {
        is_touch: true,
        ..vp
    };

    let grabber = view()
        .w_full()
        .pt(px(10.0))
        .pb(px(4.0))
        .items_center()
        .justify_center()
        .child(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::line_strong()),
        );

    let reset_btn = dynamic(move || {
        let dirty =
            draft_sys.get() || draft_actor.with(|a| a != "all") || draft_range.with(|r| r != "all");
        if !dirty {
            return view();
        }
        oarchat_action_button(
            "audit-sheet-reset",
            None,
            store.t("auditResetFilters"),
            BVar::Ghost,
            btn_vp,
            true,
            false,
            false,
            move || {
                batch(|| {
                    draft_actor.set("all".to_string());
                    draft_sys.set(false);
                    draft_range.set("all".to_string());
                });
            },
        )
    });

    let hdr = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(tsb(store.tr("auditFilterButton"), 16.0, P::ink()))
        .child(reset_btn);

    let ranges = [
        ("all", "auditRangeAll"),
        ("7d", "auditRange7d"),
        ("30d", "auditRange30d"),
        ("90d", "auditRange90d"),
    ];
    let range_chips = dynamic(move || {
        let cur = draft_range.get();
        let mut wrap = view().w_full().flex_row().flex_wrap().gap(px(8.0));
        for (val, lk) in ranges {
            let active = cur == val;
            let pill_vis = center_v(
                view()
                    .min_h(px(30.0))
                    .px(px(13.0))
                    .py(px(5.0))
                    .rounded(px(R::FULL))
                    .bg(if active {
                        P::accent_soft()
                    } else {
                        P::surface()
                    })
                    .border_1()
                    .border_color(if active {
                        P::accent_border()
                    } else {
                        P::line()
                    }),
            )
            .child(
                ui_txt(
                    store.tr(lk),
                    13.0,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::accent() } else { P::ink2() },
                )
                .truncate(),
            );
            let pill = center_v(
                ui_pressable(&format!("audit-sheet-range-{val}"), move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    draft_range.set(val.to_string());
                })
                .min_h(px(44.0))
                .rounded(px(R::FULL)),
            )
            .child(pill_vis);
            wrap = wrap.child(pill);
        }
        wrap
    });

    let actor_list = dynamic(move || {
        let cur_sys = draft_sys.get();
        let cur_act = draft_actor.get();

        let make_row = |id: &str,
                        label: String,
                        av: Option<(String, Option<String>)>,
                        selected: bool,
                        cb: Box<dyn Fn()>| {
            let mut left = ui_row(10.0).flex_1().min_w(px(0.0));
            if let Some((nm, av_u)) = av {
                left = left.child(reactive_avatar(
                    store,
                    &nm,
                    av_u.as_deref(),
                    24.0,
                    false,
                    None,
                ));
            }
            left = left.child(
                ui_txt(
                    label,
                    14.0,
                    if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    if selected { P::accent() } else { P::ink() },
                )
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
            );
            let row_base = ui_pressable(id, move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                cb();
            })
            .w_full()
            .min_h(px(48.0))
            .px(px(14.0))
            .py(px(10.0))
            .bg(if selected {
                P::accent_soft()
            } else {
                P::transparent()
            });
            let mut row = with_sheet_row_feedback(row_base, vp.is_touch, selected, false)
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(left);
            if selected {
                row = row.child(tide_icon(I::Check, 16.0, P::accent()));
            }
            row
        };

        let mut col = ui_col(0.0)
            .w_full()
            .child(make_row(
                "audit-sheet-actor-all",
                store.tr("auditActorAll"),
                None,
                !cur_sys && cur_act == "all",
                Box::new(move || {
                    draft_sys.set(false);
                    draft_actor.set("all".to_string());
                }),
            ))
            .child(ui_divider())
            .child(make_row(
                "audit-sheet-actor-system",
                store.tr("auditActorSystem"),
                None,
                cur_sys,
                Box::new(move || {
                    draft_sys.set(true);
                    draft_actor.set("all".to_string());
                }),
            ));

        for m in &members {
            let uid_str = m.id.to_string();
            let sel = !cur_sys && cur_act == uid_str;
            let uid_set = uid_str.clone();
            col = col.child(ui_divider()).child(make_row(
                &format!("audit-sheet-actor-{}", m.id),
                m.display_name.clone(),
                Some((m.display_name.clone(), m.avatar_url.clone())),
                sel,
                Box::new(move || {
                    draft_sys.set(false);
                    draft_actor.set(uid_set.clone());
                }),
            ));
        }

        scroll()
            .w_full()
            .max_h(px(220.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .child(col)
    });

    let apply_btn = oarchat_action_button(
        "audit-sheet-apply",
        None,
        store.t("auditApply"),
        BVar::Primary,
        btn_vp,
        true,
        true,
        false,
        move || {
            batch(|| {
                let sys = draft_sys.get_untracked();
                store.audit_system_only.set(sys);
                store.audit_actor_filter.set(if sys {
                    "all".to_string()
                } else {
                    draft_actor.get_untracked()
                });
                store.audit_time_filter.set(draft_range.get_untracked());
                store.overlay.set(None);
            });
            live_api::fetch_audit_logs(store);
        },
    );

    let sheet_scroll_body = scroll()
        .w_full()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .child(
            ui_col(12.0)
                .w_full()
                .child(
                    ui_col(8.0)
                        .w_full()
                        .child(tsb(store.tr("auditWhen"), 12.0, P::ink3()))
                        .child(range_chips),
                )
                .child(
                    ui_col(8.0)
                        .w_full()
                        .child(tsb(store.tr("auditActor"), 12.0, P::ink3()))
                        .child(actor_list),
                ),
        );

    let sheet = ui_col(12.0)
        .test_id("audit-mobile-filter-sheet")
        .w_full()
        .max_w(px(460.0))
        .max_h(nsh_core::geometry::relative(0.88))
        .overflow_hidden()
        .rounded_t(px(R::LG))
        .bg(P::menu_surface())
        .border_t_1()
        .border_color(P::line())
        .px(px(16.0))
        .pb(move || {
            let sb = if keyboard_height().0 > 0.5 {
                0.0
            } else {
                store.viewport_chrome_memo.get().safe_bottom
            };
            px(16.0 + sb)
        })
        .on_press(|_: &()| {})
        .child(grabber)
        .child(hdr)
        .child(sheet_scroll_body)
        .child(view().w_full().flex_shrink_0().pt(px(4.0)).child(apply_btn));

    let rm = store.viewport.get_untracked().reduce_motion;
    let scrim = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        rm,
    );
    view()
        .test_id("audit-mobile-filter-sheet-backdrop")
        .absolute()
        .inset_0()
        .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(0.0)))
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .justify_end()
        .items_center()
        .on_press(move |_: &()| close())
        .child(scrim)
        .child(enter_modal_sheet(sheet.relative(), rm))
}

pub(crate) fn audit_section(store: ClientStore) -> View {
    let open_menu: Signal<Option<&'static str>> = signal(None);
    let committed_query = signal(store.audit_query.get_untracked());
    // Desktop view mode: 0 = grouped Timeline (default), 1 = virtualized DataTable.
    let view_mode: Signal<u8> = signal(0);
    let table_sort: Signal<Option<nsh_base::DataTableSort>> = signal(None);
    let selected_table_id: Signal<Option<String>> = signal(None);
    effect(move || {
        if store.audit_query.with(String::is_empty)
            && !committed_query.with_untracked(String::is_empty)
        {
            committed_query.set(String::new());
        }
    });

    let layout_key = computed(move || {
        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let loc = store.locale.get();
        (
            vp.width < 840.0 || vf.is_compact_shell,
            vf.is_touch || vp.width < 840.0 || vf.is_compact_shell,
            vf.text_scale_pct,
            loc,
        )
    });

    view()
        .test_id("audit-section-root")
        .w_full()
        .child(dynamic(move || {
            let (narrow, touch, _, _) = layout_key.get();
            let vp = store.viewport.get_untracked();

            // 1. Category Pills (exact 5 Flutter & Backend categories)
            let cats_bar = dynamic(move || {
                let cur_cat = store.audit_category.get();
                let categories = [
                    ("all", "auditCategoryAll"),
                    ("members", "auditCategoryMembers"),
                    ("channels", "auditCategoryChannels"),
                    ("messages_files", "auditCategoryMessagesFiles"),
                    ("integrations", "auditCategoryIntegrations"),
                ];
                let mut row = view().flex_row().gap(px(8.0));
                if !narrow {
                    row = row.flex_wrap();
                }
                for (key, lk) in categories {
                    let active = cur_cat == key;
                    let pill_vis = center_v(
                        view()
                            .min_h(px(30.0))
                            .px(px(if touch { 13.0 } else { 11.0 }))
                            .py(px(5.0))
                            .rounded(px(R::FULL))
                            .bg(if active {
                                P::accent_soft()
                            } else {
                                P::surface()
                            })
                            .border_1()
                            .border_color(if active {
                                P::accent_border()
                            } else {
                                P::line()
                            }),
                    )
                    .child(
                        ui_txt(
                            store.tr(lk),
                            if touch { 13.0 } else { 12.0 },
                            if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if active { P::accent() } else { P::ink2() },
                        )
                        .truncate(),
                    );
                    let btn = center_v(
                        ui_pressable(&format!("audit-cat-{key}"), move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            if store.audit_category.get_untracked() != key {
                                store.audit_category.set(key.to_string());
                                live_api::fetch_audit_logs(store);
                            }
                        })
                        .flex_shrink_0()
                        .min_h(px(if touch { 44.0 } else { 30.0 }))
                        .rounded(px(R::FULL)),
                    )
                    .child(pill_vis);
                    row = row.child(btn);
                }
                if narrow {
                    view().w_full().child(
                        scroll()
                            .horizontal()
                            .bounces(false)
                            .oarchat_horizontal_scroll()
                            .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                            .child(row),
                    )
                } else {
                    row.w_full()
                }
            });

            // 2. Search + Secondary Filters Row (search input NEVER remounts)
            let search_box = build_search_box(store, committed_query, touch);
            let filters_trailing = if narrow {
                dynamic(move || {
                    let cnt = secondary_filter_count(store);
                    let active = cnt > 0;
                    let lbl = if active {
                        format!("{} \u{00B7} {cnt}", store.tr("auditFilterButton"))
                    } else {
                        store.tr("auditFilterButton")
                    };
                    let pill = ui_row(4.0)
                        .h(px(36.0))
                        .px(px(12.0))
                        .rounded(px(R::FULL))
                        .bg(if active {
                            P::accent_soft()
                        } else {
                            P::surface()
                        })
                        .border_1()
                        .border_color(if active {
                            P::accent_border()
                        } else {
                            P::line()
                        })
                        .child(
                            ui_txt(
                                lbl,
                                13.0,
                                if active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if active { P::accent() } else { P::ink2() },
                            )
                            .tabular_nums()
                            .truncate(),
                        )
                        .child(tide_icon(
                            I::ChevronDown,
                            14.0,
                            if active { P::accent() } else { P::ink3() },
                        ));
                    center_v(
                        ui_pressable("audit-mobile-filter-btn", move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            store.overlay.set(Some(Ov::AuditFilterSheet));
                        })
                        .flex_shrink_0()
                        .min_w(px(44.0))
                        .min_h(px(44.0))
                        .rounded(px(R::FULL)),
                    )
                    .child(pill)
                })
            } else {
                let actor_active = computed(move || {
                    store.audit_system_only.get() || store.audit_actor_filter.with(|a| a != "all")
                });
                let range_active = computed(move || store.audit_time_filter.with(|t| t != "all"));
                let actor_ref = element_ref();
                let actor_pop = when(
                    move || open_menu.get() == Some("actor"),
                    move || {
                        let close = move || {
                            if open_menu.get_untracked() == Some("actor") {
                                open_menu.set(None);
                            }
                        };
                        let cur_sys = store.audit_system_only.get_untracked();
                        let cur_act = store.audit_actor_filter.get_untracked();
                        let mut col = ui_col(2.0)
                            .w_full()
                            .child(dropdown_menu_row(
                                "audit-actor-opt-all",
                                store.tr("auditActorAll"),
                                !cur_sys && cur_act == "all",
                                false,
                                move || {
                                    close();
                                    batch(|| {
                                        store.audit_system_only.set(false);
                                        store.audit_actor_filter.set("all".to_string());
                                    });
                                    live_api::fetch_audit_logs(store);
                                },
                            ))
                            .child(dropdown_menu_row(
                                "audit-actor-opt-system",
                                store.tr("auditActorSystem"),
                                cur_sys,
                                false,
                                move || {
                                    close();
                                    batch(|| {
                                        store.audit_system_only.set(true);
                                        store.audit_actor_filter.set("all".to_string());
                                    });
                                    live_api::fetch_audit_logs(store);
                                },
                            ));
                        let members = store.members.get_untracked();
                        for m in members {
                            let uid_s = m.id.to_string();
                            let sel = !cur_sys && cur_act == uid_s;
                            let uid_pick = uid_s.clone();
                            col = col.child(dropdown_menu_row(
                                &format!("audit-actor-opt-{}", m.id),
                                m.display_name,
                                sel,
                                false,
                                move || {
                                    close();
                                    batch(|| {
                                        store.audit_system_only.set(false);
                                        store.audit_actor_filter.set(uid_pick.clone());
                                    });
                                    live_api::fetch_audit_logs(store);
                                },
                            ));
                        }
                        anchored_filter_menu(
                            store,
                            &actor_ref,
                            200.0,
                            false,
                            vp.reduce_motion,
                            "audit-actor-menu",
                            close,
                            col,
                        )
                    },
                );
                let actor_btn = ui_pressable("audit-actor-filter", move || {
                    open_menu.set(if open_menu.get_untracked() == Some("actor") {
                        None
                    } else {
                        Some("actor")
                    });
                })
                .element_ref(&actor_ref)
                .flex_shrink_0()
                .h(px(36.0))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(move || {
                    if actor_active.get() {
                        P::accent_soft()
                    } else {
                        P::surface()
                    }
                })
                .border_1()
                .border_color(move || {
                    if actor_active.get() {
                        P::accent_border()
                    } else {
                        P::line()
                    }
                })
                .hover(|s| s.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .max_w(px(136.0))
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let act = actor_active.get();
                            let actor_lbl = store.tr_args(
                                "auditActorFilterLabel",
                                &[("value", &actor_filter_display(store))],
                            );
                            ui_txt(
                                actor_lbl,
                                12.5,
                                if act {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if act { P::accent() } else { P::ink2() },
                            )
                            .truncate()
                        })),
                )
                .child(dynamic(move || {
                    tide_icon(
                        I::ChevronDown,
                        14.0,
                        if actor_active.get() {
                            P::accent()
                        } else {
                            P::ink3()
                        },
                    )
                }))
                .child(actor_pop);

                let range_ref = element_ref();
                let range_pop = when(
                    move || open_menu.get() == Some("time"),
                    move || {
                        let close = move || {
                            if open_menu.get_untracked() == Some("time") {
                                open_menu.set(None);
                            }
                        };
                        let cur = store.audit_time_filter.get_untracked();
                        let opts = [
                            ("all", "auditRangeAll"),
                            ("7d", "auditRange7d"),
                            ("30d", "auditRange30d"),
                            ("90d", "auditRange90d"),
                        ];
                        let col = opts.into_iter().fold(ui_col(2.0).w_full(), |c, (v, k)| {
                            c.child(dropdown_menu_row(
                                &format!("audit-time-opt-{v}"),
                                store.tr(k),
                                cur == v,
                                false,
                                move || {
                                    close();
                                    store.audit_time_filter.set(v.to_string());
                                    live_api::fetch_audit_logs(store);
                                },
                            ))
                        });
                        anchored_filter_menu(
                            store,
                            &range_ref,
                            172.0,
                            false,
                            vp.reduce_motion,
                            "audit-time-menu",
                            close,
                            col,
                        )
                    },
                );
                let range_btn = ui_pressable("audit-time-filter", move || {
                    open_menu.set(if open_menu.get_untracked() == Some("time") {
                        None
                    } else {
                        Some("time")
                    });
                })
                .element_ref(&range_ref)
                .flex_shrink_0()
                .h(px(36.0))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(move || {
                    if range_active.get() {
                        P::accent_soft()
                    } else {
                        P::surface()
                    }
                })
                .border_1()
                .border_color(move || {
                    if range_active.get() {
                        P::accent_border()
                    } else {
                        P::line()
                    }
                })
                .hover(|s| s.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(
                    view()
                        .max_w(px(136.0))
                        .overflow_hidden()
                        .child(dynamic(move || {
                            let act = range_active.get();
                            let cur_tf = store.audit_time_filter.get();
                            let range_lbl = store.tr_args(
                                "auditTimeFilterLabel",
                                &[("value", &range_label(store, &cur_tf))],
                            );
                            ui_txt(
                                range_lbl,
                                12.5,
                                if act {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if act { P::accent() } else { P::ink2() },
                            )
                            .truncate()
                        })),
                )
                .child(dynamic(move || {
                    tide_icon(
                        I::ChevronDown,
                        14.0,
                        if range_active.get() {
                            P::accent()
                        } else {
                            P::ink3()
                        },
                    )
                }))
                .child(range_pop);

                let reset_slot = when(
                    move || has_active_filters(store),
                    move || {
                        oarchat_action_button(
                            "audit-reset-filters",
                            None,
                            store.t("auditResetFilters"),
                            BVar::Ghost,
                            ViewportProfile {
                                is_touch: false,
                                ..vp
                            },
                            true,
                            false,
                            false,
                            move || reset_audit_filters(store, committed_query),
                        )
                    },
                );
                let view_toggle = {
                    let mk_tab = |tid: &'static str, mode: u8, icon: I, lbl_key: &'static str| {
                        ui_pressable(tid, move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            view_mode.set(mode);
                        })
                        .h(px(30.0))
                        .px(px(9.0))
                        .rounded(px(R::XS))
                        .flex_row()
                        .items_center()
                        .gap(px(5.0))
                        .bg(move || {
                            if view_mode.get() == mode {
                                P::surface()
                            } else {
                                P::transparent()
                            }
                        })
                        .border_1()
                        .border_color(move || {
                            if view_mode.get() == mode {
                                P::line()
                            } else {
                                P::transparent()
                            }
                        })
                        .child(dynamic(move || {
                            tide_icon(
                                icon,
                                13.0,
                                if view_mode.get() == mode {
                                    P::ink()
                                } else {
                                    P::ink3()
                                },
                            )
                        }))
                        .child(dynamic(move || {
                            let act = view_mode.get() == mode;
                            ui_txt(
                                store.tr(lbl_key),
                                12.0,
                                if act {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if act { P::ink() } else { P::ink3() },
                            )
                        }))
                    };
                    ui_row(2.0)
                        .test_id("audit-view-toggle")
                        .flex_shrink_0()
                        .h(px(36.0))
                        .p(px(2.0))
                        .rounded(px(R::SM))
                        .bg(P::paper2())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .child(mk_tab(
                            "audit-view-timeline",
                            0,
                            I::Clock,
                            "auditViewTimeline",
                        ))
                        .child(mk_tab("audit-view-table", 1, I::Table, "auditViewTable"))
                };
                ui_row(8.0)
                    .flex_shrink_0()
                    .child(actor_btn)
                    .child(range_btn)
                    .child(view_toggle)
                    .child(reset_slot)
                    .into_element()
            };

            let filter_controls = ui_row(8.0)
                .w_full()
                .child(search_box)
                .child(filters_trailing);

            // 3. Inline progress bar + Timeline body + Conditional Load More
            let timeline = dynamic(move || {
                let _loc = store.locale.get();
                let _q = committed_query.get();
                let _cat = store.audit_category.get();
                let _act = store.audit_actor_filter.get();
                let _sys = store.audit_system_only.get();
                let _tf = store.audit_time_filter.get();
                let loading = store.audit_loading.get();
                let load_err = store.audit_load_error.get();
                let has_more = store.audit_has_more.get();
                let _logs_watch = store.audit_logs.get();

                let filtered = filter_audit_logs_local(store);
                let any_filters = has_active_filters(store);

                let mut body = ui_col(12.0).w_full();
                if loading && !filtered.is_empty() {
                    body = body.child(
                        view()
                            .test_id("audit-inline-loading")
                            .w_full()
                            .h(px(2.0))
                            .rounded(px(R::FULL))
                            .bg(P::well())
                            .overflow_hidden()
                            .child(view().h_full().w(relative(0.45)).bg(P::accent())),
                    );
                }

                if loading && filtered.is_empty() {
                    return body.child(loading_skeleton(narrow));
                }

                if let Some(ref err_msg) = load_err {
                    let display_err = if err_msg.trim().is_empty() {
                        store.tr("errNetwork")
                    } else {
                        err_msg.clone()
                    };
                    let retry_vp = ViewportProfile {
                        is_touch: touch,
                        ..vp
                    };
                    if filtered.is_empty() {
                        let err_col = ui_col(8.0)
                            .test_id("audit-error-state")
                            .w_full()
                            .px(px(20.0))
                            .py(px(28.0))
                            .items_center()
                            .child(tide_icon(I::AlertCircle, 24.0, P::red_text()))
                            .child(
                                tc(display_err, 13.5, P::ink2())
                                    .text_center()
                                    .line_height(px(20.0)),
                            )
                            .child(view().pt(px(4.0)).child(oarchat_action_button(
                                "audit-error-retry-btn",
                                Some(I::RefreshCw),
                                store.t("settingsBillingRetry"),
                                BVar::Secondary,
                                retry_vp,
                                true,
                                false,
                                false,
                                move || live_api::fetch_audit_logs(store),
                            )));
                        return body.child(audit_card_shell(narrow).child(err_col));
                    }
                    let err_banner = ui_row(10.0)
                        .test_id("audit-inline-error")
                        .w_full()
                        .flex_wrap()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(R::MD))
                        .bg(P::red_soft())
                        .border_1()
                        .border_color(P::danger_border())
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(140.0))
                                .child(view().flex_shrink_0().child(tide_icon(
                                    I::AlertCircle,
                                    15.0,
                                    P::red_text(),
                                )))
                                .child(
                                    tc(display_err, 12.5, P::red_text())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .line_height(px(18.0)),
                                ),
                        )
                        .child(oarchat_action_button(
                            "audit-error-retry-btn",
                            Some(I::RefreshCw),
                            store.t("settingsBillingRetry"),
                            BVar::Secondary,
                            retry_vp,
                            true,
                            false,
                            false,
                            move || live_api::fetch_audit_logs(store),
                        ));
                    body = body.child(err_banner);
                }

                if filtered.is_empty() {
                    let mut empty_col = ui_col(8.0)
                        .test_id("audit-empty-state")
                        .w_full()
                        .px(px(20.0))
                        .py(px(28.0))
                        .items_center()
                        .child(tide_icon(I::Shield, 24.0, P::ink4()))
                        .child(
                            tc(
                                store.tr(if any_filters {
                                    "auditEmptyFiltered"
                                } else {
                                    "auditEmpty"
                                }),
                                13.5,
                                P::ink3(),
                            )
                            .line_height(px(20.0)),
                        );
                    if any_filters {
                        empty_col =
                            empty_col.child(view().pt(px(4.0)).child(oarchat_action_button(
                                "audit-empty-reset-btn",
                                None,
                                store.t("auditResetFilters"),
                                BVar::Secondary,
                                ViewportProfile {
                                    is_touch: touch,
                                    ..vp
                                },
                                true,
                                false,
                                false,
                                move || reset_audit_filters(store, committed_query),
                            )));
                    }
                    return body.child(audit_card_shell(narrow).child(empty_col));
                }

                let channel_names: HashMap<String, String> = store.channels.with_untracked(|chs| {
                    chs.iter()
                        .map(|c| (c.id.to_string(), c.name.clone()))
                        .collect()
                });
                let today = Local::now().date_naive();

                if !narrow && view_mode.get() == 1 {
                    let cur_sort = table_sort.get();
                    let locale = store.locale.get_untracked();
                    let mut prepared: Vec<_> = filtered
                        .into_iter()
                        .map(|item| {
                            let (actor_name, _, _) = resolve_actor_display(store, &item);
                            let action_label =
                                live_api::audit_action_label(locale, &item.event_code);
                            let meta = parse_meta(&item);
                            let target_subject =
                                resolve_target_subject(store, &item, &meta, &channel_names);
                            let change_summary = extract_change_summary(store, &item, &meta);
                            let target_text = match (target_subject, change_summary) {
                                (Some(t), Some(c)) if t != c => format!("{t} \u{00B7} {c}"),
                                (Some(t), _) => t,
                                (None, Some(c)) => c,
                                (None, None) => item.target.clone(),
                            };
                            let time_text = format_audit_row_time(store, &item, today);
                            let risk = risk_for_action(&item.event_code);
                            let tag_label = tag_label_for_action(store, &item.event_code);
                            let actor_sort = actor_name.to_lowercase();
                            let action_sort = action_label.to_lowercase();
                            (
                                item,
                                time_text,
                                actor_name,
                                actor_sort,
                                action_label,
                                action_sort,
                                target_text,
                                risk,
                                tag_label,
                            )
                        })
                        .collect();
                    if let Some(ref s) = cur_sort {
                        let desc =
                            matches!(s.direction, nsh_base::DataTableSortDirection::Descending);
                        prepared.sort_by(|a, b| {
                            let ord = match s.key.as_str() {
                                "actor" => {
                                    a.3.cmp(&b.3)
                                        .then_with(|| a.2.cmp(&b.2))
                                        .then_with(|| b.0.created_at_dt.cmp(&a.0.created_at_dt))
                                }
                                "action" => {
                                    a.5.cmp(&b.5)
                                        .then_with(|| a.4.cmp(&b.4))
                                        .then_with(|| b.0.created_at_dt.cmp(&a.0.created_at_dt))
                                }
                                "ip" => {
                                    a.0.ip
                                        .cmp(&b.0.ip)
                                        .then_with(|| b.0.created_at_dt.cmp(&a.0.created_at_dt))
                                }
                                _ => a.0.created_at_dt.cmp(&b.0.created_at_dt),
                            };
                            if desc { ord.reverse() } else { ord }
                        });
                    }
                    let row_count = prepared.len();
                    let mut rows = Vec::with_capacity(row_count);
                    let mut times = Vec::with_capacity(row_count);
                    let mut actors = Vec::with_capacity(row_count);
                    let mut actions = Vec::with_capacity(row_count);
                    let mut targets = Vec::with_capacity(row_count);
                    let mut ips = Vec::with_capacity(row_count);
                    let mut row_risks = Vec::with_capacity(row_count);
                    let mut row_tags = Vec::with_capacity(row_count);
                    for (
                        item,
                        time_text,
                        actor_name,
                        _,
                        action_label,
                        _,
                        target_text,
                        risk,
                        tag_label,
                    ) in prepared
                    {
                        times.push(time_text);
                        actors.push(actor_name);
                        actions.push(action_label);
                        targets.push(target_text);
                        ips.push(item.ip.clone());
                        row_risks.push(risk);
                        row_tags.push(tag_label);
                        rows.push(item);
                    }
                    let rows_data = nsh_base::DataTableRows::new(row_count)
                        .texts("time", times)
                        .texts("actor", actors)
                        .texts("action", actions)
                        .texts("target", targets)
                        .texts("ip", ips);

                    let risks_rc = std::rc::Rc::new(row_risks);
                    let tags_rc = std::rc::Rc::new(row_tags);
                    let action_renderer =
                        nsh_core::element::Renderer::new(move |cell: &nsh_base::DataTableCell| {
                            let idx = cell.row as usize;
                            let r_col = risks_rc
                                .get(idx)
                                .copied()
                                .map(risk_color)
                                .unwrap_or_else(P::ink4);
                            let tag_lbl = tags_rc.get(idx).cloned().unwrap_or_default();
                            ui_row(6.0)
                                .w_full()
                                .h_full()
                                .px(px(10.0))
                                .items_center()
                                .overflow_hidden()
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded(px(R::FULL))
                                        .bg(r_col),
                                )
                                .child(
                                    view()
                                        .flex_shrink_0()
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(R::FULL))
                                        .bg(P::subtle())
                                        .border_1()
                                        .border_color(P::line())
                                        .child(tm(tag_lbl, 10.5, P::ink3())),
                                )
                                .child(tc(cell.text.clone(), 12.5, P::ink()).truncate())
                        });

                    let mut col_time = nsh_base::DataTableColumn::default();
                    col_time.key = SharedString::from("time");
                    col_time.title = Some(SharedString::from(store.tr("auditColTime")));
                    col_time.width = Some(px(148.0));
                    col_time.min_width = Some(px(110.0));
                    col_time.sortable = true;

                    let mut col_actor = nsh_base::DataTableColumn::default();
                    col_actor.key = SharedString::from("actor");
                    col_actor.title = Some(SharedString::from(store.tr("auditColActor")));
                    col_actor.width = Some(px(152.0));
                    col_actor.min_width = Some(px(110.0));
                    col_actor.sortable = true;

                    let mut col_action = nsh_base::DataTableColumn::default();
                    col_action.key = SharedString::from("action");
                    col_action.title = Some(SharedString::from(store.tr("auditColAction")));
                    col_action.width = Some(px(230.0));
                    col_action.min_width = Some(px(160.0));
                    col_action.sortable = true;
                    col_action.render_cell = Some(action_renderer);

                    let mut col_target = nsh_base::DataTableColumn::default();
                    col_target.key = SharedString::from("target");
                    col_target.title = Some(SharedString::from(store.tr("auditColTarget")));
                    col_target.width = Some(px(210.0));
                    col_target.min_width = Some(px(140.0));
                    col_target.grow = Some(1.0);

                    let mut col_ip = nsh_base::DataTableColumn::default();
                    col_ip.key = SharedString::from("ip");
                    col_ip.title = Some(SharedString::from(store.tr("auditColIp")));
                    col_ip.width = Some(px(126.0));
                    col_ip.min_width = Some(px(96.0));
                    col_ip.sortable = true;

                    let ps = |r: nsh_core::element::StyleRefinement| {
                        Some(nsh_base::text_view::PartStyle::from(
                            nsh_core::element::Style::from(r),
                        ))
                    };
                    let sr = nsh_core::element::StyleRefinement::default;
                    let mut dt_styles = nsh_base::DataTableStyles::default();
                    dt_styles.root = ps(sr()
                        .bg(P::surface())
                        .rounded(px(R::MD))
                        .border_1()
                        .border_color(P::line()));
                    dt_styles.header =
                        ps(sr().bg(P::paper2()).border_b_1().border_color(P::line()));
                    dt_styles.header_cell = ps(sr()
                        .px(px(10.0))
                        .text_size(px(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::ink3()));
                    dt_styles.row = ps(sr().bg(P::surface()).border_b_1().border_color(P::line()));
                    dt_styles.row_odd = ps(sr().bg(P::subtle()));
                    dt_styles.row_hover = ps(sr().bg(P::accent_soft()));
                    dt_styles.row_selected = ps(sr().bg(P::accent_soft()));
                    dt_styles.cell = ps(sr().px(px(10.0)).text_size(px(12.5)).text_color(P::ink()));

                    let rows_rc = std::rc::Rc::new(rows);
                    let rows_press = rows_rc.clone();
                    let rows_act = rows_rc.clone();
                    let rows_detail = rows_rc;
                    let ch_detail = Arc::new(channel_names);
                    let table_h =
                        (38.0 + (row_count.clamp(1, 12) as f32) * 44.0).clamp(160.0, 560.0);

                    let dt_el = nsh_base::data_table()
                        .test_id("audit-desktop-data-table")
                        .w_full()
                        .h(px(table_h))
                        .columns(vec![col_time, col_actor, col_action, col_target, col_ip])
                        .data(rows_data)
                        .row_height(px(44.0))
                        .header_height(Some(px(38.0)))
                        .font_size(px(12.5))
                        .stripe(true)
                        .bounces(false)
                        .column_selectable(false)
                        .movable_columns(false)
                        .sort(cur_sort)
                        .styles(dt_styles)
                        .on_sort_change(move |next: &Option<nsh_base::DataTableSort>| {
                            table_sort.set(next.clone());
                        })
                        .on_row_press(move |ev: &nsh_base::DataTablePress| {
                            if let Some(item) = rows_press.get(ev.row as usize) {
                                let id = item.id.clone();
                                selected_table_id.update(|cur| {
                                    if cur.as_deref() == Some(id.as_str()) {
                                        *cur = None;
                                    } else {
                                        *cur = Some(id);
                                    }
                                });
                            }
                        })
                        .on_row_activate(move |row: &u32| {
                            if let Some(item) = rows_act.get(*row as usize) {
                                selected_table_id.set(Some(item.id.clone()));
                            }
                        });

                    let detail_panel = dynamic(move || {
                        let Some(sel_id) = selected_table_id.get() else {
                            return view();
                        };
                        let Some(item) = rows_detail.iter().find(|it| it.id == sel_id) else {
                            return view();
                        };
                        let (actor_name, _, _) = resolve_actor_display(store, item);
                        let meta = parse_meta(item);
                        let target_subject = resolve_target_subject(store, item, &meta, &ch_detail);
                        let change_summary = extract_change_summary(store, item, &meta);
                        let summary_copy = format_audit_summary_copy(store, item, &actor_name);
                        view().test_id("audit-table-detail-panel").w_full().child(
                            build_expanded_detail_card(
                                store,
                                item,
                                change_summary.as_deref(),
                                target_subject.as_deref(),
                                summary_copy,
                                false,
                                touch,
                                vp,
                            ),
                        )
                    });

                    body = body.child(view().w_full().child(dt_el)).child(detail_panel);

                    if has_more {
                        body = body.child(view().w_full().pt(px(4.0)).items_center().child(
                            oarchat_action_button(
                                "audit-load-more-btn",
                                None,
                                store.t("auditLoadMore"),
                                BVar::Secondary,
                                ViewportProfile {
                                    is_touch: touch,
                                    ..vp
                                },
                                !loading,
                                loading,
                                false,
                                move || live_api::fetch_more_audit_logs(store),
                            ),
                        ));
                    }
                    return body;
                }

                // Group by local calendar day preserving descending order
                let mut groups: Vec<(String, Vec<AuditLogItem>)> = Vec::new();
                for item in filtered {
                    let hdr_label = item
                        .created_at_dt
                        .map(|dt| {
                            format_audit_day_header(
                                store,
                                dt.with_timezone(&Local).date_naive(),
                                today,
                            )
                        })
                        .unwrap_or_else(|| item.date_group.clone());
                    if groups.last().is_some_and(|(lbl, _)| lbl == &hdr_label) {
                        if let Some((_, list)) = groups.last_mut() {
                            list.push(item);
                        }
                    } else {
                        groups.push((hdr_label, vec![item]));
                    }
                }

                if narrow {
                    let mut day_stack = ui_col(14.0).test_id("audit-mobile-day-groups").w_full();
                    for (day_lbl, items) in groups {
                        let mut card = audit_card_shell(true);
                        for (i, item) in items.iter().enumerate() {
                            card = card.child(build_timeline_row(
                                store,
                                item,
                                &channel_names,
                                today,
                                true,
                                true,
                                vp,
                                i > 0,
                            ));
                        }
                        let grp = ui_col(6.0)
                            .w_full()
                            .child(
                                view()
                                    .w_full()
                                    .px(px(4.0))
                                    .child(tm(day_lbl, 12.0, P::ink3())),
                            )
                            .child(card);
                        day_stack = day_stack.child(grp);
                    }
                    body = body.child(day_stack);
                } else {
                    let mut card = audit_card_shell(false).test_id("audit-desktop-timeline-card");
                    let total_rows: usize = groups.iter().map(|(_, xs)| xs.len()).sum();
                    if total_rows > 40 {
                        enum FlatAuditRow {
                            DayHeader {
                                label: String,
                                top_div: bool,
                            },
                            Entry {
                                item: Box<AuditLogItem>,
                                top_div: bool,
                            },
                        }
                        let flat: Arc<Vec<FlatAuditRow>> = {
                            let mut v = Vec::with_capacity(total_rows + groups.len());
                            for (g_idx, (day_lbl, items)) in groups.into_iter().enumerate() {
                                v.push(FlatAuditRow::DayHeader {
                                    label: day_lbl,
                                    top_div: g_idx > 0,
                                });
                                for (i, item) in items.into_iter().enumerate() {
                                    v.push(FlatAuditRow::Entry {
                                        item: Box::new(item),
                                        top_div: i > 0,
                                    });
                                }
                            }
                            Arc::new(v)
                        };
                        let key_f = flat.clone();
                        let ch_map = Arc::new(channel_names);
                        let lst = list(flat.len(), move |pos: Position| {
                            let (f, cm) = (flat.clone(), ch_map.clone());
                            dynamic(move || match f.get(pos.index()) {
                                Some(FlatAuditRow::DayHeader { label, top_div }) => {
                                    let mut band = ui_col(0.0).w_full();
                                    if *top_div {
                                        band = band.child(ui_divider());
                                    }
                                    band.child(
                                        view()
                                            .w_full()
                                            .px(px(16.0))
                                            .pt(px(10.0))
                                            .pb(px(6.0))
                                            .bg(P::paper2())
                                            .child(tm(label.clone(), 12.0, P::ink3())),
                                    )
                                }
                                Some(FlatAuditRow::Entry { item, top_div }) => build_timeline_row(
                                    store, item, &cm, today, false, touch, vp, *top_div,
                                ),
                                None => view(),
                            })
                        })
                        .key_at(move |i| match key_f.get(i) {
                            Some(FlatAuditRow::DayHeader { label, .. }) => {
                                format!("hdr:{label}:{i}")
                            }
                            Some(FlatAuditRow::Entry { item, .. }) => format!("log:{}", item.id),
                            None => i.to_string(),
                        })
                        .estimated_item_size(px(58.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .w_full()
                        .h(px(540.0));
                        card = card.child(lst);
                    } else {
                        for (g_idx, (day_lbl, items)) in groups.into_iter().enumerate() {
                            if g_idx > 0 {
                                card = card.child(ui_divider());
                            }
                            card = card.child(
                                view()
                                    .w_full()
                                    .px(px(16.0))
                                    .pt(px(10.0))
                                    .pb(px(6.0))
                                    .bg(P::paper2())
                                    .child(tm(day_lbl, 12.0, P::ink3())),
                            );
                            for (i, item) in items.iter().enumerate() {
                                card = card.child(build_timeline_row(
                                    store,
                                    item,
                                    &channel_names,
                                    today,
                                    false,
                                    touch,
                                    vp,
                                    i > 0,
                                ));
                            }
                        }
                    }
                    body = body.child(card);
                }

                if has_more {
                    body = body.child(view().w_full().pt(px(4.0)).items_center().child(
                        oarchat_action_button(
                            "audit-load-more-btn",
                            None,
                            store.t("auditLoadMore"),
                            BVar::Secondary,
                            ViewportProfile {
                                is_touch: touch,
                                ..vp
                            },
                            !loading,
                            false,
                            false,
                            move || live_api::fetch_more_audit_logs(store),
                        ),
                    ));
                }

                body
            });

            ui_col(if narrow { 10.0 } else { 12.0 })
                .w_full()
                .child(cats_bar)
                .child(filter_controls)
                .child(timeline)
                .child(crate::settings::render_siem_tokens_card(store, narrow))
        }))
}
