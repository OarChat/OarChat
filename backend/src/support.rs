//! Live Support backend engine: workspace configuration, designated agent management,
//! visitor session lifecycle, public/internal message isolation, attachment metadata & quota,
//! CSS sanitizer, domain allowlist validation, encrypted HMAC identity verification,
//! and realtime dispatch.

use crate::error::{ApiError, ApiResult};
use crate::files::FileStorageLocation;
use crate::state::AppState;
use chrono::Utc;
use hmac::{Hmac, Mac};
use oarchat_protocol::support::{
    CreateSupportSessionRequest, CreateSupportSessionResponse, PublicSupportAgentSummaryDto,
    PublicSupportMessageDto, PublicSupportMessageRequest, PublicSupportMessagesResponse,
    PublicSupportPageUpdateRequest, PublicSupportWidgetConfigDto, SendSupportMessageRequest,
    SetSupportAgentRequest, SupportAgentDto, SupportAttachmentDto, SupportConfigDto,
    SupportMessageDto, SupportMessagesResponse, SupportPageTrailItem, SupportRoutingMode,
    SupportSenderKind, SupportSessionDto, SupportSessionStatus, SupportSessionsResponse,
    SupportWidgetPosition, UpdateSupportConfigRequest, UpdateSupportSessionRequest,
};
use rand::RngCore;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;

const MAX_CUSTOM_CSS_BYTES: usize = 16_384;
const MAX_MESSAGE_CHARS: usize = 4_000;
const MAX_ALLOWED_DOMAINS: usize = 32;
const MAX_TAGS: usize = 12;
const MAX_PAGE_TRAIL: usize = 20;
pub const MAX_SUPPORT_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
const MAX_ATTACHMENTS_PER_MESSAGE: usize = 6;
const MAX_MENTIONS_PER_NOTE: usize = 20;

const DEFAULT_GREETING: &str =
    "您好，开始对话前请填写称呼与邮箱，方便我们在离线时也能通过邮件同步回复。";
const DEFAULT_RESPONSE_HINT: &str = "通常 2 分钟内回复";

fn random_prefixed_hex(prefix: &str, bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    format!("{prefix}{}", hex::encode(buf))
}

fn hmac_secret_aad(workspace_id: Uuid) -> String {
    format!("support_hmac:{workspace_id}")
}

fn encrypt_hmac_secret(
    state: &AppState,
    workspace_id: Uuid,
    plaintext: &str,
) -> ApiResult<Vec<u8>> {
    state
        .config_crypto
        .encrypt_text(&hmac_secret_aad(workspace_id), plaintext)
        .map_err(ApiError::Internal)
}

fn decrypt_hmac_secret(state: &AppState, workspace_id: Uuid, blob: &[u8]) -> ApiResult<String> {
    state
        .config_crypto
        .decrypt_text(&hmac_secret_aad(workspace_id), blob)
        .map_err(ApiError::Internal)
}

pub fn server_origins_for_state(state: &AppState) -> Vec<String> {
    let snap = state.runtime.load();
    let effective_app = if snap.release.app_base_url.trim().is_empty() {
        state.app_base_url.as_str()
    } else {
        snap.release.app_base_url.as_str()
    };
    let effective_api = if snap.release.public_api_base_url.trim().is_empty() {
        state.public_api_base_url.as_str()
    } else {
        snap.release.public_api_base_url.as_str()
    };
    let mut out = Vec::new();
    for raw in [effective_app, effective_api] {
        let trimmed = raw.trim().trim_end_matches('/');
        if !trimmed.is_empty() && !out.iter().any(|existing: &String| existing == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn hash_visitor_token(token: &str) -> String {
    let mut h = Sha256::new();
    h.update(b"oarchat-support-visitor-v1:");
    h.update(token.trim().as_bytes());
    hex::encode(h.finalize())
}

pub fn verify_visitor_identity_hmac(
    hmac_secret: &str,
    external_id: &str,
    provided_hash: &str,
) -> bool {
    let ext = external_id.trim();
    let hash_hex = provided_hash.trim();
    if hmac_secret.is_empty() || ext.is_empty() || hash_hex.is_empty() {
        return false;
    }
    let Ok(provided_bytes) = hex::decode(hash_hex) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(hmac_secret.as_bytes()) else {
        return false;
    };
    mac.update(ext.as_bytes());
    mac.verify_slice(&provided_bytes).is_ok()
}

pub fn is_valid_visitor_email(raw: &str) -> bool {
    let s = raw.trim();
    if s.len() < 5 || s.len() > 254 || s.chars().any(char::is_whitespace) {
        return false;
    }
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty() || domain.len() < 3 || domain.contains('@') {
        return false;
    }
    if domain.starts_with('.') || domain.ends_with('.') || !domain.contains('.') {
        return false;
    }
    !domain.split('.').any(|part| part.is_empty())
}

pub fn normalize_allowed_domain(raw: &str) -> Option<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return None;
    }
    if trimmed == "*" {
        return Some("*".to_string());
    }
    let stripped = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(&trimmed);
    let host_port = stripped.split('/').next().unwrap_or("").trim();
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .trim_end_matches('.');
    if host.is_empty() || host.len() > 253 {
        return None;
    }
    let check_part = host.strip_prefix("*.").unwrap_or(host);
    if check_part.is_empty()
        || !check_part
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'.')
    {
        return None;
    }
    Some(host.to_string())
}

pub fn normalize_allowed_domains(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for item in raw {
        for piece in item.split([',', '\n', ';']) {
            if let Some(norm) = normalize_allowed_domain(piece)
                && !out.contains(&norm)
            {
                out.push(norm);
                if out.len() >= MAX_ALLOWED_DOMAINS {
                    return out;
                }
            }
        }
    }
    out
}

/// Parses a strict `Origin` header (`scheme://host[:port]` with no path/query/fragment/userinfo).
pub fn parse_strict_origin(raw: &str) -> Option<(String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || trimmed.eq_ignore_ascii_case("null")
        || trimmed.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return None;
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    if !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || (parsed.path() != "/" && !parsed.path().is_empty())
    {
        return None;
    }
    // Reject trailing slash or extra components in raw Origin string.
    let canonical = match parsed.port() {
        Some(port) => format!("{scheme}://{}:{port}", parsed.host_str()?),
        None => format!("{scheme}://{}", parsed.host_str()?),
    };
    if !trimmed.eq_ignore_ascii_case(&canonical) {
        return None;
    }
    let host = parsed
        .host_str()?
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    Some((canonical, host))
}

pub fn extract_host_from_origin(origin_or_url: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(origin_or_url.trim()).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    parsed
        .host_str()
        .map(|h| {
            h.trim_matches(['[', ']'])
                .trim_end_matches('.')
                .to_ascii_lowercase()
        })
        .filter(|h| !h.is_empty())
}

pub fn host_matches_domain_rule(host: &str, rule: &str) -> bool {
    if rule == "*" {
        return true;
    }
    if let Some(suffix) = rule.strip_prefix("*.") {
        if host == suffix {
            return true;
        }
        host.ends_with(&format!(".{suffix}"))
    } else {
        host == rule
    }
}

pub fn origin_matches_allowed_domains(
    allowed: &[String],
    origin_or_referer: Option<&str>,
    server_origins: &[&str],
    deployed_env: bool,
) -> bool {
    let req_host = origin_or_referer.and_then(extract_host_from_origin);

    // Same-origin requests from any configured OarChat app/API host are always allowed.
    if let Some(rh) = req_host.as_deref()
        && server_origins
            .iter()
            .filter_map(|s| extract_host_from_origin(s))
            .any(|sh| rh == sh)
    {
        return true;
    }
    // Missing/null Origin+Referer is NEVER allowed in deployed environments.
    let Some(rh) = req_host.as_deref() else {
        return !deployed_env;
    };
    if allowed.is_empty() {
        // In non-deployed/local development allow seamless quick-start;
        // in deployed production/staging require either same-origin or an explicit domain rule.
        return !deployed_env;
    }
    allowed
        .iter()
        .any(|rule| host_matches_domain_rule(rh, rule))
}

/// Validates a strict CORS `Origin` header against workspace `allowed_domains` + `server_origins`.
/// Returns the canonical `Origin` string to reflect in `Access-Control-Allow-Origin` when authorized.
pub fn authorized_cors_origin(
    allowed: &[String],
    origin_header: Option<&str>,
    server_origins: &[&str],
    deployed_env: bool,
) -> Option<String> {
    let (canonical, host) = parse_strict_origin(origin_header?)?;
    if server_origins
        .iter()
        .filter_map(|s| extract_host_from_origin(s))
        .any(|sh| host == sh)
    {
        return Some(canonical);
    }
    if allowed.is_empty() {
        return (!deployed_env).then_some(canonical);
    }
    allowed
        .iter()
        .any(|rule| host_matches_domain_rule(&host, rule))
        .then_some(canonical)
}

/// Validates an offline reply email CTA URL against HTTP/HTTPS + no credentials + workspace allowlist.
pub fn sanitize_support_email_cta_url(
    raw: &str,
    allowed: &[String],
    server_origins: &[&str],
) -> Option<String> {
    let valid_url = crate::mail_templates::validate_mail_http_url(raw)?;
    let host = extract_host_from_origin(&valid_url)?;
    if server_origins
        .iter()
        .filter_map(|s| extract_host_from_origin(s))
        .any(|sh| host == sh)
    {
        return Some(valid_url);
    }
    if allowed
        .iter()
        .any(|rule| rule != "*" && host_matches_domain_rule(&host, rule))
    {
        return Some(valid_url);
    }
    None
}

fn strip_css_comments(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let bytes = raw.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if i + 1 < bytes.len() && bytes[i] == b'/' && bytes[i + 1] == b'*' {
            i += 2;
            while i + 1 < bytes.len() && !(bytes[i] == b'*' && bytes[i + 1] == b'/') {
                i += 1;
            }
            if i + 1 < bytes.len() {
                i += 2;
            } else {
                break;
            }
        } else {
            let ch = raw[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn is_allowed_css_selector(sel: &str) -> bool {
    let s = sel.trim();
    if s.is_empty() || s.len() > 120 {
        return false;
    }
    if s == ":root" {
        return true;
    }
    let ok_prefix = s.starts_with(".widget-")
        || s.starts_with(".w-bubble")
        || s.starts_with(".prechat-")
        || s.starts_with(".oc-widget-");
    ok_prefix
        && s.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'-' | b'_' | b'.' | b':' | b' ' | b'>' | b'+' | b'~')
        })
}

fn is_allowed_css_property(prop: &str) -> bool {
    if prop.starts_with("--oarchat-") && prop.len() <= 64 {
        return prop
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    }
    matches!(
        prop,
        "background"
            | "background-color"
            | "background-image"
            | "color"
            | "border"
            | "border-color"
            | "border-width"
            | "border-style"
            | "border-top"
            | "border-bottom"
            | "border-left"
            | "border-right"
            | "border-radius"
            | "box-shadow"
            | "font-family"
            | "font-size"
            | "font-weight"
            | "letter-spacing"
            | "line-height"
            | "opacity"
            | "padding"
            | "gap"
    )
}

pub fn is_safe_css_value(val: &str) -> bool {
    let low = val.to_ascii_lowercase();
    if val.is_empty() || val.len() > 300 {
        return false;
    }
    !val.contains('\\')
        && !low.contains("url(")
        && !low.contains("image-set(")
        && !low.contains("cross-fade(")
        && !low.contains("expression(")
        && !low.contains("javascript:")
        && !low.contains("http:")
        && !low.contains("https:")
        && !low.contains("//")
        && !low.contains("@import")
        && !low.contains("behavior:")
        && !low.contains("-moz-binding")
        && !val.contains('<')
        && !val.contains('>')
        && !val.contains('{')
        && !val.contains('}')
}

/// Strict allowlist CSS sanitizer used before storing or injecting workspace custom CSS
/// into the sandboxed widget iframe. Blocks `@import`, external `url(...)`, escape sequences,
/// `image-set()`, `cross-fade()`, tag breakout, and arbitrary host selectors; scopes all
/// permitted rules under `.oc-widget-scope`.
pub fn sanitize_custom_css(raw: &str) -> String {
    let capped: String = raw.chars().take(MAX_CUSTOM_CSS_BYTES).collect();
    let no_comments = strip_css_comments(&capped);
    let mut out = Vec::new();
    let mut rest = no_comments.as_str();

    while let Some(open_idx) = rest.find('{') {
        let header = rest[..open_idx].trim();
        let after_open = &rest[open_idx + 1..];
        let Some(close_idx) = after_open.find('}') else {
            break;
        };
        let body = &after_open[..close_idx];
        rest = &after_open[close_idx + 1..];

        // Drop at-rules (`@import`, `@media`, `@font-face`, etc.)
        let clean_header = header.rsplit(';').next().unwrap_or(header).trim();
        if clean_header.is_empty() || clean_header.contains('@') {
            continue;
        }

        let mut scoped_selectors = Vec::new();
        for sel in clean_header.split(',') {
            let s = sel.trim();
            if s == ":root" {
                scoped_selectors.push(".oc-widget-scope".to_string());
            } else if is_allowed_css_selector(s) {
                scoped_selectors.push(format!(".oc-widget-scope {s}"));
            }
        }
        if scoped_selectors.is_empty() {
            continue;
        }

        let mut decls = Vec::new();
        for decl in body.split(';') {
            let Some((k, v)) = decl.split_once(':') else {
                continue;
            };
            let prop = k.trim().to_ascii_lowercase();
            let val = v.trim();
            if is_allowed_css_property(&prop) && is_safe_css_value(val) {
                decls.push(format!("  {prop}: {val};"));
            }
        }
        if !decls.is_empty() {
            out.push(format!(
                "{} {{\n{}\n}}",
                scoped_selectors.join(", "),
                decls.join("\n")
            ));
        }
    }

    out.join("\n")
}

/// Extracts `@mention` candidate tokens only when preceded by start-of-string or whitespace,
/// preventing email addresses like `client@acme.com` from matching workspace display names.
fn extract_at_mention_tokens(body: &str) -> Vec<String> {
    let mut out = Vec::new();
    let chars: Vec<(usize, char)> = body.char_indices().collect();
    let mut idx = 0usize;
    while idx < chars.len() {
        let (byte_pos, ch) = chars[idx];
        let prev_ok = idx == 0 || chars[idx - 1].1.is_whitespace();
        if ch == '@' && prev_ok {
            let start = byte_pos + ch.len_utf8();
            let mut end = start;
            let mut j = idx + 1;
            while j < chars.len() {
                let c = chars[j].1;
                if c.is_whitespace()
                    || matches!(
                        c,
                        ',' | '.'
                            | ';'
                            | ':'
                            | '!'
                            | '?'
                            | ')'
                            | ']'
                            | '}'
                            | '"'
                            | '\''
                            | '，'
                            | '。'
                            | '、'
                            | '：'
                            | '；'
                            | '！'
                            | '？'
                    )
                {
                    break;
                }
                end = chars[j].0 + c.len_utf8();
                j += 1;
            }
            if end > start {
                let tok = body[start..end].trim().to_lowercase();
                if !tok.is_empty() && !out.contains(&tok) {
                    out.push(tok);
                    if out.len() >= MAX_MENTIONS_PER_NOTE {
                        break;
                    }
                }
            }
            idx = j;
        } else {
            idx += 1;
        }
    }
    out
}

fn trim_chars(raw: &str, max_chars: usize) -> String {
    raw.trim().chars().take(max_chars).collect()
}

fn can_manage_role(role: &str) -> bool {
    matches!(role, "owner" | "admin")
}

fn default_brand_name(ws_name: &str) -> String {
    let trimmed = ws_name.trim();
    if trimmed.is_empty() {
        "OarChat 在线客服".to_string()
    } else {
        format!("{trimmed} 在线客服")
    }
}

pub async fn ensure_config_row(state: &AppState, workspace_id: Uuid) -> ApiResult<()> {
    let ws_name: String =
        sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1 AND suspended_at IS NULL")
            .bind(workspace_id)
            .fetch_optional(&state.db)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(ApiError::Forbidden)?;
    let site_key = random_prefixed_hex("oc_live_", 10);
    let hmac_secret = random_prefixed_hex("oc_whsec_", 24);
    let hmac_secret_enc = encrypt_hmac_secret(state, workspace_id, &hmac_secret)?;
    sqlx::query(
        "INSERT INTO workspace_support_configs
            (workspace_id, enabled, site_key, hmac_secret_enc, brand_name, greeting, response_hint)
         VALUES ($1, FALSE, $2, $3, $4, $5, $6)
         ON CONFLICT (workspace_id) DO NOTHING",
    )
    .bind(workspace_id)
    .bind(site_key)
    .bind(hmac_secret_enc)
    .bind(default_brand_name(&ws_name))
    .bind(DEFAULT_GREETING)
    .bind(DEFAULT_RESPONSE_HINT)
    .execute(&state.db)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(())
}

async fn lock_active_workspace_key_share_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
) -> ApiResult<()> {
    let active: Option<i32> = sqlx::query_scalar(
        "SELECT 1 FROM workspaces WHERE id = $1 AND suspended_at IS NULL FOR KEY SHARE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(anyhow::Error::from)?;
    if active.is_none() {
        return Err(ApiError::Forbidden);
    }
    Ok(())
}

pub async fn is_workspace_support_agent<'e, E>(
    executor: E,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<bool>
where
    E: sqlx::PgExecutor<'e>,
{
    let ok: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM workspace_support_agents a
            JOIN workspaces w ON w.id = a.workspace_id AND w.suspended_at IS NULL
            JOIN memberships m ON m.workspace_id = a.workspace_id
                              AND m.user_id = a.user_id
                              AND m.deactivated_at IS NULL
                              AND m.role <> 'guest'
            JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
            WHERE a.workspace_id = $1 AND a.user_id = $2
        )",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_one(executor)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(ok)
}

pub async fn designated_agent_ids<'e, E>(executor: E, workspace_id: Uuid) -> ApiResult<Vec<Uuid>>
where
    E: sqlx::PgExecutor<'e>,
{
    let rows: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.user_id
         FROM workspace_support_agents a
         JOIN workspaces w ON w.id = a.workspace_id AND w.suspended_at IS NULL
         JOIN memberships m ON m.workspace_id = a.workspace_id
                           AND m.user_id = a.user_id
                           AND m.deactivated_at IS NULL
                           AND m.role <> 'guest'
         JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
         WHERE a.workspace_id = $1
         ORDER BY a.created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(executor)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(rows)
}

async fn active_non_guest_workspace_role(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<Option<String>> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT m.role
         FROM memberships m
         JOIN workspaces w ON w.id = m.workspace_id AND w.suspended_at IS NULL
         JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
         WHERE m.workspace_id = $1
           AND m.user_id = $2
           AND m.deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(role)
}

fn empty_support_config_dto(workspace_id: Uuid, enabled: bool) -> SupportConfigDto {
    SupportConfigDto {
        workspace_id,
        enabled,
        can_manage: false,
        is_agent: false,
        has_mentioned_sessions: false,
        my_duty_online: false,
        open_unread_count: 0,
        unassigned_count: 0,
        site_key: String::new(),
        brand_name: String::new(),
        greeting: String::new(),
        response_hint: String::new(),
        position: SupportWidgetPosition::Right,
        require_prechat: true,
        custom_launcher: false,
        style_preset: "oarchat".to_string(),
        custom_css: String::new(),
        allowed_domains: Vec::new(),
        routing_mode: SupportRoutingMode::Single,
        primary_agent_id: None,
        agents: Vec::new(),
        has_hmac_secret: false,
        hmac_secret: None,
    }
}

pub async fn get_workspace_support_config(
    state: &AppState,
    workspace_id: Uuid,
    viewer_id: Uuid,
) -> ApiResult<SupportConfigDto> {
    let role = active_non_guest_workspace_role(&state.db, workspace_id, viewer_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    // External single-channel guests are completely isolated from Live Support.
    if role == "guest" {
        return Ok(empty_support_config_dto(workspace_id, false));
    }
    let can_manage = can_manage_role(&role);
    ensure_config_row(state, workspace_id).await?;

    let row = sqlx::query(
        "SELECT enabled, site_key, hmac_secret_enc, brand_name, greeting, response_hint,
                position, require_prechat, custom_launcher, style_preset, custom_css,
                allowed_domains, routing_mode, primary_agent_id
         FROM workspace_support_configs
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await
    .map_err(anyhow::Error::from)?;

    let enabled: bool = row.get("enabled");
    let primary_agent_id: Option<Uuid> = row.get("primary_agent_id");

    let agent_rows = sqlx::query(
        "SELECT a.user_id, u.display_name, u.avatar_file_id, m.role, u.title, a.duty_online
         FROM workspace_support_agents a
         JOIN memberships m ON m.workspace_id = a.workspace_id
                           AND m.user_id = a.user_id
                           AND m.deactivated_at IS NULL
                           AND m.role <> 'guest'
         JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
         WHERE a.workspace_id = $1
         ORDER BY a.created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await
    .map_err(anyhow::Error::from)?;

    let agents: Vec<SupportAgentDto> = agent_rows
        .into_iter()
        .map(|r| {
            let uid: Uuid = r.get("user_id");
            SupportAgentDto {
                user_id: uid,
                display_name: r.get("display_name"),
                avatar_file_id: r.get("avatar_file_id"),
                role: r.get("role"),
                title: r.get("title"),
                duty_online: r.get("duty_online"),
                is_primary: primary_agent_id == Some(uid),
            }
        })
        .collect();

    let my_agent = agents.iter().find(|a| a.user_id == viewer_id);
    let is_agent = my_agent.is_some();
    let my_duty_online = my_agent.is_some_and(|a| a.duty_online);
    let has_mentioned_sessions: bool = if enabled && !is_agent && !can_manage {
        match sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM support_messages m
                WHERE m.workspace_id = $1
                  AND m.is_internal = TRUE
                  AND m.mentioned_user_ids @> ARRAY[$2]::uuid[]
            )",
        )
        .bind(workspace_id)
        .bind(viewer_id)
        .fetch_one(&state.db)
        .await
        {
            Ok(v) => v,
            Err(err) => {
                tracing::warn!(%workspace_id, %viewer_id, ?err, "failed to check mentioned support sessions");
                false
            }
        }
    } else {
        false
    };

    let (open_unread_count, unassigned_count): (i64, i64) = if enabled && (is_agent || can_manage) {
        sqlx::query_as(
            "SELECT
                COALESCE(SUM(unread_for_agents), 0)::bigint,
                COUNT(*) FILTER (WHERE assignee_id IS NULL)::bigint
             FROM support_sessions
             WHERE workspace_id = $1 AND status = 'open'",
        )
        .bind(workspace_id)
        .fetch_one(&state.db)
        .await
        .map_err(anyhow::Error::from)?
    } else {
        (0, 0)
    };

    // Non-managers who are not designated agents receive minimal visibility (zero secret/config leak).
    if !can_manage && !is_agent {
        let mut dto = empty_support_config_dto(workspace_id, enabled);
        dto.has_mentioned_sessions = has_mentioned_sessions;
        if has_mentioned_sessions {
            dto.agents = agents;
        }
        return Ok(dto);
    }

    let allowed_domains_val: Value = row.get("allowed_domains");
    let allowed_domains: Vec<String> =
        serde_json::from_value(allowed_domains_val).unwrap_or_default();
    let hmac_secret_opt = if can_manage {
        let enc: Vec<u8> = row.get("hmac_secret_enc");
        let plain = decrypt_hmac_secret(state, workspace_id, &enc)?;
        (!plain.is_empty()).then_some(plain)
    } else {
        None
    };

    Ok(SupportConfigDto {
        workspace_id,
        enabled,
        can_manage,
        is_agent,
        has_mentioned_sessions,
        my_duty_online,
        open_unread_count,
        unassigned_count,
        site_key: if can_manage {
            row.get("site_key")
        } else {
            String::new()
        },
        brand_name: row.get("brand_name"),
        greeting: row.get("greeting"),
        response_hint: row.get("response_hint"),
        position: SupportWidgetPosition::from_db(row.get::<String, _>("position").as_str()),
        require_prechat: row.get("require_prechat"),
        custom_launcher: row.get("custom_launcher"),
        style_preset: row.get("style_preset"),
        custom_css: if can_manage {
            row.get("custom_css")
        } else {
            String::new()
        },
        allowed_domains: if can_manage {
            allowed_domains
        } else {
            Vec::new()
        },
        routing_mode: SupportRoutingMode::from_db(row.get::<String, _>("routing_mode").as_str()),
        primary_agent_id,
        agents,
        has_hmac_secret: hmac_secret_opt.is_some(),
        hmac_secret: hmac_secret_opt,
    })
}

pub async fn update_workspace_support_config(
    state: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: UpdateSupportConfigRequest,
) -> ApiResult<SupportConfigDto> {
    let role = active_non_guest_workspace_role(&state.db, workspace_id, actor_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if !can_manage_role(&role) {
        return Err(ApiError::forbidden(
            "support_admin_required",
            "仅工作区所有者或管理员可配置在线客服",
        ));
    }
    ensure_config_row(state, workspace_id).await?;

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let cur = sqlx::query(
        "SELECT enabled, hmac_secret_enc, brand_name, greeting, response_hint, position,
                require_prechat, custom_launcher, style_preset, custom_css,
                allowed_domains, routing_mode, primary_agent_id
         FROM workspace_support_configs
         WHERE workspace_id = $1
         FOR UPDATE",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    let next_enabled = req.enabled.unwrap_or_else(|| cur.get("enabled"));
    let next_brand = req
        .brand_name
        .map(|s| trim_chars(&s, 80))
        .unwrap_or_else(|| cur.get("brand_name"));
    let next_greeting = req
        .greeting
        .map(|s| trim_chars(&s, 400))
        .unwrap_or_else(|| cur.get("greeting"));
    let next_hint = req
        .response_hint
        .map(|s| trim_chars(&s, 100))
        .unwrap_or_else(|| cur.get("response_hint"));
    let next_pos = req
        .position
        .map(SupportWidgetPosition::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| cur.get("position"));
    let next_prechat = req
        .require_prechat
        .unwrap_or_else(|| cur.get("require_prechat"));
    let next_custom_launcher = req
        .custom_launcher
        .unwrap_or_else(|| cur.get("custom_launcher"));
    let next_preset = req
        .style_preset
        .map(|s| trim_chars(&s, 40))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| cur.get("style_preset"));
    let next_css = req
        .custom_css
        .map(|s| trim_chars(&s, MAX_CUSTOM_CSS_BYTES))
        .unwrap_or_else(|| cur.get("custom_css"));
    let next_domains = match req.allowed_domains {
        Some(list) => json!(normalize_allowed_domains(&list)),
        None => cur.get("allowed_domains"),
    };
    let next_routing = req
        .routing_mode
        .map(SupportRoutingMode::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| cur.get("routing_mode"));
    let next_hmac_enc: Vec<u8> = if req.rotate_hmac_secret {
        let fresh = random_prefixed_hex("oc_whsec_", 24);
        encrypt_hmac_secret(state, workspace_id, &fresh)?
    } else {
        cur.get("hmac_secret_enc")
    };

    let next_primary: Option<Uuid> = match req.primary_agent_id {
        Some(Some(uid)) => {
            let valid: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM workspace_support_agents a
                    JOIN memberships m ON m.workspace_id = a.workspace_id
                                      AND m.user_id = a.user_id
                                      AND m.deactivated_at IS NULL
                                      AND m.role <> 'guest'
                    JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
                    WHERE a.workspace_id = $1 AND a.user_id = $2
                )",
            )
            .bind(workspace_id)
            .bind(uid)
            .fetch_one(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
            if !valid {
                return Err(ApiError::bad_request(
                    "support_primary_agent_not_designated",
                    "请先将该成员指定为在线客服，再设为主客服",
                ));
            }
            Some(uid)
        }
        Some(None) => None,
        None => cur.get("primary_agent_id"),
    };

    let mut cur_agents: Vec<Uuid> = sqlx::query_scalar(
        "SELECT a.user_id
         FROM workspace_support_agents a
         JOIN memberships m ON m.workspace_id = a.workspace_id
                           AND m.user_id = a.user_id
                           AND m.deactivated_at IS NULL
                           AND m.role <> 'guest'
         JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
         WHERE a.workspace_id = $1
         ORDER BY a.created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    // When enabling Live Support for the first time with zero designated agents,
    // automatically designate the enabling admin so they can test immediately.
    if next_enabled && cur_agents.is_empty() {
        sqlx::query(
            "INSERT INTO workspace_support_agents (workspace_id, user_id, duty_online)
             VALUES ($1, $2, TRUE)
             ON CONFLICT (workspace_id, user_id) DO NOTHING",
        )
        .bind(workspace_id)
        .bind(actor_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        cur_agents.push(actor_id);
    }

    let eff_primary = if next_primary.is_some() {
        next_primary
    } else if next_enabled {
        cur_agents.into_iter().next()
    } else {
        None
    };

    sqlx::query(
        "UPDATE workspace_support_configs
         SET enabled = $2,
             hmac_secret_enc = $3,
             brand_name = $4,
             greeting = $5,
             response_hint = $6,
             position = $7,
             require_prechat = $8,
             custom_launcher = $9,
             style_preset = $10,
             custom_css = $11,
             allowed_domains = $12,
             routing_mode = $13,
             primary_agent_id = $14,
             updated_at = now()
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .bind(next_enabled)
    .bind(&next_hmac_enc)
    .bind(&next_brand)
    .bind(&next_greeting)
    .bind(&next_hint)
    .bind(&next_pos)
    .bind(next_prechat)
    .bind(next_custom_launcher)
    .bind(&next_preset)
    .bind(&next_css)
    .bind(&next_domains)
    .bind(&next_routing)
    .bind(eff_primary)
    .execute(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    publish_ws_event(
        state,
        &json!({
            "type": "support.config_updated",
            "workspace_id": workspace_id,
            "enabled": next_enabled,
        }),
    )
    .await;

    get_workspace_support_config(state, workspace_id, actor_id).await
}

pub async fn set_workspace_support_agent(
    state: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    target_user_id: Uuid,
    req: SetSupportAgentRequest,
) -> ApiResult<SupportConfigDto> {
    let role = active_non_guest_workspace_role(&state.db, workspace_id, actor_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if !can_manage_role(&role) {
        return Err(ApiError::forbidden(
            "support_admin_required",
            "仅工作区所有者或管理员可指定客服成员",
        ));
    }
    ensure_config_row(state, workspace_id).await?;

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let _ =
        sqlx::query("SELECT 1 FROM workspace_support_configs WHERE workspace_id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;

    if req.is_agent {
        // Target must be an active NON-GUEST member of this workspace.
        let target_role: Option<String> = sqlx::query_scalar(
            "SELECT m.role
             FROM memberships m
             JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
             WHERE m.workspace_id = $1
               AND m.user_id = $2
               AND m.deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        if !matches!(target_role.as_deref(), Some("owner" | "admin" | "member")) {
            return Err(ApiError::bad_request(
                "support_agent_not_member",
                "该用户不是当前工作区的有效正式成员",
            ));
        }

        sqlx::query(
            "INSERT INTO workspace_support_agents (workspace_id, user_id, duty_online)
             VALUES ($1, $2, $3)
             ON CONFLICT (workspace_id, user_id)
             DO UPDATE SET duty_online = COALESCE($4, workspace_support_agents.duty_online), updated_at = now()",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .bind(req.duty_online.unwrap_or(true))
        .bind(req.duty_online)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;

        sqlx::query(
            "UPDATE workspace_support_configs
             SET primary_agent_id = COALESCE(primary_agent_id, $2), updated_at = now()
             WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    } else {
        sqlx::query(
            "DELETE FROM workspace_support_agents WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;

        // Clear assignee_id on BOTH open and resolved sessions so a reopened session never
        // stays pinned to a removed agent.
        sqlx::query(
            "UPDATE support_sessions
             SET assignee_id = NULL, updated_at = now()
             WHERE workspace_id = $1 AND assignee_id = $2",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;

        let fallback_primary: Option<Uuid> = sqlx::query_scalar(
            "SELECT a.user_id
             FROM workspace_support_agents a
             JOIN memberships m ON m.workspace_id = a.workspace_id
                               AND m.user_id = a.user_id
                               AND m.deactivated_at IS NULL
                               AND m.role <> 'guest'
             JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
             WHERE a.workspace_id = $1
             ORDER BY a.created_at ASC
             LIMIT 1",
        )
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        sqlx::query(
            "UPDATE workspace_support_configs
             SET primary_agent_id = CASE WHEN primary_agent_id = $2 THEN $3 ELSE primary_agent_id END,
                 updated_at = now()
             WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .bind(target_user_id)
        .bind(fallback_primary)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    }

    tx.commit().await.map_err(anyhow::Error::from)?;

    let cfg = get_workspace_support_config(state, workspace_id, actor_id).await?;
    publish_ws_event(
        state,
        &json!({
            "type": "support.config_updated",
            "workspace_id": workspace_id,
            "enabled": cfg.enabled,
        }),
    )
    .await;
    Ok(cfg)
}

pub async fn update_agent_duty(
    state: &AppState,
    workspace_id: Uuid,
    user_id: Uuid,
    duty_online: bool,
) -> ApiResult<SupportConfigDto> {
    if !is_workspace_support_agent(&state.db, workspace_id, user_id).await? {
        return Err(ApiError::forbidden(
            "support_agent_required",
            "您尚未被指定为该工作区的在线客服",
        ));
    }
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;
    sqlx::query(
        "UPDATE workspace_support_agents
         SET duty_online = $3, updated_at = now()
         WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(duty_online)
    .execute(&state.db)
    .await
    .map_err(anyhow::Error::from)?;
    let cfg = get_workspace_support_config(state, workspace_id, user_id).await?;
    broadcast_to_support_agents(
        state,
        workspace_id,
        &json!({
            "type": "support.config_updated",
            "workspace_id": workspace_id,
            "enabled": cfg.enabled,
        }),
    )
    .await;
    Ok(cfg)
}

fn row_to_session_dto(r: &sqlx::postgres::PgRow) -> SupportSessionDto {
    let tags_val: Value = r.get("tags");
    let trail_val: Value = r.get("page_trail");
    SupportSessionDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        visitor_name: r.get("visitor_name"),
        visitor_email: r.get("visitor_email"),
        verified: r.get("verified"),
        status: SupportSessionStatus::from_db(r.get::<String, _>("status").as_str()),
        assignee_id: r.get("assignee_id"),
        unread_count: r.get("unread_for_agents"),
        visitor_online: r.get("visitor_online"),
        current_page: r.get("current_page"),
        page_full: r.get("page_full"),
        referrer: r.get("referrer"),
        device: r.get("device"),
        location: r.get("location"),
        tags: serde_json::from_value(tags_val).unwrap_or_default(),
        page_trail: serde_json::from_value(trail_val).unwrap_or_default(),
        last_message_preview: r.get("last_message_preview"),
        last_message_at: r.get("last_message_at"),
        created_at: r.get("created_at"),
    }
}

fn row_to_message_dto(r: &sqlx::postgres::PgRow) -> SupportMessageDto {
    let att_val: Value = r.try_get("attachments").unwrap_or_else(|_| json!([]));
    let attachments: Vec<SupportAttachmentDto> =
        serde_json::from_value(att_val).unwrap_or_default();
    let mentioned_user_ids: Vec<Uuid> = r.try_get("mentioned_user_ids").unwrap_or_default();
    SupportMessageDto {
        id: r.get("id"),
        session_id: r.get("session_id"),
        workspace_id: r.get("workspace_id"),
        sender_kind: SupportSenderKind::from_db(r.get::<String, _>("sender_kind").as_str()),
        agent_user_id: r.get("agent_user_id"),
        author_name: r.get("author_name"),
        body: r.get("body"),
        attachments,
        mentioned_user_ids,
        is_internal: r.get("is_internal"),
        created_at: r.get("created_at"),
    }
}

fn row_to_public_message_dto(r: &sqlx::postgres::PgRow) -> PublicSupportMessageDto {
    let att_val: Value = r.try_get("attachments").unwrap_or_else(|_| json!([]));
    let attachments: Vec<SupportAttachmentDto> =
        serde_json::from_value(att_val).unwrap_or_default();
    PublicSupportMessageDto {
        id: r.get("id"),
        session_id: r.get("session_id"),
        sender_kind: SupportSenderKind::from_db(r.get::<String, _>("sender_kind").as_str()),
        author_name: r.get("author_name"),
        body: r.get("body"),
        attachments,
        created_at: r.get("created_at"),
    }
}

async fn has_full_support_access(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<bool> {
    let role = active_non_guest_workspace_role(pool, workspace_id, user_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if role == "guest" {
        return Ok(false);
    }
    Ok(can_manage_role(&role) || is_workspace_support_agent(pool, workspace_id, user_id).await?)
}

async fn is_mentioned_collaborator_on_session(
    pool: &PgPool,
    workspace_id: Uuid,
    session_id: Uuid,
    user_id: Uuid,
) -> ApiResult<bool> {
    let role = active_non_guest_workspace_role(pool, workspace_id, user_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin" | "member")) {
        return Ok(false);
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM support_messages
            WHERE workspace_id = $1
              AND session_id = $2
              AND is_internal = TRUE
              AND mentioned_user_ids @> ARRAY[$3]::uuid[]
        )",
    )
    .bind(workspace_id)
    .bind(session_id)
    .bind(user_id)
    .fetch_one(pool)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(exists)
}

async fn require_support_access(pool: &PgPool, workspace_id: Uuid, user_id: Uuid) -> ApiResult<()> {
    if has_full_support_access(pool, workspace_id, user_id).await? {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "support_agent_required",
            "仅指定客服或工作区管理员可访问客服会话",
        ))
    }
}

pub async fn list_workspace_sessions(
    pool: &PgPool,
    workspace_id: Uuid,
    viewer_id: Uuid,
    status_filter: Option<&str>,
) -> ApiResult<SupportSessionsResponse> {
    let role = active_non_guest_workspace_role(pool, workspace_id, viewer_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    if role == "guest" {
        return Err(ApiError::forbidden(
            "support_agent_required",
            "仅指定客服或工作区管理员可访问客服会话",
        ));
    }
    let full_access =
        can_manage_role(&role) || is_workspace_support_agent(pool, workspace_id, viewer_id).await?;
    if !full_access {
        let status_opt: Option<&str> = match status_filter.map(str::trim) {
            Some("open") => Some("open"),
            Some("resolved") => Some("resolved"),
            _ => None,
        };
        let has_any_mention: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM support_messages
                WHERE workspace_id = $1
                  AND is_internal = TRUE
                  AND mentioned_user_ids @> ARRAY[$2]::uuid[]
            )",
        )
        .bind(workspace_id)
        .bind(viewer_id)
        .fetch_one(pool)
        .await
        .map_err(anyhow::Error::from)?;
        if !has_any_mention {
            return Err(ApiError::forbidden(
                "support_agent_required",
                "仅指定客服或工作区管理员可访问客服会话",
            ));
        }
        let rows = sqlx::query(
            "SELECT s.id, s.workspace_id, s.visitor_name, s.visitor_email, s.verified, s.status,
                    s.assignee_id, s.unread_for_agents, s.visitor_online, s.current_page, s.page_full,
                    s.referrer, s.device, s.location, s.tags, s.page_trail, s.last_message_preview,
                    s.last_message_at, s.created_at
             FROM support_sessions s
             WHERE s.workspace_id = $1
               AND ($3::text IS NULL OR s.status = $3)
               AND EXISTS(
                   SELECT 1 FROM support_messages m
                   WHERE m.session_id = s.id
                     AND m.workspace_id = s.workspace_id
                     AND m.is_internal = TRUE
                     AND m.mentioned_user_ids @> ARRAY[$2]::uuid[]
               )
             ORDER BY CASE WHEN s.status = 'open' THEN 0 ELSE 1 END, s.last_message_at DESC
             LIMIT 100",
        )
        .bind(workspace_id)
        .bind(viewer_id)
        .bind(status_opt)
        .fetch_all(pool)
        .await
        .map_err(anyhow::Error::from)?;
        return Ok(SupportSessionsResponse {
            sessions: rows.iter().map(row_to_session_dto).collect(),
            open_unread_count: 0,
            unassigned_count: 0,
        });
    }

    let rows = match status_filter.map(str::trim) {
        Some("open") => sqlx::query(
            "SELECT id, workspace_id, visitor_name, visitor_email, verified, status,
                    assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                    referrer, device, location, tags, page_trail, last_message_preview,
                    last_message_at, created_at
             FROM support_sessions
             WHERE workspace_id = $1 AND status = 'open'
             ORDER BY last_message_at DESC
             LIMIT 200",
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await
        .map_err(anyhow::Error::from)?,
        Some("resolved") => sqlx::query(
            "SELECT id, workspace_id, visitor_name, visitor_email, verified, status,
                    assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                    referrer, device, location, tags, page_trail, last_message_preview,
                    last_message_at, created_at
             FROM support_sessions
             WHERE workspace_id = $1 AND status = 'resolved'
             ORDER BY last_message_at DESC
             LIMIT 200",
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await
        .map_err(anyhow::Error::from)?,
        _ => sqlx::query(
            "SELECT id, workspace_id, visitor_name, visitor_email, verified, status,
                    assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                    referrer, device, location, tags, page_trail, last_message_preview,
                    last_message_at, created_at
             FROM support_sessions
             WHERE workspace_id = $1
             ORDER BY CASE WHEN status = 'open' THEN 0 ELSE 1 END, last_message_at DESC
             LIMIT 200",
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await
        .map_err(anyhow::Error::from)?,
    };

    let (open_unread_count, unassigned_count): (i64, i64) = sqlx::query_as(
        "SELECT
            COALESCE(SUM(unread_for_agents), 0)::bigint,
            COUNT(*) FILTER (WHERE assignee_id IS NULL)::bigint
         FROM support_sessions
         WHERE workspace_id = $1 AND status = 'open'",
    )
    .bind(workspace_id)
    .fetch_one(pool)
    .await
    .map_err(anyhow::Error::from)?;

    Ok(SupportSessionsResponse {
        sessions: rows.iter().map(row_to_session_dto).collect(),
        open_unread_count,
        unassigned_count,
    })
}

pub async fn get_session_messages_for_agent(
    pool: &PgPool,
    workspace_id: Uuid,
    session_id: Uuid,
    viewer_id: Uuid,
) -> ApiResult<SupportMessagesResponse> {
    let full_access = has_full_support_access(pool, workspace_id, viewer_id).await?;
    if !full_access
        && !is_mentioned_collaborator_on_session(pool, workspace_id, session_id, viewer_id).await?
    {
        return Err(ApiError::forbidden(
            "support_agent_required",
            "仅指定客服或工作区管理员可访问客服会话",
        ));
    }

    let row = if full_access {
        sqlx::query(
            "UPDATE support_sessions
             SET unread_for_agents = 0, updated_at = now()
             WHERE id = $1 AND workspace_id = $2
             RETURNING id, workspace_id, visitor_name, visitor_email, verified, status,
                       assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                       referrer, device, location, tags, page_trail, last_message_preview,
                       last_message_at, created_at",
        )
        .bind(session_id)
        .bind(workspace_id)
        .fetch_optional(pool)
        .await
        .map_err(anyhow::Error::from)?
    } else {
        sqlx::query(
            "SELECT id, workspace_id, visitor_name, visitor_email, verified, status,
                    assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                    referrer, device, location, tags, page_trail, last_message_preview,
                    last_message_at, created_at
             FROM support_sessions
             WHERE id = $1 AND workspace_id = $2",
        )
        .bind(session_id)
        .bind(workspace_id)
        .fetch_optional(pool)
        .await
        .map_err(anyhow::Error::from)?
    }
    .ok_or(ApiError::NotFound)?;

    // Fetch the LATEST 500 messages and return them in ascending chronological order.
    let msg_rows = sqlx::query(
        "SELECT id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                body, attachments, mentioned_user_ids, is_internal, created_at
         FROM (
             SELECT id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                    body, attachments, mentioned_user_ids, is_internal, created_at
             FROM support_messages
             WHERE session_id = $1 AND workspace_id = $2
             ORDER BY created_at DESC, id DESC
             LIMIT 500
         ) sub
         ORDER BY created_at ASC, id ASC",
    )
    .bind(session_id)
    .bind(workspace_id)
    .fetch_all(pool)
    .await
    .map_err(anyhow::Error::from)?;

    Ok(SupportMessagesResponse {
        session: row_to_session_dto(&row),
        messages: msg_rows.iter().map(row_to_message_dto).collect(),
    })
}

#[derive(Clone, Copy)]
enum AttachmentBinder {
    Visitor,
    Agent(Uuid),
}

async fn resolve_verified_attachments_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    session_id: Uuid,
    raw: &[SupportAttachmentDto],
    binder: AttachmentBinder,
) -> ApiResult<Vec<SupportAttachmentDto>> {
    let mut ids: Vec<Uuid> = Vec::new();
    for a in raw.iter().take(MAX_ATTACHMENTS_PER_MESSAGE) {
        if !ids.contains(&a.id) {
            ids.push(a.id);
        }
    }
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // Strictly lock & select ONLY unbound attachments (`message_id IS NULL`) uploaded by the
    // matching actor so existing attachments can NEVER be re-bound or have `is_internal` flipped.
    let rows = sqlx::query(
        "SELECT id, file_name, content_type, size_bytes, uploader_kind, uploader_user_id
         FROM support_attachments
         WHERE workspace_id = $1
           AND session_id = $2
           AND id = ANY($3::uuid[])
           AND message_id IS NULL
         ORDER BY id ASC
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(session_id)
    .bind(&ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(anyhow::Error::from)?;

    let mut by_id = std::collections::HashMap::new();
    for r in rows {
        let uploader_kind: String = r.get("uploader_kind");
        let uploader_user_id: Option<Uuid> = r.get("uploader_user_id");
        let allowed = match binder {
            AttachmentBinder::Visitor => uploader_kind == "visitor",
            AttachmentBinder::Agent(uid) => {
                uploader_kind == "agent" && uploader_user_id == Some(uid)
            }
        };
        if !allowed {
            continue;
        }
        let id: Uuid = r.get("id");
        let clean_name = sanitize_attachment_filename(r.get::<String, _>("file_name").as_str());
        let clean_mime = sanitize_attachment_mime(r.get::<String, _>("content_type").as_str());
        let is_image = is_safe_inline_image_mime(&clean_mime);
        let size_bytes: i64 = r.get("size_bytes");
        by_id.insert(
            id,
            SupportAttachmentDto {
                id,
                file_name: clean_name,
                content_type: clean_mime,
                size_bytes: size_bytes.clamp(0, MAX_SUPPORT_ATTACHMENT_BYTES as i64),
                url: format!("/v1/support/sessions/{session_id}/attachments/{id}"),
                is_image,
            },
        );
    }
    Ok(ids.into_iter().filter_map(|id| by_id.remove(&id)).collect())
}

pub async fn send_agent_message(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    agent_user_id: Uuid,
    req: SendSupportMessageRequest,
) -> ApiResult<SupportMessageDto> {
    let full_access = has_full_support_access(&state.db, workspace_id, agent_user_id).await?;
    if !full_access {
        let is_collab = is_mentioned_collaborator_on_session(
            &state.db,
            workspace_id,
            session_id,
            agent_user_id,
        )
        .await?;
        if !is_collab || !req.is_internal {
            return Err(ApiError::forbidden(
                "support_agent_required",
                "仅指定客服或工作区管理员可对外回复访客",
            ));
        }
    }
    let body = trim_chars(&req.body, MAX_MESSAGE_CHARS);
    let author_name: String = sqlx::query_scalar(
        "SELECT display_name FROM users WHERE id = $1 AND deactivated_at IS NULL",
    )
    .bind(agent_user_id)
    .fetch_optional(&state.db)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::Unauthorized)?;

    let actor_is_designated_agent =
        is_workspace_support_agent(&state.db, workspace_id, agent_user_id).await?;

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let session_row = sqlx::query(
        "SELECT id, status, assignee_id, unread_for_agents, visitor_name, visitor_email,
                visitor_online, page_full, location
         FROM support_sessions
         WHERE id = $1 AND workspace_id = $2
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::NotFound)?;

    let attachments = resolve_verified_attachments_in_tx(
        &mut tx,
        workspace_id,
        session_id,
        &req.attachments,
        AttachmentBinder::Agent(agent_user_id),
    )
    .await?;
    if body.is_empty() && attachments.is_empty() {
        return Err(ApiError::bad_request(
            "support_message_empty",
            "消息内容不能为空",
        ));
    }

    let cur_assignee: Option<Uuid> = session_row.get("assignee_id");
    let cur_status: String = session_row.get("status");
    let visitor_name: String = session_row.get("visitor_name");
    let visitor_email: String = session_row.get("visitor_email");
    let visitor_online: bool = session_row.get("visitor_online");
    let page_full: String = session_row.get("page_full");
    let visitor_location: String = session_row.get("location");

    // Only designated support agents / workspace admins (`full_access`) may `@mention`
    // and grant internal-note collaborator access to non-guest workspace members.
    let mut mentioned_ids: Vec<Uuid> = Vec::new();
    if req.is_internal && full_access {
        let explicit_ids: Vec<Uuid> = req
            .mentioned_user_ids
            .iter()
            .copied()
            .filter(|uid| *uid != agent_user_id)
            .take(MAX_MENTIONS_PER_NOTE)
            .collect();
        if !explicit_ids.is_empty() {
            let valid_explicit: Vec<Uuid> = sqlx::query_scalar(
                "SELECT m.user_id
                 FROM memberships m
                 JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
                 WHERE m.workspace_id = $1
                   AND m.user_id = ANY($2::uuid[])
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'",
            )
            .bind(workspace_id)
            .bind(&explicit_ids)
            .fetch_all(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
            for uid in valid_explicit {
                if !mentioned_ids.contains(&uid) {
                    mentioned_ids.push(uid);
                }
            }
        }
        let tokens = extract_at_mention_tokens(&body);
        if !tokens.is_empty() && mentioned_ids.len() < MAX_MENTIONS_PER_NOTE {
            let by_name: Vec<Uuid> = sqlx::query_scalar(
                "SELECT m.user_id
                 FROM memberships m
                 JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
                 WHERE m.workspace_id = $1
                   AND m.deactivated_at IS NULL
                   AND m.role <> 'guest'
                   AND m.user_id <> $2
                   AND lower(btrim(u.display_name)) = ANY($3::text[])
                 LIMIT 20",
            )
            .bind(workspace_id)
            .bind(agent_user_id)
            .bind(&tokens)
            .fetch_all(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
            for uid in by_name {
                if !mentioned_ids.contains(&uid) && mentioned_ids.len() < MAX_MENTIONS_PER_NOTE {
                    mentioned_ids.push(uid);
                }
            }
        }
    }

    let sender_kind = if req.is_internal {
        SupportSenderKind::Internal
    } else {
        SupportSenderKind::Agent
    };

    let msg_id = Uuid::new_v4();
    let msg_row = sqlx::query(
        "INSERT INTO support_messages
            (id, session_id, workspace_id, sender_kind, agent_user_id, author_name, body, attachments, mentioned_user_ids, is_internal)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)
         RETURNING id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                   body, attachments, mentioned_user_ids, is_internal, created_at",
    )
    .bind(msg_id)
    .bind(session_id)
    .bind(workspace_id)
    .bind(sender_kind.as_str())
    .bind(agent_user_id)
    .bind(&author_name)
    .bind(&body)
    .bind(json!(&attachments))
    .bind(&mentioned_ids)
    .bind(req.is_internal)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    if !attachments.is_empty() {
        let att_ids: Vec<Uuid> = attachments.iter().map(|a| a.id).collect();
        sqlx::query(
            "UPDATE support_attachments
             SET message_id = $3, is_internal = $4
             WHERE workspace_id = $1
               AND session_id = $2
               AND id = ANY($5::uuid[])
               AND message_id IS NULL
               AND uploader_kind = 'agent'
               AND uploader_user_id = $6",
        )
        .bind(workspace_id)
        .bind(session_id)
        .bind(msg_id)
        .bind(req.is_internal)
        .bind(&att_ids)
        .bind(agent_user_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    }

    let msg = row_to_message_dto(&msg_row);

    // Public reply auto-claims unassigned sessions ONLY when the sender is a designated support agent.
    let next_assignee = if !req.is_internal && cur_assignee.is_none() && actor_is_designated_agent {
        Some(agent_user_id)
    } else {
        cur_assignee
    };
    let next_status = if !req.is_internal && cur_status == "resolved" {
        "open".to_string()
    } else {
        cur_status
    };
    let body_preview = if !body.is_empty() {
        trim_chars(&body, 140)
    } else if let Some(first) = attachments.first() {
        format!("[{}]", first.file_name)
    } else {
        String::new()
    };
    let preview = if req.is_internal {
        format!("[Internal] {body_preview}")
    } else {
        body_preview.clone()
    };

    let unread_after: i32 = sqlx::query_scalar(
        "UPDATE support_sessions
         SET assignee_id = $3,
             status = $4,
             unread_for_agents = CASE WHEN $7 THEN 0 ELSE unread_for_agents END,
             last_message_preview = $5,
             last_message_at = $6,
             updated_at = now()
         WHERE id = $1 AND workspace_id = $2
         RETURNING unread_for_agents",
    )
    .bind(session_id)
    .bind(workspace_id)
    .bind(next_assignee)
    .bind(&next_status)
    .bind(&preview)
    .bind(msg.created_at)
    .bind(full_access)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    broadcast_to_support_participants(
        state,
        workspace_id,
        session_id,
        &mentioned_ids,
        &json!({
            "type": "support.message_created",
            "workspace_id": workspace_id,
            "session_id": session_id,
            "message": msg,
        }),
    )
    .await;
    broadcast_to_support_participants(
        state,
        workspace_id,
        session_id,
        &mentioned_ids,
        &json!({
            "type": "support.session_upserted",
            "workspace_id": workspace_id,
            "session_id": session_id,
            "status": next_status,
            "assignee_id": next_assignee,
            "unread_count": unread_after,
        }),
    )
    .await;

    // Notify `@mentioned` teammates immediately via WS config refresh + push alert.
    if req.is_internal && !mentioned_ids.is_empty() {
        for &uid in &mentioned_ids {
            publish_ws_event(
                state,
                &json!({
                    "type": "support.config_updated",
                    "workspace_id": workspace_id,
                    "enabled": true,
                    "target_user_id": uid,
                }),
            )
            .await;
        }
        let st = state.clone();
        let vname = visitor_name.clone();
        let pbody = format!("{author_name}: {body_preview}");
        let mtargets = mentioned_ids.clone();
        tokio::spawn(async move {
            if let Err(err) = crate::push::send_support_visitor_push(
                &st,
                workspace_id,
                session_id,
                msg_id,
                &vname,
                &pbody,
                &mtargets,
                true,
            )
            .await
            {
                tracing::warn!(%workspace_id, %session_id, ?err, "support internal mention push failed");
            }
        });
    }

    // Public replies ONLY: push stripped DTO to visitor realtime stream & enqueue offline email.
    if !msg.is_internal {
        let public_msg = PublicSupportMessageDto::from(&msg);
        publish_ws_event(
            state,
            &json!({
                "type": "support.visitor_message",
                "session_id": session_id,
                "message": public_msg,
            }),
        )
        .await;

        if !visitor_online && !state.demo_sandbox_mode && is_valid_visitor_email(&visitor_email) {
            let cfg_row = sqlx::query(
                "SELECT brand_name, allowed_domains FROM workspace_support_configs WHERE workspace_id = $1",
            )
            .bind(workspace_id)
            .fetch_optional(&state.db)
            .await;
            let (brand_name, allowed_domains) = match cfg_row {
                Ok(Some(r)) => {
                    let b: String = r.get("brand_name");
                    let d_val: Value = r.get("allowed_domains");
                    let d: Vec<String> = serde_json::from_value(d_val).unwrap_or_default();
                    (b, d)
                }
                Ok(None) => (String::new(), Vec::new()),
                Err(err) => {
                    tracing::warn!(%workspace_id, ?err, "failed to load brand_name for offline mail");
                    (String::new(), Vec::new())
                }
            };

            let srv_origins = server_origins_for_state(state);
            let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
            let safe_page_url =
                sanitize_support_email_cta_url(&page_full, &allowed_domains, &srv_refs)
                    .unwrap_or_default();

            let full_mail_body = if !body.is_empty() {
                body.clone()
            } else {
                attachments
                    .iter()
                    .map(|a| format!("[{}]", a.file_name))
                    .collect::<Vec<_>>()
                    .join(" ")
            };

            if let Err(err) = enqueue_support_offline_reply_mail(
                state,
                workspace_id,
                session_id,
                &visitor_email,
                &visitor_name,
                &brand_name,
                &author_name,
                &full_mail_body,
                &safe_page_url,
                &visitor_location,
            )
            .await
            {
                tracing::warn!(%workspace_id, %session_id, ?err, "failed to enqueue support offline reply mail");
            }
        }
    }

    Ok(msg)
}

pub async fn delete_session(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<usize> {
    let role = crate::db::workspace_role(&state.db, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let exists: Option<Uuid> = sqlx::query_scalar(
        "SELECT id FROM support_sessions WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(session_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;
    if exists.is_none() {
        return Err(ApiError::NotFound);
    }

    let att_rows = sqlx::query(
        "SELECT id, storage_key, storage_backend, storage_endpoint, storage_bucket
         FROM support_attachments
         WHERE workspace_id = $1 AND session_id = $2
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(session_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;
    let enqueued = att_rows.len();
    for r in att_rows {
        let id: Uuid = r.get("id");
        let key: String = r.get("storage_key");
        let backend: Option<String> = r.get("storage_backend");
        let endpoint: Option<String> = r.get("storage_endpoint");
        let bucket: Option<String> = r.get("storage_bucket");
        sqlx::query(
            "INSERT INTO deleted_storage_objects
                (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(id)
        .bind(&key)
        .bind(&backend)
        .bind(&endpoint)
        .bind(&bucket)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    }

    sqlx::query("DELETE FROM support_attachments WHERE workspace_id = $1 AND session_id = $2")
        .bind(workspace_id)
        .bind(session_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    sqlx::query("DELETE FROM support_sessions WHERE id = $1 AND workspace_id = $2")
        .bind(session_id)
        .bind(workspace_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    tx.commit().await.map_err(anyhow::Error::from)?;
    if enqueued > 0 {
        crate::files::spawn_deleted_storage_object_flush(state.clone());
    }
    Ok(enqueued)
}

pub async fn update_session(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    actor_id: Uuid,
    req: UpdateSupportSessionRequest,
) -> ApiResult<SupportSessionDto> {
    require_support_access(&state.db, workspace_id, actor_id).await?;

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let cur = sqlx::query(
        "SELECT status, assignee_id, unread_for_agents, tags
         FROM support_sessions
         WHERE id = $1 AND workspace_id = $2
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::NotFound)?;

    let next_status = req
        .status
        .map(SupportSessionStatus::as_str)
        .map(str::to_string)
        .unwrap_or_else(|| cur.get("status"));
    let next_assignee: Option<Uuid> = match req.assignee_id {
        Some(Some(uid)) => {
            let valid: bool = sqlx::query_scalar(
                "SELECT EXISTS(
                    SELECT 1 FROM workspace_support_agents a
                    JOIN memberships m ON m.workspace_id = a.workspace_id
                                      AND m.user_id = a.user_id
                                      AND m.deactivated_at IS NULL
                                      AND m.role <> 'guest'
                    JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
                    WHERE a.workspace_id = $1 AND a.user_id = $2
                )",
            )
            .bind(workspace_id)
            .bind(uid)
            .fetch_one(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
            if !valid {
                return Err(ApiError::bad_request(
                    "support_assignee_not_agent",
                    "目标成员不是当前工作区的指定客服",
                ));
            }
            Some(uid)
        }
        Some(None) => None,
        None => cur.get("assignee_id"),
    };
    let next_unread: i32 = if next_status == "resolved" {
        0
    } else {
        cur.get("unread_for_agents")
    };
    let next_tags: Value = match req.tags {
        Some(list) => {
            let clean: Vec<String> = list
                .into_iter()
                .map(|t| trim_chars(&t, 32))
                .filter(|t| !t.is_empty())
                .take(MAX_TAGS)
                .collect();
            json!(clean)
        }
        None => cur.get("tags"),
    };

    let updated = sqlx::query(
        "UPDATE support_sessions
         SET status = $3,
             assignee_id = $4,
             unread_for_agents = $5,
             tags = $6,
             updated_at = now()
         WHERE id = $1 AND workspace_id = $2
         RETURNING id, workspace_id, visitor_name, visitor_email, verified, status,
                   assignee_id, unread_for_agents, visitor_online, current_page, page_full,
                   referrer, device, location, tags, page_trail, last_message_preview,
                   last_message_at, created_at",
    )
    .bind(session_id)
    .bind(workspace_id)
    .bind(&next_status)
    .bind(next_assignee)
    .bind(next_unread)
    .bind(&next_tags)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    let dto = row_to_session_dto(&updated);
    broadcast_to_support_participants(
        state,
        workspace_id,
        dto.id,
        &[],
        &json!({
            "type": "support.session_upserted",
            "workspace_id": workspace_id,
            "session_id": dto.id,
            "status": dto.status.as_str(),
            "assignee_id": dto.assignee_id,
            "unread_count": dto.unread_count,
        }),
    )
    .await;

    Ok(dto)
}

// ============================================================================
// Public Visitor Widget Operations
// ============================================================================

pub struct LoadedPublicSiteConfig {
    pub workspace_id: Uuid,
    pub enabled: bool,
    pub hmac_secret: String,
    pub routing_mode: SupportRoutingMode,
    pub primary_agent_id: Option<Uuid>,
    pub allowed_domains: Vec<String>,
    pub public_dto: PublicSupportWidgetConfigDto,
}

pub async fn load_public_site_config(
    state: &AppState,
    site_key: &str,
) -> ApiResult<Option<LoadedPublicSiteConfig>> {
    let key = site_key.trim();
    if key.is_empty() || key.len() > 128 {
        return Ok(None);
    }
    let Some(row) = sqlx::query(
        "SELECT c.workspace_id, c.enabled, c.hmac_secret_enc, c.brand_name, c.greeting,
                c.response_hint, c.position, c.require_prechat, c.custom_launcher,
                c.style_preset, c.custom_css, c.allowed_domains, c.routing_mode,
                c.primary_agent_id
         FROM workspace_support_configs c
         JOIN workspaces w ON w.id = c.workspace_id
         WHERE c.site_key = $1 AND w.suspended_at IS NULL",
    )
    .bind(key)
    .fetch_optional(&state.db)
    .await
    .map_err(anyhow::Error::from)?
    else {
        return Ok(None);
    };

    let workspace_id: Uuid = row.get("workspace_id");
    let enabled: bool = row.get("enabled");

    if !enabled {
        // Never leak workspace `allowed_domains` when Live Support is disabled.
        return Ok(Some(LoadedPublicSiteConfig {
            workspace_id,
            enabled: false,
            hmac_secret: String::new(),
            routing_mode: SupportRoutingMode::Single,
            primary_agent_id: None,
            allowed_domains: Vec::new(),
            public_dto: PublicSupportWidgetConfigDto {
                enabled: false,
                brand_name: String::new(),
                greeting: String::new(),
                response_hint: String::new(),
                position: SupportWidgetPosition::Right,
                require_prechat: true,
                custom_launcher: false,
                style_preset: "oarchat".to_string(),
                custom_css: String::new(),
                any_agent_online: false,
                agents: Vec::new(),
            },
        }));
    }

    let allowed_domains_val: Value = row.get("allowed_domains");
    let allowed_domains: Vec<String> =
        serde_json::from_value(allowed_domains_val).unwrap_or_default();
    let hmac_enc: Vec<u8> = row.get("hmac_secret_enc");
    let hmac_secret = decrypt_hmac_secret(state, workspace_id, &hmac_enc)?;

    let agent_rows = sqlx::query(
        "SELECT u.display_name, a.duty_online
         FROM workspace_support_agents a
         JOIN memberships m ON m.workspace_id = a.workspace_id
                           AND m.user_id = a.user_id
                           AND m.deactivated_at IS NULL
                           AND m.role <> 'guest'
         JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
         WHERE a.workspace_id = $1
         ORDER BY a.created_at ASC
         LIMIT 8",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await
    .map_err(anyhow::Error::from)?;

    let agents: Vec<PublicSupportAgentSummaryDto> = agent_rows
        .into_iter()
        .map(|r| PublicSupportAgentSummaryDto {
            display_name: r.get("display_name"),
            online: r.get("duty_online"),
        })
        .collect();
    let any_agent_online = agents.iter().any(|a| a.online);
    let raw_css: String = row.get("custom_css");

    Ok(Some(LoadedPublicSiteConfig {
        workspace_id,
        enabled: true,
        hmac_secret,
        routing_mode: SupportRoutingMode::from_db(row.get::<String, _>("routing_mode").as_str()),
        primary_agent_id: row.get("primary_agent_id"),
        allowed_domains,
        public_dto: PublicSupportWidgetConfigDto {
            enabled: true,
            brand_name: row.get("brand_name"),
            greeting: row.get("greeting"),
            response_hint: row.get("response_hint"),
            position: SupportWidgetPosition::from_db(row.get::<String, _>("position").as_str()),
            require_prechat: row.get("require_prechat"),
            custom_launcher: row.get("custom_launcher"),
            style_preset: row.get("style_preset"),
            custom_css: sanitize_custom_css(&raw_css),
            any_agent_online,
            agents,
        },
    }))
}

pub async fn allowed_domains_for_session(
    pool: &PgPool,
    session_id: Uuid,
) -> ApiResult<Option<Vec<String>>> {
    // Keep returning allowed_domains even when `c.enabled = FALSE` (while workspace is active)
    // so authorized host origins can read `403 support_disabled` error responses via CORS.
    let raw: Option<Value> = sqlx::query_scalar(
        "SELECT c.allowed_domains
         FROM support_sessions s
         JOIN workspace_support_configs c ON c.workspace_id = s.workspace_id
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         WHERE s.id = $1",
    )
    .bind(session_id)
    .fetch_optional(pool)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(raw.map(|v| serde_json::from_value(v).unwrap_or_default()))
}

pub async fn any_enabled_workspace_allows_host(pool: &PgPool, host: &str) -> ApiResult<bool> {
    let h = host.trim().to_ascii_lowercase();
    if h.is_empty() {
        return Ok(false);
    }
    let matched: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM workspace_support_configs c
            JOIN workspaces w ON w.id = c.workspace_id AND w.suspended_at IS NULL
            CROSS JOIN LATERAL jsonb_array_elements_text(c.allowed_domains) AS elem(rule)
            WHERE c.enabled = TRUE
              AND (
                  lower(btrim(elem.rule)) = '*'
                  OR lower(btrim(elem.rule)) = $1
                  OR (
                      lower(btrim(elem.rule)) LIKE '*.%'
                      AND (
                          $1 = substr(lower(btrim(elem.rule)), 3)
                          OR (
                              length($1) > length(substr(lower(btrim(elem.rule)), 2))
                              AND right($1, length(substr(lower(btrim(elem.rule)), 2))) = substr(lower(btrim(elem.rule)), 2)
                          )
                      )
                  )
              )
        )",
    )
    .bind(&h)
    .fetch_one(pool)
    .await
    .map_err(anyhow::Error::from)?;
    Ok(matched)
}

fn verified_ext_advisory_lock_key(workspace_id: Uuid, external_id: &str) -> i64 {
    let mut h = Sha256::new();
    h.update(b"oarchat-support-verified-ext-v1:");
    h.update(workspace_id.as_bytes());
    h.update(b":");
    h.update(external_id.as_bytes());
    let digest = h.finalize();
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(bytes)
}

async fn pick_assignee_for_new_session_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    cfg: &LoadedPublicSiteConfig,
) -> ApiResult<Option<Uuid>> {
    match cfg.routing_mode {
        SupportRoutingMode::Pool => Ok(None),
        SupportRoutingMode::Single => {
            if let Some(pid) = cfg.primary_agent_id
                && is_workspace_support_agent(&mut **tx, cfg.workspace_id, pid).await?
            {
                return Ok(Some(pid));
            }
            let online: Option<Uuid> = sqlx::query_scalar(
                "SELECT a.user_id
                 FROM workspace_support_agents a
                 JOIN workspaces w ON w.id = a.workspace_id AND w.suspended_at IS NULL
                 JOIN memberships m ON m.workspace_id = a.workspace_id
                                   AND m.user_id = a.user_id
                                   AND m.deactivated_at IS NULL
                                   AND m.role <> 'guest'
                 JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
                 WHERE a.workspace_id = $1
                 ORDER BY a.duty_online DESC, a.created_at ASC
                 LIMIT 1",
            )
            .bind(cfg.workspace_id)
            .fetch_optional(&mut **tx)
            .await
            .map_err(anyhow::Error::from)?;
            Ok(online)
        }
        SupportRoutingMode::RoundRobin => {
            let mut candidates: Vec<Uuid> = sqlx::query_scalar(
                "SELECT a.user_id
                 FROM workspace_support_agents a
                 JOIN workspaces w ON w.id = a.workspace_id AND w.suspended_at IS NULL
                 JOIN memberships m ON m.workspace_id = a.workspace_id
                                   AND m.user_id = a.user_id
                                   AND m.deactivated_at IS NULL
                                   AND m.role <> 'guest'
                 JOIN users u ON u.id = a.user_id AND u.deactivated_at IS NULL
                 WHERE a.workspace_id = $1 AND a.duty_online = TRUE
                 ORDER BY a.created_at ASC",
            )
            .bind(cfg.workspace_id)
            .fetch_all(&mut **tx)
            .await
            .map_err(anyhow::Error::from)?;
            if candidates.is_empty() {
                candidates = designated_agent_ids(&mut **tx, cfg.workspace_id).await?;
            }
            if candidates.is_empty() {
                return Ok(None);
            }
            let cursor: i64 = sqlx::query_scalar(
                "UPDATE workspace_support_configs
                 SET rr_cursor = rr_cursor + 1
                 WHERE workspace_id = $1
                 RETURNING rr_cursor - 1",
            )
            .bind(cfg.workspace_id)
            .fetch_one(&mut **tx)
            .await
            .map_err(anyhow::Error::from)?;
            let idx = (cursor.max(0) as usize) % candidates.len();
            Ok(Some(candidates[idx]))
        }
    }
}

pub async fn create_public_session(
    state: &AppState,
    origin_or_referer: Option<&str>,
    req: CreateSupportSessionRequest,
) -> ApiResult<(CreateSupportSessionResponse, Vec<String>)> {
    let Some(cfg) = load_public_site_config(state, &req.site_key).await? else {
        return Err(ApiError::NotFound);
    };
    create_public_session_with_cfg(state, cfg, origin_or_referer, req).await
}

pub async fn create_public_session_with_cfg(
    state: &AppState,
    cfg: LoadedPublicSiteConfig,
    origin_or_referer: Option<&str>,
    req: CreateSupportSessionRequest,
) -> ApiResult<(CreateSupportSessionResponse, Vec<String>)> {
    if !cfg.enabled {
        return Err(ApiError::forbidden(
            "support_disabled",
            "该工作区未启用在线客服",
        ));
    }
    let srv_origins = server_origins_for_state(state);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    if !origin_matches_allowed_domains(
        &cfg.allowed_domains,
        origin_or_referer,
        &srv_refs,
        state.is_deployed_env(),
    ) {
        return Err(ApiError::forbidden(
            "support_domain_not_allowed",
            "当前网站域名不在客服允许嵌入的白名单内",
        ));
    }

    let raw_ext_id = req
        .external_id
        .as_deref()
        .map(|s| trim_chars(s, 128))
        .filter(|s| !s.is_empty());
    let verified = match (raw_ext_id.as_deref(), req.identity_hash.as_deref()) {
        (Some(eid), Some(h)) => verify_visitor_identity_hmac(&cfg.hmac_secret, eid, h),
        _ => false,
    };
    // Critical security invariant: NEVER persist unverified `visitor_external_id`.
    let verified_ext_id: Option<&str> = if verified {
        raw_ext_id.as_deref()
    } else {
        None
    };

    let visitor_name = trim_chars(&req.visitor_name, 80);
    let visitor_email = trim_chars(&req.visitor_email, 254).to_ascii_lowercase();

    if cfg.public_dto.require_prechat && !verified {
        if visitor_name.is_empty() {
            return Err(ApiError::bad_request(
                "support_visitor_name_required",
                "请先填写您的姓名或称呼",
            ));
        }
        if !is_valid_visitor_email(&visitor_email) {
            return Err(ApiError::bad_request(
                "support_visitor_email_invalid",
                "请填写有效的电子邮箱地址",
            ));
        }
    } else if !visitor_email.is_empty() && !is_valid_visitor_email(&visitor_email) {
        return Err(ApiError::bad_request(
            "support_visitor_email_invalid",
            "请填写有效的电子邮箱地址",
        ));
    }

    let current_page = {
        let p = trim_chars(&req.current_page, 200);
        if p.is_empty() { "/".to_string() } else { p }
    };
    let page_full = sanitize_support_email_cta_url(&req.page_full, &cfg.allowed_domains, &srv_refs)
        .unwrap_or_default();
    let referrer = trim_chars(&req.referrer, 200);
    let device = trim_chars(&req.device, 120);
    let location = trim_chars(&req.location, 80);
    let initial_msg = trim_chars(&req.initial_message, MAX_MESSAGE_CHARS);

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, cfg.workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, cfg.workspace_id).await?;

    // Serialize concurrent verified `identify()` upgrades/creations for the same `(workspace_id, eid)`
    // so anonymous-to-verified upgrades never hit a raw `23505` unique index violation.
    if let Some(eid) = verified_ext_id {
        let lock_key = verified_ext_advisory_lock_key(cfg.workspace_id, eid);
        sqlx::query("SELECT pg_advisory_xact_lock($1)")
            .bind(lock_key)
            .execute(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
    }
    // Preserve global lock order (`workspace_support_configs` BEFORE `support_sessions`,
    // matching `set_workspace_support_agent`) whenever RoundRobin may update `rr_cursor`.
    if cfg.routing_mode == SupportRoutingMode::RoundRobin {
        sqlx::query(
            "SELECT 1 FROM workspace_support_configs WHERE workspace_id = $1 FOR NO KEY UPDATE",
        )
        .bind(cfg.workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    }

    // Securely resume/reopen an existing session when either:
    // (1) caller provides a valid same-browser `resume_session_id` + `resume_visitor_token`, or
    // (2) caller proves identity via HMAC-verified `external_id` (`AND verified = TRUE`).
    let mut existing_session: Option<(Uuid, String, Option<Uuid>, bool, bool)> = None;
    let mut rotated_token_session: Option<(Uuid, String)> = None;

    if let (Some(resume_id), Some(resume_tok)) = (
        req.resume_session_id,
        req.resume_visitor_token
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty()),
    ) {
        let resume_hash = hash_visitor_token(resume_tok);
        if let Some(row) = sqlx::query(
            "SELECT id, assignee_id, verified, visitor_external_id
             FROM support_sessions
             WHERE id = $1 AND workspace_id = $2 AND visitor_token_hash = $3
             FOR UPDATE",
        )
        .bind(resume_id)
        .bind(cfg.workspace_id)
        .bind(&resume_hash)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?
        {
            let prev_ext: Option<String> = row.get("visitor_external_id");
            let prev_verified: bool = row.get("verified");
            // Do not merge a verified session for user A into verified user B.
            let compatible = match (verified_ext_id, prev_ext.as_deref()) {
                (Some(new_e), Some(old_e)) => new_e == old_e,
                _ => true,
            };
            if compatible {
                existing_session = Some((
                    row.get("id"),
                    resume_tok.to_string(),
                    row.get("assignee_id"),
                    prev_verified,
                    false,
                ));
            }
        }
    }

    if existing_session.is_none()
        && let Some(eid) = verified_ext_id
        && let Some(row) = sqlx::query(
            "SELECT id, assignee_id, verified
             FROM support_sessions
             WHERE workspace_id = $1 AND visitor_external_id = $2 AND verified = TRUE
             FOR UPDATE",
        )
        .bind(cfg.workspace_id)
        .bind(eid)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?
    {
        // New device / fresh login with valid HMAC: rotate visitor token & kick any old WS.
        let fresh_token = random_prefixed_hex("oc_vis_", 24);
        let fresh_hash = hash_visitor_token(&fresh_token);
        let existing_id: Uuid = row.get("id");
        sqlx::query(
            "UPDATE support_sessions
             SET visitor_token_hash = $2, updated_at = now()
             WHERE id = $1",
        )
        .bind(existing_id)
        .bind(&fresh_hash)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        rotated_token_session = Some((existing_id, fresh_hash));
        existing_session = Some((
            existing_id,
            fresh_token,
            row.get("assignee_id"),
            row.get("verified"),
            true,
        ));
    }

    // If an existing anonymous same-browser session is being upgraded via verified `identify()`,
    // check whether a canonical verified session ALREADY exists for `verified_ext_id` so we
    // never violate the unique index or split history.
    if let Some((cur_id, _, _, cur_verified, _)) = &existing_session
        && !*cur_verified
        && let Some(eid) = verified_ext_id
        && let Some(canon) = sqlx::query(
            "SELECT id, assignee_id, verified
             FROM support_sessions
             WHERE workspace_id = $1 AND visitor_external_id = $2 AND verified = TRUE AND id <> $3
             FOR UPDATE",
        )
        .bind(cfg.workspace_id)
        .bind(eid)
        .bind(*cur_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?
    {
        let fresh_token = random_prefixed_hex("oc_vis_", 24);
        let fresh_hash = hash_visitor_token(&fresh_token);
        let canon_id: Uuid = canon.get("id");
        sqlx::query(
            "UPDATE support_sessions
             SET visitor_token_hash = $2, updated_at = now()
             WHERE id = $1",
        )
        .bind(canon_id)
        .bind(&fresh_hash)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        rotated_token_session = Some((canon_id, fresh_hash));
        existing_session = Some((
            canon_id,
            fresh_token,
            canon.get("assignee_id"),
            canon.get("verified"),
            true,
        ));
    }

    if existing_session.is_none() {
        // Attempt atomic insert for new session. On concurrent verified `identify()` race against
        // `support_sessions_ws_verified_ext_uidx`, fall back to resuming the canonical row.
        let visitor_token = random_prefixed_hex("oc_vis_", 24);
        let token_hash = hash_visitor_token(&visitor_token);
        let assignee_id = pick_assignee_for_new_session_in_tx(&mut tx, &cfg).await?;

        let now = Utc::now();
        let now_hhmm = now.format("%H:%M").to_string();
        let trail = json!([SupportPageTrailItem {
            path: current_page.clone(),
            time: now_hhmm,
            current: true,
        }]);
        let mut tags: Vec<String> = Vec::new();
        if verified {
            tags.push("已验证".to_string());
        } else if !visitor_email.is_empty() {
            tags.push("官网留资".to_string());
        }

        let session_id = Uuid::new_v4();
        let has_initial = !initial_msg.is_empty();
        let preview = if has_initial {
            trim_chars(&initial_msg, 140)
        } else {
            "发起了在线咨询".to_string()
        };

        let inserted = sqlx::query(
            "INSERT INTO support_sessions
                (id, workspace_id, visitor_token_hash, visitor_external_id, visitor_name,
                 visitor_email, verified, status, assignee_id, unread_for_agents,
                 visitor_online, current_page, page_full, referrer, device, location,
                 tags, page_trail, last_message_preview, last_message_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, 'open', $8, $9, TRUE, $10, $11, $12, $13, $14, $15, $16, $17, $18)
             ON CONFLICT (workspace_id, visitor_external_id)
                 WHERE verified = TRUE AND visitor_external_id IS NOT NULL
             DO NOTHING",
        )
        .bind(session_id)
        .bind(cfg.workspace_id)
        .bind(&token_hash)
        .bind(verified_ext_id)
        .bind(&visitor_name)
        .bind(&visitor_email)
        .bind(verified)
        .bind(assignee_id)
        .bind(if has_initial { 1i32 } else { 0i32 })
        .bind(&current_page)
        .bind(&page_full)
        .bind(&referrer)
        .bind(&device)
        .bind(&location)
        .bind(json!(tags))
        .bind(&trail)
        .bind(&preview)
        .bind(now)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;

        if inserted.rows_affected() == 1 {
            let mut created_messages: Vec<PublicSupportMessageDto> = Vec::new();
            let mut broadcast_msg: Option<SupportMessageDto> = None;
            if has_initial {
                let msg_id = Uuid::new_v4();
                let row = sqlx::query(
                    "INSERT INTO support_messages
                        (id, session_id, workspace_id, sender_kind, agent_user_id, author_name, body, is_internal)
                     VALUES ($1, $2, $3, 'visitor', NULL, $4, $5, FALSE)
                     RETURNING id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                               body, attachments, mentioned_user_ids, is_internal, created_at",
                )
                .bind(msg_id)
                .bind(session_id)
                .bind(cfg.workspace_id)
                .bind(&visitor_name)
                .bind(&initial_msg)
                .fetch_one(&mut *tx)
                .await
                .map_err(anyhow::Error::from)?;
                let msg = row_to_message_dto(&row);
                created_messages.push(PublicSupportMessageDto::from(&msg));
                broadcast_msg = Some(msg);
            }
            tx.commit().await.map_err(anyhow::Error::from)?;

            if let Some(msg) = broadcast_msg {
                broadcast_to_support_participants(
                    state,
                    cfg.workspace_id,
                    session_id,
                    &[],
                    &json!({
                        "type": "support.message_created",
                        "workspace_id": cfg.workspace_id,
                        "session_id": session_id,
                        "message": msg,
                    }),
                )
                .await;
                notify_agents_push(
                    state,
                    cfg.workspace_id,
                    session_id,
                    msg.id,
                    &visitor_name,
                    &initial_msg,
                    assignee_id,
                )
                .await;
            }
            broadcast_to_support_participants(
                state,
                cfg.workspace_id,
                session_id,
                &[],
                &json!({
                    "type": "support.session_upserted",
                    "workspace_id": cfg.workspace_id,
                    "session_id": session_id,
                    "status": "open",
                    "assignee_id": assignee_id,
                    "unread_count": if has_initial { 1 } else { 0 },
                    "visitor_online": true,
                    "current_page": current_page,
                }),
            )
            .await;

            return Ok((
                CreateSupportSessionResponse {
                    session_id,
                    visitor_token,
                    visitor_name,
                    visitor_email,
                    verified,
                    messages: created_messages,
                },
                cfg.allowed_domains,
            ));
        }

        // Lost race to another concurrent verified `identify()` -> resume canonical session.
        if let Some(eid) = verified_ext_id
            && let Some(row) = sqlx::query(
                "SELECT id, assignee_id, verified
                 FROM support_sessions
                 WHERE workspace_id = $1 AND visitor_external_id = $2 AND verified = TRUE
                 FOR UPDATE",
            )
            .bind(cfg.workspace_id)
            .bind(eid)
            .fetch_optional(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?
        {
            let existing_id: Uuid = row.get("id");
            sqlx::query(
                "UPDATE support_sessions
                 SET visitor_token_hash = $2, updated_at = now()
                 WHERE id = $1",
            )
            .bind(existing_id)
            .bind(&token_hash)
            .execute(&mut *tx)
            .await
            .map_err(anyhow::Error::from)?;
            rotated_token_session = Some((existing_id, token_hash));
            existing_session = Some((
                existing_id,
                visitor_token,
                row.get("assignee_id"),
                row.get("verified"),
                true,
            ));
        }
    }

    let (session_id, visitor_token, cur_assignee, prev_verified, _was_rotated) =
        existing_session
            .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("session resolution failed")))?;

    let next_verified = verified || prev_verified;
    let has_initial = !initial_msg.is_empty();
    let assignee_still_valid = match cur_assignee {
        Some(aid) => is_workspace_support_agent(&mut *tx, cfg.workspace_id, aid).await?,
        None => false,
    };
    let next_assignee = if assignee_still_valid {
        cur_assignee
    } else {
        pick_assignee_for_new_session_in_tx(&mut tx, &cfg).await?
    };

    let updated_row = sqlx::query(
        "UPDATE support_sessions
         SET visitor_name = CASE WHEN $2 <> '' THEN $2 ELSE visitor_name END,
             visitor_email = CASE WHEN $3 <> '' THEN $3 ELSE visitor_email END,
             visitor_external_id = COALESCE($4, visitor_external_id),
             verified = $5,
             status = 'open',
             assignee_id = $6,
             unread_for_agents = unread_for_agents + CASE WHEN $10 THEN 1 ELSE 0 END,
             visitor_online = TRUE,
             current_page = $7,
             page_full = CASE WHEN $8 <> '' THEN $8 ELSE page_full END,
             last_message_preview = CASE WHEN $9 <> '' THEN $9 ELSE last_message_preview END,
             last_message_at = CASE WHEN $10 THEN now() ELSE last_message_at END,
             updated_at = now()
         WHERE id = $1 AND workspace_id = $11
         RETURNING visitor_name, visitor_email, unread_for_agents",
    )
    .bind(session_id)
    .bind(&visitor_name)
    .bind(&visitor_email)
    .bind(verified_ext_id)
    .bind(next_verified)
    .bind(next_assignee)
    .bind(&current_page)
    .bind(&page_full)
    .bind(if has_initial {
        trim_chars(&initial_msg, 140)
    } else {
        String::new()
    })
    .bind(has_initial)
    .bind(cfg.workspace_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    let eff_name: String = updated_row.get("visitor_name");
    let eff_email: String = updated_row.get("visitor_email");
    let next_unread: i32 = updated_row.get("unread_for_agents");

    let mut broadcast_msg: Option<SupportMessageDto> = None;
    if has_initial {
        let msg_id = Uuid::new_v4();
        let row = sqlx::query(
            "INSERT INTO support_messages
                (id, session_id, workspace_id, sender_kind, agent_user_id, author_name, body, is_internal)
             VALUES ($1, $2, $3, 'visitor', NULL, $4, $5, FALSE)
             RETURNING id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                       body, attachments, mentioned_user_ids, is_internal, created_at",
        )
        .bind(msg_id)
        .bind(session_id)
        .bind(cfg.workspace_id)
        .bind(&eff_name)
        .bind(&initial_msg)
        .fetch_one(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        broadcast_msg = Some(row_to_message_dto(&row));
    }

    let msg_rows = sqlx::query(
        "SELECT id, session_id, sender_kind, author_name, body, attachments, created_at
         FROM (
             SELECT id, session_id, sender_kind, author_name, body, attachments, created_at
             FROM support_messages
             WHERE session_id = $1 AND is_internal = FALSE
             ORDER BY created_at DESC, id DESC
             LIMIT 500
         ) sub
         ORDER BY created_at ASC, id ASC",
    )
    .bind(session_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    if let Some((rot_sid, rot_hash)) = rotated_token_session {
        publish_ws_event(
            state,
            &json!({
                "type": "support.visitor_token_rotated",
                "session_id": rot_sid,
                "new_token_hash": rot_hash,
            }),
        )
        .await;
    }
    if let Some(msg) = broadcast_msg {
        broadcast_to_support_participants(
            state,
            cfg.workspace_id,
            session_id,
            &[],
            &json!({
                "type": "support.message_created",
                "workspace_id": cfg.workspace_id,
                "session_id": session_id,
                "message": msg,
            }),
        )
        .await;
        notify_agents_push(
            state,
            cfg.workspace_id,
            session_id,
            msg.id,
            &eff_name,
            &initial_msg,
            next_assignee,
        )
        .await;
    }
    broadcast_to_support_participants(
        state,
        cfg.workspace_id,
        session_id,
        &[],
        &json!({
            "type": "support.session_upserted",
            "workspace_id": cfg.workspace_id,
            "session_id": session_id,
            "status": "open",
            "assignee_id": next_assignee,
            "unread_count": next_unread,
            "visitor_online": true,
            "current_page": current_page,
        }),
    )
    .await;

    Ok((
        CreateSupportSessionResponse {
            session_id,
            visitor_token,
            visitor_name: eff_name,
            visitor_email: eff_email,
            verified: next_verified,
            messages: msg_rows.iter().map(row_to_public_message_dto).collect(),
        },
        cfg.allowed_domains,
    ))
}

pub struct AuthenticatedVisitorSession {
    pub workspace_id: Uuid,
    pub visitor_name: String,
    pub visitor_email: String,
    pub status: SupportSessionStatus,
    pub assignee_id: Option<Uuid>,
    pub allowed_domains: Vec<String>,
    pub token_hash: String,
}

pub async fn authenticate_visitor_session(
    pool: &PgPool,
    session_id: Uuid,
    visitor_token: &str,
) -> ApiResult<AuthenticatedVisitorSession> {
    if visitor_token.trim().is_empty() {
        return Err(ApiError::Unauthorized);
    }
    let token_hash = hash_visitor_token(visitor_token);
    let row = sqlx::query(
        "SELECT s.workspace_id, s.visitor_name, s.visitor_email, s.status, s.assignee_id,
                c.enabled, c.allowed_domains
         FROM support_sessions s
         JOIN workspace_support_configs c ON c.workspace_id = s.workspace_id
         JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
         WHERE s.id = $1 AND s.visitor_token_hash = $2",
    )
    .bind(session_id)
    .bind(&token_hash)
    .fetch_optional(pool)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::Unauthorized)?;

    let enabled: bool = row.get("enabled");
    if !enabled {
        return Err(ApiError::forbidden(
            "support_disabled",
            "该工作区已关闭在线客服",
        ));
    }
    let allowed_domains_val: Value = row.get("allowed_domains");
    let allowed_domains: Vec<String> =
        serde_json::from_value(allowed_domains_val).unwrap_or_default();

    Ok(AuthenticatedVisitorSession {
        workspace_id: row.get("workspace_id"),
        visitor_name: row.get("visitor_name"),
        visitor_email: row.get("visitor_email"),
        status: SupportSessionStatus::from_db(row.get::<String, _>("status").as_str()),
        assignee_id: row.get("assignee_id"),
        allowed_domains,
        token_hash,
    })
}

pub fn assert_public_origin_allowed(
    state: &AppState,
    allowed_domains: &[String],
    origin_or_referer: Option<&str>,
) -> ApiResult<()> {
    let srv_origins = server_origins_for_state(state);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    if origin_matches_allowed_domains(
        allowed_domains,
        origin_or_referer,
        &srv_refs,
        state.is_deployed_env(),
    ) {
        Ok(())
    } else {
        Err(ApiError::forbidden(
            "support_domain_not_allowed",
            "当前网站域名不在客服允许嵌入的白名单内",
        ))
    }
}

/// Strictly returns ONLY public stripped messages (`AND is_internal = FALSE`) for a visitor session.
pub async fn list_public_messages(
    state: &AppState,
    session_id: Uuid,
    visitor_token: &str,
    origin_or_referer: Option<&str>,
) -> ApiResult<(PublicSupportMessagesResponse, Vec<String>)> {
    let vis = authenticate_visitor_session(&state.db, session_id, visitor_token).await?;
    assert_public_origin_allowed(state, &vis.allowed_domains, origin_or_referer)?;

    let rows = sqlx::query(
        "SELECT id, session_id, sender_kind, author_name, body, attachments, created_at
         FROM (
             SELECT id, session_id, sender_kind, author_name, body, attachments, created_at
             FROM support_messages
             WHERE session_id = $1 AND is_internal = FALSE
             ORDER BY created_at DESC, id DESC
             LIMIT 500
         ) sub
         ORDER BY created_at ASC, id ASC",
    )
    .bind(session_id)
    .fetch_all(&state.db)
    .await
    .map_err(anyhow::Error::from)?;

    Ok((
        PublicSupportMessagesResponse {
            session_id,
            visitor_name: vis.visitor_name,
            visitor_email: vis.visitor_email,
            status: vis.status,
            messages: rows.iter().map(row_to_public_message_dto).collect(),
        },
        vis.allowed_domains,
    ))
}

pub async fn send_public_visitor_message(
    state: &AppState,
    session_id: Uuid,
    visitor_token: &str,
    origin_or_referer: Option<&str>,
    req: PublicSupportMessageRequest,
) -> ApiResult<(PublicSupportMessageDto, Vec<String>)> {
    let vis = authenticate_visitor_session(&state.db, session_id, visitor_token).await?;
    assert_public_origin_allowed(state, &vis.allowed_domains, origin_or_referer)?;

    let body = trim_chars(&req.body, MAX_MESSAGE_CHARS);
    let next_page = trim_chars(&req.current_page, 200);
    let srv_origins = server_origins_for_state(state);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    let next_full = sanitize_support_email_cta_url(&req.page_full, &vis.allowed_domains, &srv_refs)
        .unwrap_or_default();

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, vis.workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, vis.workspace_id).await?;
    let sess_row = sqlx::query(
        "SELECT page_trail, assignee_id FROM support_sessions WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(session_id)
    .bind(vis.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::NotFound)?;

    let attachments = resolve_verified_attachments_in_tx(
        &mut tx,
        vis.workspace_id,
        session_id,
        &req.attachments,
        AttachmentBinder::Visitor,
    )
    .await?;
    if body.is_empty() && attachments.is_empty() {
        return Err(ApiError::bad_request(
            "support_message_empty",
            "消息内容不能为空",
        ));
    }

    let msg_id = Uuid::new_v4();
    let row = sqlx::query(
        "INSERT INTO support_messages
            (id, session_id, workspace_id, sender_kind, agent_user_id, author_name, body, attachments, is_internal)
         VALUES ($1, $2, $3, 'visitor', NULL, $4, $5, $6, FALSE)
         RETURNING id, session_id, workspace_id, sender_kind, agent_user_id, author_name,
                   body, attachments, mentioned_user_ids, is_internal, created_at",
    )
    .bind(msg_id)
    .bind(session_id)
    .bind(vis.workspace_id)
    .bind(&vis.visitor_name)
    .bind(&body)
    .bind(json!(&attachments))
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    if !attachments.is_empty() {
        let att_ids: Vec<Uuid> = attachments.iter().map(|a| a.id).collect();
        sqlx::query(
            "UPDATE support_attachments
             SET message_id = $3, is_internal = FALSE
             WHERE workspace_id = $1
               AND session_id = $2
               AND id = ANY($4::uuid[])
               AND message_id IS NULL
               AND uploader_kind = 'visitor'",
        )
        .bind(vis.workspace_id)
        .bind(session_id)
        .bind(msg_id)
        .bind(&att_ids)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
    }

    let msg = row_to_message_dto(&row);
    let preview = if !body.is_empty() {
        trim_chars(&body, 140)
    } else if let Some(first) = attachments.first() {
        format!("[{}]", first.file_name)
    } else {
        String::new()
    };

    let existing_trail_val: Value = sess_row.get("page_trail");
    let assignee_id: Option<Uuid> = sess_row.get("assignee_id");
    let mut trail: Vec<SupportPageTrailItem> =
        serde_json::from_value(existing_trail_val).unwrap_or_default();
    if !next_page.is_empty() && trail.last().is_none_or(|last| last.path != next_page) {
        for item in &mut trail {
            item.current = false;
        }
        trail.push(SupportPageTrailItem {
            path: next_page.clone(),
            time: Utc::now().format("%H:%M").to_string(),
            current: true,
        });
        if trail.len() > MAX_PAGE_TRAIL {
            let drain_len = trail.len() - MAX_PAGE_TRAIL;
            trail.drain(..drain_len);
        }
    }

    let unread_after: i32 = sqlx::query_scalar(
        "UPDATE support_sessions
         SET status = 'open',
             unread_for_agents = unread_for_agents + 1,
             current_page = CASE WHEN $3 <> '' THEN $3 ELSE current_page END,
             page_full = CASE WHEN $4 <> '' THEN $4 ELSE page_full END,
             page_trail = $5,
             last_message_preview = $6,
             last_message_at = $7,
             updated_at = now()
         WHERE id = $1 AND workspace_id = $2
         RETURNING unread_for_agents",
    )
    .bind(session_id)
    .bind(vis.workspace_id)
    .bind(&next_page)
    .bind(&next_full)
    .bind(json!(trail))
    .bind(&preview)
    .bind(msg.created_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    let public_msg = PublicSupportMessageDto::from(&msg);
    broadcast_to_support_participants(
        state,
        vis.workspace_id,
        session_id,
        &[],
        &json!({
            "type": "support.message_created",
            "workspace_id": vis.workspace_id,
            "session_id": session_id,
            "message": msg,
        }),
    )
    .await;
    broadcast_to_support_participants(
        state,
        vis.workspace_id,
        session_id,
        &[],
        &json!({
            "type": "support.session_upserted",
            "workspace_id": vis.workspace_id,
            "session_id": session_id,
            "status": "open",
            "assignee_id": assignee_id,
            "unread_count": unread_after,
            "current_page": if next_page.is_empty() { Value::Null } else { json!(next_page) },
        }),
    )
    .await;
    publish_ws_event(
        state,
        &json!({
            "type": "support.visitor_message",
            "session_id": session_id,
            "message": public_msg,
        }),
    )
    .await;
    notify_agents_push(
        state,
        vis.workspace_id,
        session_id,
        msg.id,
        &vis.visitor_name,
        &preview,
        assignee_id,
    )
    .await;

    Ok((public_msg, vis.allowed_domains))
}

/// Updates the visitor's live page location & page trail without requiring a new message.
pub async fn update_public_visitor_page(
    state: &AppState,
    session_id: Uuid,
    visitor_token: &str,
    origin_or_referer: Option<&str>,
    req: PublicSupportPageUpdateRequest,
) -> ApiResult<Vec<String>> {
    let vis = authenticate_visitor_session(&state.db, session_id, visitor_token).await?;
    assert_public_origin_allowed(state, &vis.allowed_domains, origin_or_referer)?;

    let next_page = trim_chars(&req.current_page, 200);
    if next_page.is_empty() {
        return Ok(vis.allowed_domains);
    }
    let srv_origins = server_origins_for_state(state);
    let srv_refs: Vec<&str> = srv_origins.iter().map(String::as_str).collect();
    let next_full = sanitize_support_email_cta_url(&req.page_full, &vis.allowed_domains, &srv_refs)
        .unwrap_or_default();
    let next_ref = trim_chars(&req.referrer, 200);

    let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
    lock_active_workspace_key_share_in_tx(&mut tx, vis.workspace_id).await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, vis.workspace_id).await?;
    let row = sqlx::query(
        "SELECT page_trail, unread_for_agents, status, assignee_id
         FROM support_sessions
         WHERE id = $1 AND workspace_id = $2
         FOR UPDATE",
    )
    .bind(session_id)
    .bind(vis.workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::NotFound)?;
    let existing_trail_val: Value = row.get("page_trail");
    let unread_count: i32 = row.get("unread_for_agents");
    let status_str: String = row.get("status");
    let assignee_id: Option<Uuid> = row.get("assignee_id");
    let mut trail: Vec<SupportPageTrailItem> =
        serde_json::from_value(existing_trail_val).unwrap_or_default();

    if trail.last().is_some_and(|last| last.path == next_page) {
        tx.commit().await.map_err(anyhow::Error::from)?;
        return Ok(vis.allowed_domains);
    }
    for item in &mut trail {
        item.current = false;
    }
    trail.push(SupportPageTrailItem {
        path: next_page.clone(),
        time: Utc::now().format("%H:%M").to_string(),
        current: true,
    });
    if trail.len() > MAX_PAGE_TRAIL {
        let drain_len = trail.len() - MAX_PAGE_TRAIL;
        trail.drain(..drain_len);
    }

    sqlx::query(
        "UPDATE support_sessions
         SET current_page = $3,
             page_full = CASE WHEN $4 <> '' THEN $4 ELSE page_full END,
             referrer = CASE WHEN $5 <> '' AND referrer = '' THEN $5 ELSE referrer END,
             page_trail = $6,
             updated_at = now()
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(session_id)
    .bind(vis.workspace_id)
    .bind(&next_page)
    .bind(&next_full)
    .bind(&next_ref)
    .bind(json!(trail))
    .execute(&mut *tx)
    .await
    .map_err(anyhow::Error::from)?;

    tx.commit().await.map_err(anyhow::Error::from)?;

    broadcast_to_support_participants(
        state,
        vis.workspace_id,
        session_id,
        &[],
        &json!({
            "type": "support.session_upserted",
            "workspace_id": vis.workspace_id,
            "session_id": session_id,
            "status": status_str,
            "assignee_id": assignee_id,
            "unread_count": unread_count,
            "current_page": next_page,
        }),
    )
    .await;
    Ok(vis.allowed_domains)
}

pub fn sanitize_attachment_filename(raw: &str) -> String {
    let base = raw
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("attachment")
        .chars()
        .filter(|c| !c.is_control() && *c != '"' && *c != ';')
        .take(120)
        .collect::<String>();
    let trimmed = base.trim();
    if trimmed.is_empty() {
        "attachment.bin".to_string()
    } else {
        trimmed.to_string()
    }
}

pub fn is_safe_inline_image_mime(mime: &str) -> bool {
    matches!(
        mime.trim().to_ascii_lowercase().as_str(),
        "image/png" | "image/jpeg" | "image/jpg" | "image/webp" | "image/gif"
    )
}

pub fn sanitize_attachment_mime(raw: &str) -> String {
    let lower = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    match lower.as_str() {
        "image/png" => "image/png".to_string(),
        "image/jpeg" | "image/jpg" => "image/jpeg".to_string(),
        "image/webp" => "image/webp".to_string(),
        "image/gif" => "image/gif".to_string(),
        "application/pdf" => "application/pdf".to_string(),
        "text/plain" => "text/plain; charset=utf-8".to_string(),
        "application/zip" => "application/zip".to_string(),
        _ => "application/octet-stream".to_string(),
    }
}

fn support_attachment_storage_key(workspace_id: Uuid, session_id: Uuid, att_id: Uuid) -> String {
    format!(
        "sup-{}-{}-{}",
        workspace_id.simple(),
        session_id.simple(),
        att_id.simple()
    )
}

/// Authorizes an agent/collaborator BEFORE reading the streaming request body.
pub async fn authorize_agent_support_attachment_upload(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let full_access = has_full_support_access(&state.db, workspace_id, actor_id).await?;
    if !full_access
        && !is_mentioned_collaborator_on_session(&state.db, workspace_id, session_id, actor_id)
            .await?
    {
        return Err(ApiError::forbidden(
            "support_agent_required",
            "仅指定客服或受邀协作同事可上传附件",
        ));
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM support_sessions WHERE id = $1 AND workspace_id = $2)",
    )
    .bind(session_id)
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await
    .map_err(anyhow::Error::from)?;
    if !exists {
        return Err(ApiError::NotFound);
    }
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;
    Ok(())
}

/// Authorizes a visitor (including `allowed_domains`) BEFORE reading the streaming request body.
pub async fn authorize_visitor_support_attachment_upload(
    state: &AppState,
    session_id: Uuid,
    visitor_token: &str,
    origin_or_referer: Option<&str>,
) -> ApiResult<(Uuid, Vec<String>)> {
    let vis = authenticate_visitor_session(&state.db, session_id, visitor_token).await?;
    assert_public_origin_allowed(state, &vis.allowed_domains, origin_or_referer)?;
    crate::billing::ensure_workspace_writable(&state.db, vis.workspace_id).await?;
    Ok((vis.workspace_id, vis.allowed_domains))
}

/// Returns every active `support_attachments.storage_key` so startup LocalStorage GC
/// never deletes live support attachments.
pub async fn active_support_attachment_keys(pool: &PgPool) -> ApiResult<Vec<String>> {
    let keys: Vec<String> = sqlx::query_scalar("SELECT storage_key FROM support_attachments")
        .fetch_all(pool)
        .await
        .map_err(anyhow::Error::from)?;
    Ok(keys)
}

/// Locks & enqueues every `support_attachments` row belonging to `workspace_ids` into
/// `deleted_storage_objects` (preserving storage backend/endpoint/bucket) prior to workspace
/// deletion or frozen-storage cleanup.
pub(crate) async fn enqueue_workspace_support_attachments_deletion_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_ids: &[Uuid],
) -> ApiResult<usize> {
    if workspace_ids.is_empty() {
        return Ok(0);
    }
    let rows = sqlx::query(
        "SELECT id, storage_key, storage_backend, storage_endpoint, storage_bucket
         FROM support_attachments
         WHERE workspace_id = ANY($1::uuid[])
         ORDER BY id ASC
         FOR UPDATE",
    )
    .bind(workspace_ids)
    .fetch_all(&mut **tx)
    .await
    .map_err(anyhow::Error::from)?;
    let count = rows.len();
    for r in rows {
        let id: Uuid = r.get("id");
        let key: String = r.get("storage_key");
        let backend: Option<String> = r.get("storage_backend");
        let endpoint: Option<String> = r.get("storage_endpoint");
        let bucket: Option<String> = r.get("storage_bucket");
        sqlx::query(
            "INSERT INTO deleted_storage_objects
                (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
             VALUES ($1, $2, $3, $4, $5, $6)",
        )
        .bind(Uuid::new_v4())
        .bind(id)
        .bind(&key)
        .bind(&backend)
        .bind(&endpoint)
        .bind(&bucket)
        .execute(&mut **tx)
        .await
        .map_err(anyhow::Error::from)?;
    }
    Ok(count)
}

const MAX_SUPPORT_UNBOUND_ATTACHMENTS_PER_SESSION: i64 = 10;
const MAX_SUPPORT_TOTAL_ATTACHMENTS_PER_SESSION: i64 = 25;

#[allow(clippy::too_many_arguments)]
pub async fn store_support_attachment(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    uploader_kind: &str,
    uploader_user_id: Option<Uuid>,
    file_name: &str,
    content_type: &str,
    bytes: &[u8],
) -> ApiResult<SupportAttachmentDto> {
    if state.demo_sandbox_mode {
        return Err(ApiError::forbidden(
            "demo_sandbox_upload_disabled",
            "在线演示沙盒已禁用客服附件上传",
        ));
    }
    if bytes.is_empty() {
        return Err(ApiError::bad_request("file_empty", "上传的文件内容为空"));
    }
    if bytes.len() > MAX_SUPPORT_ATTACHMENT_BYTES {
        return Err(ApiError::bad_request(
            "file_too_large",
            "附件大小超出 10 MB 限制",
        ));
    }
    let clean_name = sanitize_attachment_filename(file_name);
    let clean_mime = sanitize_attachment_mime(content_type);
    let is_image = is_safe_inline_image_mime(&clean_mime);
    let att_id = Uuid::new_v4();
    let blob_key = support_attachment_storage_key(workspace_id, session_id, att_id);
    let size_bytes = bytes.len() as i64;

    // Preflight per-session attachment cap & workspace storage quota check BEFORE writing any
    // bytes to object storage so spam/over-quota anonymous uploads cannot churn S3 PUT/DELETE.
    {
        let pre_snap = state.runtime.load();
        let mut pre_plans = pre_snap.plans.clone();
        pre_plans.self_hosted_unrestricted = pre_snap
            .plans
            .is_self_hosted_unrestricted(pre_snap.billing.enabled);
        let mut pre_tx = state.db.begin().await.map_err(anyhow::Error::from)?;
        crate::billing::ensure_workspace_writable_in_tx(&mut pre_tx, workspace_id).await?;
        let (unbound_cnt, total_cnt): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE message_id IS NULL)::bigint,
                    COUNT(*)::bigint
             FROM support_attachments
             WHERE workspace_id = $1 AND session_id = $2",
        )
        .bind(workspace_id)
        .bind(session_id)
        .fetch_one(&mut *pre_tx)
        .await
        .map_err(anyhow::Error::from)?;
        if unbound_cnt >= MAX_SUPPORT_UNBOUND_ATTACHMENTS_PER_SESSION {
            return Err(ApiError::bad_request(
                "support_session_unbound_attachment_limit",
                "当前会话待发送附件数量已达上限，请先发送或稍后再试",
            ));
        }
        if total_cnt >= MAX_SUPPORT_TOTAL_ATTACHMENTS_PER_SESSION {
            return Err(ApiError::bad_request(
                "support_session_attachment_limit",
                "当前客服会话附件总数已达上限",
            ));
        }
        let max_f = crate::files::check_storage_delta_within_quota_tx(
            &mut pre_tx,
            workspace_id,
            size_bytes,
            &pre_plans,
            MAX_SUPPORT_ATTACHMENT_BYTES as i64,
            pre_snap.billing.extra_storage_pack_gb,
        )
        .await?;
        if size_bytes > max_f {
            return Err(ApiError::bad_request(
                "file_too_large",
                "附件大小超出当前套餐单文件上限",
            ));
        }
        let _ = pre_tx.rollback().await;
    }

    // Resolve storage backend & location from a single snapshot so object writes and metadata
    // always target the same storage instance even across dynamic config reloads.
    let storage_loc = state.active_storage_location();
    let active_storage = state.resolve_storage_for_location(&storage_loc).await?;

    // Write-ahead crash/cancel-safety cleanup intent BEFORE writing the object blob so a crash
    // or request cancellation mid-upload can never orphan an S3/R2 object.
    let cleanup_intent_id = crate::files::enqueue_storage_object_cleanup(
        &state.db,
        att_id,
        &blob_key,
        &storage_loc,
        std::time::Duration::from_secs(600),
    )
    .await?;

    // Upload object bytes OUTSIDE any DB transaction so slow object storage I/O never holds
    // workspace quota row locks.
    if let Err(err) = active_storage.put(&blob_key, bytes).await {
        if let Err(upd_err) = sqlx::query(
            "UPDATE deleted_storage_objects SET not_before = now() WHERE id = $1 AND completed_at IS NULL",
        )
        .bind(cleanup_intent_id)
        .execute(&state.db)
        .await
        {
            tracing::warn!(%att_id, %cleanup_intent_id, ?upd_err, "failed to expedite support attachment cleanup intent after put failure");
        }
        return Err(err.into());
    }

    let commit_res: ApiResult<()> = async {
        let snap = state.runtime.load();
        let mut effective_plans = snap.plans.clone();
        effective_plans.self_hosted_unrestricted =
            snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
        let mut tx = state.db.begin().await.map_err(anyhow::Error::from)?;
        crate::files::lock_workspace_for_storage_quota_tx(&mut tx, workspace_id).await?;
        let sess_exists: Option<Uuid> = sqlx::query_scalar(
            "SELECT id FROM support_sessions WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
        )
        .bind(session_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        if sess_exists.is_none() {
            return Err(ApiError::NotFound);
        }
        let (unbound_cnt, total_cnt): (i64, i64) = sqlx::query_as(
            "SELECT COUNT(*) FILTER (WHERE message_id IS NULL)::bigint,
                    COUNT(*)::bigint
             FROM support_attachments
             WHERE workspace_id = $1 AND session_id = $2",
        )
        .bind(workspace_id)
        .bind(session_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        if unbound_cnt >= MAX_SUPPORT_UNBOUND_ATTACHMENTS_PER_SESSION {
            return Err(ApiError::bad_request(
                "support_session_unbound_attachment_limit",
                "当前会话待发送附件数量已达上限，请先发送或稍后再试",
            ));
        }
        if total_cnt >= MAX_SUPPORT_TOTAL_ATTACHMENTS_PER_SESSION {
            return Err(ApiError::bad_request(
                "support_session_attachment_limit",
                "当前客服会话附件总数已达上限",
            ));
        }
        let max_f = crate::files::check_storage_delta_within_quota_tx(
            &mut tx,
            workspace_id,
            size_bytes,
            &effective_plans,
            MAX_SUPPORT_ATTACHMENT_BYTES as i64,
            snap.billing.extra_storage_pack_gb,
        )
        .await?;
        if size_bytes > max_f {
            return Err(ApiError::bad_request(
                "file_too_large",
                "附件大小超出当前套餐单文件上限",
            ));
        }

        sqlx::query(
            "INSERT INTO support_attachments
                (id, workspace_id, session_id, uploader_kind, uploader_user_id, is_internal,
                 file_name, content_type, size_bytes, storage_key,
                 storage_backend, storage_endpoint, storage_bucket)
             VALUES ($1, $2, $3, $4, $5, FALSE, $6, $7, $8, $9, $10, $11, $12)",
        )
        .bind(att_id)
        .bind(workspace_id)
        .bind(session_id)
        .bind(uploader_kind)
        .bind(uploader_user_id)
        .bind(&clean_name)
        .bind(&clean_mime)
        .bind(size_bytes)
        .bind(&blob_key)
        .bind(&storage_loc.backend)
        .bind(&storage_loc.endpoint)
        .bind(&storage_loc.bucket)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;

        // Atomically disarm the write-ahead cleanup intent in the SAME transaction; require the
        // 5-minute flusher lease margin so an intent already claimed by `flush_deleted_storage_objects`
        // (which extends `not_before` to `now() + 5m` while keeping `completed_at IS NULL`) always
        // fails disarm and rolls back with `409`.
        let disarmed = sqlx::query(
            "DELETE FROM deleted_storage_objects
             WHERE id = $1
               AND completed_at IS NULL
               AND not_before > GREATEST(now(), clock_timestamp()) + interval '5 minutes'",
        )
        .bind(cleanup_intent_id)
        .execute(&mut *tx)
        .await
        .map_err(anyhow::Error::from)?;
        if disarmed.rows_affected() != 1 {
            return Err(ApiError::conflict(
                "upload_cleanup_race",
                "附件上传耗时过长已被清理，请重新上传",
            ));
        }

        tx.commit().await.map_err(anyhow::Error::from)?;
        Ok(())
    }
    .await;

    if let Err(err) = commit_res {
        match active_storage.delete(&blob_key).await {
            Ok(()) => {
                if let Err(del_intent_err) = sqlx::query(
                    "DELETE FROM deleted_storage_objects WHERE id = $1 AND completed_at IS NULL",
                )
                .bind(cleanup_intent_id)
                .execute(&state.db)
                .await
                {
                    tracing::warn!(%att_id, %cleanup_intent_id, ?del_intent_err, "failed to clear support attachment cleanup intent after direct delete");
                }
            }
            Err(del_err) => {
                tracing::warn!(%att_id, %blob_key, ?del_err, "failed to delete uncommitted support attachment; expediting write-ahead cleanup intent");
                if let Err(upd_err) = sqlx::query(
                    "UPDATE deleted_storage_objects SET not_before = now() WHERE id = $1 AND completed_at IS NULL",
                )
                .bind(cleanup_intent_id)
                .execute(&state.db)
                .await
                {
                    tracing::warn!(%att_id, %cleanup_intent_id, ?upd_err, "failed to expedite support attachment cleanup intent");
                }
            }
        }
        return Err(err);
    }

    Ok(SupportAttachmentDto {
        id: att_id,
        file_name: clean_name,
        content_type: clean_mime,
        size_bytes,
        url: format!("/v1/support/sessions/{session_id}/attachments/{att_id}"),
        is_image,
    })
}

pub async fn load_support_attachment(
    state: &AppState,
    session_id: Uuid,
    att_id: Uuid,
    visitor_token: Option<&str>,
    authed_user_id: Option<Uuid>,
    origin_or_referer: Option<&str>,
) -> ApiResult<(SupportAttachmentDto, Vec<u8>, Option<Vec<String>>)> {
    let (workspace_id, is_visitor, cors_domains): (Uuid, bool, Option<Vec<String>>) =
        if let Some(tok) = visitor_token {
            let vis = authenticate_visitor_session(&state.db, session_id, tok).await?;
            assert_public_origin_allowed(state, &vis.allowed_domains, origin_or_referer)?;
            (vis.workspace_id, true, Some(vis.allowed_domains))
        } else if let Some(uid) = authed_user_id {
            let ws_id: Uuid = sqlx::query_scalar(
                "SELECT s.workspace_id
                 FROM support_sessions s
                 JOIN workspaces w ON w.id = s.workspace_id AND w.suspended_at IS NULL
                 WHERE s.id = $1",
            )
            .bind(session_id)
            .fetch_optional(&state.db)
            .await
            .map_err(anyhow::Error::from)?
            .ok_or(ApiError::NotFound)?;
            let full = has_full_support_access(&state.db, ws_id, uid).await?;
            if !full
                && !is_mentioned_collaborator_on_session(&state.db, ws_id, session_id, uid).await?
            {
                return Err(ApiError::Forbidden);
            }
            (ws_id, false, None)
        } else {
            return Err(ApiError::Unauthorized);
        };

    let row = sqlx::query(
        "SELECT file_name, content_type, size_bytes, storage_key,
                storage_backend, storage_endpoint, storage_bucket,
                uploader_kind, is_internal, message_id
         FROM support_attachments
         WHERE id = $1 AND workspace_id = $2 AND session_id = $3",
    )
    .bind(att_id)
    .bind(workspace_id)
    .bind(session_id)
    .fetch_optional(&state.db)
    .await
    .map_err(anyhow::Error::from)?
    .ok_or(ApiError::NotFound)?;

    let uploader_kind: String = row.get("uploader_kind");
    let is_internal: bool = row.get("is_internal");
    let message_id: Option<Uuid> = row.get("message_id");

    // Visitors may strictly download ONLY:
    // (1) attachments attached to a non-internal message (`message_id IS NOT NULL AND !is_internal`), or
    // (2) attachments uploaded by the visitor themselves before/after sending.
    if is_visitor && (is_internal || (message_id.is_none() && uploader_kind != "visitor")) {
        return Err(ApiError::NotFound);
    }

    let storage_key: String = row.get("storage_key");
    let loc = FileStorageLocation {
        backend: row.get("storage_backend"),
        endpoint: row.get("storage_endpoint"),
        bucket: row.get("storage_bucket"),
    };
    let clean_name = sanitize_attachment_filename(row.get::<String, _>("file_name").as_str());
    let clean_mime = sanitize_attachment_mime(row.get::<String, _>("content_type").as_str());
    let is_image = is_safe_inline_image_mime(&clean_mime);
    let size_bytes: i64 = row.get("size_bytes");
    let storage = state.resolve_storage_for_location(&loc).await?;
    let blob = storage
        .get(&storage_key)
        .await
        .map_err(|_| ApiError::NotFound)?;

    let dto = SupportAttachmentDto {
        id: att_id,
        file_name: clean_name,
        content_type: clean_mime,
        size_bytes,
        url: format!("/v1/support/sessions/{session_id}/attachments/{att_id}"),
        is_image,
    };
    Ok((dto, blob, cors_domains))
}

pub async fn set_visitor_online_and_broadcast(
    state: &AppState,
    session_id: Uuid,
    online: bool,
) -> Result<(), sqlx::Error> {
    let row = sqlx::query(
        "UPDATE support_sessions
         SET visitor_online = $2, updated_at = now()
         WHERE id = $1
         RETURNING workspace_id, status, assignee_id, unread_for_agents",
    )
    .bind(session_id)
    .bind(online)
    .fetch_optional(&state.db)
    .await?;
    if let Some(r) = row {
        let workspace_id: Uuid = r.get("workspace_id");
        let status: String = r.get("status");
        let assignee_id: Option<Uuid> = r.get("assignee_id");
        let unread_count: i32 = r.get("unread_for_agents");
        broadcast_to_support_participants(
            state,
            workspace_id,
            session_id,
            &[],
            &json!({
                "type": "support.session_upserted",
                "workspace_id": workspace_id,
                "session_id": session_id,
                "status": status,
                "assignee_id": assignee_id,
                "unread_count": unread_count,
                "visitor_online": online,
            }),
        )
        .await;
    }
    Ok(())
}

// ============================================================================
// Realtime Broadcast, Push & Offline Mail Helpers
// ============================================================================

async fn publish_ws_event(state: &AppState, ev: &Value) {
    if let Some(mut redis) = state.redis.clone() {
        if let Err(err) = crate::realtime::publish(&mut redis, ev).await {
            tracing::warn!(
                ?err,
                "support redis publish failed; falling back to local hub"
            );
            let _ = state.hub.send(ev.clone());
        }
    } else {
        let _ = state.hub.send(ev.clone());
    }
}

async fn broadcast_to_support_agents(state: &AppState, workspace_id: Uuid, base_event: &Value) {
    let recipients: Vec<Uuid> = match sqlx::query_scalar(
        "SELECT DISTINCT m.user_id
         FROM memberships m
         JOIN workspaces w ON w.id = m.workspace_id AND w.suspended_at IS NULL
         JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
         LEFT JOIN workspace_support_agents a
           ON a.workspace_id = m.workspace_id AND a.user_id = m.user_id
         WHERE m.workspace_id = $1
           AND m.deactivated_at IS NULL
           AND m.role <> 'guest'
           AND (a.user_id IS NOT NULL OR m.role IN ('owner', 'admin'))",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await
    {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!(%workspace_id, ?err, "failed to load support broadcast agent recipients");
            return;
        }
    };

    for uid in recipients {
        let mut targeted = base_event.clone();
        if let Some(obj) = targeted.as_object_mut() {
            obj.insert("target_user_id".to_string(), json!(uid));
        }
        publish_ws_event(state, &targeted).await;
    }
}

async fn broadcast_to_support_participants(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    extra_user_ids: &[Uuid],
    base_event: &Value,
) {
    let mut recipients: Vec<Uuid> = match sqlx::query_scalar(
        "SELECT DISTINCT m.user_id
         FROM memberships m
         JOIN workspaces w ON w.id = m.workspace_id AND w.suspended_at IS NULL
         JOIN users u ON u.id = m.user_id AND u.deactivated_at IS NULL
         LEFT JOIN workspace_support_agents a
           ON a.workspace_id = m.workspace_id AND a.user_id = m.user_id
         WHERE m.workspace_id = $1
           AND m.deactivated_at IS NULL
           AND m.role <> 'guest'
           AND (
             a.user_id IS NOT NULL
             OR m.role IN ('owner', 'admin')
             OR EXISTS(
               SELECT 1 FROM support_messages sm
               WHERE sm.workspace_id = $1
                 AND sm.session_id = $2
                 AND sm.is_internal = TRUE
                 AND sm.mentioned_user_ids @> ARRAY[m.user_id]::uuid[]
             )
           )",
    )
    .bind(workspace_id)
    .bind(session_id)
    .fetch_all(&state.db)
    .await
    {
        Ok(list) => list,
        Err(err) => {
            tracing::warn!(%workspace_id, %session_id, ?err, "failed to load support broadcast participants");
            return;
        }
    };
    for &uid in extra_user_ids {
        if !recipients.contains(&uid) {
            recipients.push(uid);
        }
    }
    for uid in recipients {
        let mut targeted = base_event.clone();
        if let Some(obj) = targeted.as_object_mut() {
            obj.insert("target_user_id".to_string(), json!(uid));
        }
        publish_ws_event(state, &targeted).await;
    }
}

async fn notify_agents_push(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    message_id: Uuid,
    visitor_name: &str,
    body: &str,
    assignee_id: Option<Uuid>,
) {
    let targets: Vec<Uuid> = if let Some(aid) = assignee_id {
        match is_workspace_support_agent(&state.db, workspace_id, aid).await {
            Ok(true) => vec![aid],
            _ => match designated_agent_ids(&state.db, workspace_id).await {
                Ok(list) => list,
                Err(err) => {
                    tracing::warn!(%workspace_id, ?err, "failed to list fallback agents for push");
                    Vec::new()
                }
            },
        }
    } else {
        match designated_agent_ids(&state.db, workspace_id).await {
            Ok(list) => list,
            Err(err) => {
                tracing::warn!(%workspace_id, ?err, "failed to list designated agents for push");
                Vec::new()
            }
        }
    };
    if targets.is_empty() {
        return;
    }
    let st = state.clone();
    let vname = visitor_name.to_string();
    let preview = trim_chars(body, 160);
    tokio::spawn(async move {
        if let Err(err) = crate::push::send_support_visitor_push(
            &st,
            workspace_id,
            session_id,
            message_id,
            &vname,
            &preview,
            &targets,
            false,
        )
        .await
        {
            tracing::warn!(?err, %workspace_id, %session_id, "support push delivery failed");
        }
    });
}

#[allow(clippy::too_many_arguments)]
async fn enqueue_support_offline_reply_mail(
    state: &AppState,
    workspace_id: Uuid,
    session_id: Uuid,
    visitor_email: &str,
    visitor_name: &str,
    brand_name: &str,
    agent_name: &str,
    reply_body: &str,
    page_url: &str,
    visitor_locale: &str,
) -> anyhow::Result<()> {
    let snap = state.runtime.load();
    let base_url = if !snap.release.app_base_url.trim().is_empty() {
        snap.release.app_base_url.clone()
    } else {
        (*state.app_base_url).clone()
    };
    let max_outbox = snap.mail.max_pending_jobs.max(100);

    // Concurrency-safe coalescing via transaction-scoped advisory lock on session_id.
    let mut tx = state.db.begin().await?;
    let lock_key = i64::from_be_bytes(session_id.as_bytes()[..8].try_into().unwrap_or([0; 8]));
    sqlx::query("SELECT pg_advisory_xact_lock(73019, $1::int)")
        .bind((lock_key & 0x7fff_ffff) as i32)
        .execute(&mut *tx)
        .await?;

    let pending: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM mail_outbox WHERE sent_at IS NULL AND abandoned_at IS NULL",
    )
    .fetch_one(&mut *tx)
    .await?;
    // Reserve 20% capacity for critical auth emails.
    if pending >= (max_outbox * 4) / 5 {
        return Ok(());
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1 FROM mail_outbox
            WHERE sent_at IS NULL AND abandoned_at IS NULL
              AND kind = 'support_offline_reply'
              AND COALESCE(payload->>'session_id', '') = $1
        )",
    )
    .bind(session_id.to_string())
    .fetch_one(&mut *tx)
    .await?;
    if exists {
        return Ok(());
    }

    let payload = json!({
        "workspace_id": workspace_id,
        "session_id": session_id,
        "brand_name": brand_name,
        "visitor_name": visitor_name,
        "agent_name": agent_name,
        "reply_body": trim_chars(reply_body, 2000),
        "page_url": page_url,
        "locale": visitor_locale,
        "replied_at": Utc::now().to_rfc3339(),
    });
    sqlx::query(
        "INSERT INTO mail_outbox (id, kind, email, user_id, base_url, payload)
         VALUES ($1, 'support_offline_reply', $2, NULL, $3, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(visitor_email)
    .bind(&base_url)
    .bind(&payload)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let mailer = crate::dynamic_config::DynamicMailer {
        runtime: state.runtime.clone(),
    };
    let mail_ready = crate::email_tokens::Mailer::is_ready(&mailer);
    if mail_ready {
        let pool = state.db.clone();
        let crypto = state.config_crypto.clone();
        tokio::spawn(async move {
            if let Err(err) = crate::email_tokens::process_mail_outbox_batch_with_crypto(
                &pool,
                &mailer,
                Some(&crypto),
            )
            .await
            {
                tracing::warn!(?err, "immediate support offline mail flush failed");
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn css_sanitizer_scopes_selectors_and_strips_dangerous_constructs() {
        let raw = r#"
            /* comment */
            @import url("https://evil.example/a.css");
            body { background: red; }
            :root {
              --oarchat-primary: #111111;
              --oarchat-radius: 10px;
              background-image: url(https://evil.example/leak.png);
              background: image-set("https://evil.example/a.png" 1x);
              color: \75rl(https://evil.example/b.png);
            }
            .widget-hdr, .widget-launcher {
              background: linear-gradient(135deg, #0F766E 0%, #059669 100%);
              color: #FFFFFF;
            }
            .widget-panel { content: "</style><script>alert(1)</script>"; }
        "#;
        let out = sanitize_custom_css(raw);
        assert!(!out.contains("@import"));
        assert!(!out.contains("evil.example"));
        assert!(!out.contains("image-set"));
        assert!(!out.contains("\\75"));
        assert!(!out.contains("body"));
        assert!(!out.contains("<script>"));
        assert!(out.contains(".oc-widget-scope {"));
        assert!(out.contains("--oarchat-primary: #111111;"));
        assert!(out.contains(".oc-widget-scope .widget-hdr, .oc-widget-scope .widget-launcher {"));
    }

    #[test]
    fn domain_allowlist_blocks_missing_origin_in_prod_and_supports_split_server_origins() {
        let allowed =
            normalize_allowed_domains(&["https://Acme.io/pricing, *.docs.acme.io".to_string()]);
        let server_origins = ["https://app.oarchat.com", "https://api.oarchat.com"];
        assert_eq!(allowed, vec!["acme.io", "*.docs.acme.io"]);
        assert!(origin_matches_allowed_domains(
            &allowed,
            Some("https://acme.io"),
            &server_origins,
            true
        ));
        assert!(origin_matches_allowed_domains(
            &allowed,
            Some("https://v2.docs.acme.io"),
            &server_origins,
            true
        ));
        assert!(!origin_matches_allowed_domains(
            &allowed,
            Some("https://evilacme.io"),
            &server_origins,
            true
        ));
        // Both app_base_url and public_api_base_url are allowed as same-origin.
        assert!(origin_matches_allowed_domains(
            &allowed,
            Some("https://api.oarchat.com"),
            &server_origins,
            true
        ));
        // Empty allowlist + missing Origin/Referer MUST be blocked in deployed env.
        assert!(!origin_matches_allowed_domains(
            &[],
            None,
            &server_origins,
            true
        ));
        assert!(!origin_matches_allowed_domains(
            &[],
            Some("null"),
            &server_origins,
            true
        ));
        assert!(!origin_matches_allowed_domains(
            &[],
            Some("https://random.example"),
            &server_origins,
            true
        ));
        assert!(origin_matches_allowed_domains(
            &[],
            Some("https://random.example"),
            &["http://127.0.0.1:8091"],
            false
        ));
    }

    #[test]
    fn strict_cors_origin_rejects_paths_userinfo_and_unauthorized_hosts() {
        let allowed = vec!["acme.io".to_string()];
        let server_origins = ["https://api.oarchat.com"];
        assert_eq!(
            authorized_cors_origin(&allowed, Some("https://acme.io"), &server_origins, true),
            Some("https://acme.io".to_string())
        );
        assert_eq!(
            authorized_cors_origin(
                &allowed,
                Some("https://acme.io/path"),
                &server_origins,
                true
            ),
            None
        );
        assert_eq!(
            authorized_cors_origin(
                &allowed,
                Some("https://user@acme.io"),
                &server_origins,
                true
            ),
            None
        );
        assert_eq!(
            authorized_cors_origin(
                &allowed,
                Some("https://evil.example"),
                &server_origins,
                true
            ),
            None
        );
    }

    #[test]
    fn at_mention_token_extractor_ignores_emails_and_matches_boundaries() {
        assert_eq!(
            extract_at_mention_tokens("Contact client@acme.com and @Bob, @Alice!"),
            vec!["bob".to_string(), "alice".to_string()]
        );
    }

    #[test]
    fn email_cta_sanitizer_rejects_phishing_hosts_and_credentials() {
        let allowed = vec!["acme.io".to_string()];
        let srv = ["https://app.oarchat.com"];
        assert!(
            sanitize_support_email_cta_url("https://acme.io/pricing", &allowed, &srv).is_some()
        );
        assert!(
            sanitize_support_email_cta_url("https://evil.example/phish", &allowed, &srv).is_none()
        );
        assert!(
            sanitize_support_email_cta_url("https://user:pass@acme.io/x", &allowed, &srv).is_none()
        );
        assert!(sanitize_support_email_cta_url("https://acme.io/a\nb", &allowed, &srv).is_none());
    }

    #[test]
    fn hmac_identity_verification_accepts_valid_and_rejects_tampered() {
        let secret = "oc_whsec_test_secret";
        let mut mac = HmacSha256::new_from_slice(secret.as_bytes()).unwrap();
        mac.update(b"user_1024");
        let sig = hex::encode(mac.finalize().into_bytes());
        assert!(verify_visitor_identity_hmac(secret, "user_1024", &sig));
        assert!(!verify_visitor_identity_hmac(secret, "user_1025", &sig));
        assert!(!verify_visitor_identity_hmac(
            secret,
            "user_1024",
            "deadbeef"
        ));
    }

    #[test]
    fn visitor_email_validation_checks_basic_structure() {
        assert!(is_valid_visitor_email("alice@acme.io"));
        assert!(!is_valid_visitor_email("not-an-email"));
        assert!(!is_valid_visitor_email("a@b"));
        assert!(!is_valid_visitor_email("a @acme.io"));
    }
}
