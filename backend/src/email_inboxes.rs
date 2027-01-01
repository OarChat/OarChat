//! Email-to-Channel inbound ingestion (Cloudflare Email Routing / Resend / Postmark),
//! pure-Rust HTML sanitization & quoted-reply stripping, anti-loop guard, and outbound reply mapping.

use crate::error::{ApiError, ApiResult};
use chrono::Utc;
use hmac::{Hmac, Mac};
use http::HeaderMap;
use oarchat_protocol::{ChannelEmailInboxDto, UpdateChannelEmailInboxRequest};
use rand::Rng;
use serde_json::Value;
use sha2::Sha256;
use sqlx::{PgPool, Row};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;
const TOKEN_ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

#[derive(Debug, Clone)]
pub struct ResolvedEmailInbox {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub address_token: String,
    pub enabled: bool,
    pub allow_outbound_reply: bool,
    pub allowed_sender_domains: Vec<String>,
    pub created_by: Uuid,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InboundEmailAuthVerdict {
    pub spf_pass: bool,
    pub spf_domain: Option<String>,
    pub dkim_pass: bool,
    pub dkim_domains: Vec<String>,
    pub dmarc_pass: bool,
    pub dmarc_domain: Option<String>,
    pub dmarc_explicit_fail: bool,
}

#[derive(Debug, Clone)]
pub struct ParsedInboundEmail {
    pub recipient_address: String,
    pub recipient_token: String,
    pub from_email: String,
    pub from_name: Option<String>,
    pub subject: String,
    pub cleaned_text: String,
    pub external_message_id: String,
    pub in_reply_to: Option<String>,
    pub is_auto_reply: bool,
    pub sender_auth: InboundEmailAuthVerdict,
    pub attachments: Vec<InboundEmailAttachment>,
}

#[derive(Debug, Clone)]
pub struct InboundEmailAttachment {
    pub filename: String,
    pub content_type: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct EmailThreadMappingRow {
    pub message_id: Uuid,
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub external_message_id: String,
    pub from_email: String,
    pub from_name: Option<String>,
    pub to_address: String,
    pub subject: String,
}

pub fn inbound_email_domain(base_url: &str) -> String {
    if let Ok(env_domain) = std::env::var("OARCHAT_INBOUND_EMAIL_DOMAIN") {
        let d = env_domain
            .trim()
            .trim_start_matches('@')
            .to_ascii_lowercase();
        if !d.is_empty() && d.contains('.') {
            return d;
        }
    }
    if let Ok(u) = reqwest::Url::parse(base_url)
        && let Some(host) = u.host_str()
    {
        let h = host.trim().to_ascii_lowercase();
        if h.contains('.') && !h.ends_with(".localhost") {
            let root = h
                .strip_prefix("api.")
                .or_else(|| h.strip_prefix("chat."))
                .or_else(|| h.strip_prefix("app."))
                .unwrap_or(&h);
            return format!("in.{root}");
        }
    }
    "in.oarchat.mail".to_string()
}

pub fn format_inbox_address(token: &str, domain: &str) -> String {
    format!("ch-{token}@{domain}")
}

pub fn extract_channel_token_from_recipient(recipient: &str) -> Option<String> {
    let addr = extract_bare_email(recipient)?;
    let local = addr.split('@').next()?;
    let without_plus = local.split('+').next().unwrap_or(local);
    let token = without_plus
        .strip_prefix("ch-")
        .unwrap_or(without_plus)
        .trim()
        .to_ascii_lowercase();
    if token.len() >= 8
        && token.len() <= 64
        && token
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
    {
        Some(token)
    } else {
        None
    }
}

fn generate_address_token() -> String {
    let mut rng = rand::thread_rng();
    (0..16)
        .map(|_| TOKEN_ALPHABET[rng.gen_range(0..TOKEN_ALPHABET.len())] as char)
        .collect()
}

fn normalize_domain_list(raw: &[String]) -> ApiResult<Vec<String>> {
    let mut out = Vec::new();
    for item in raw.iter().take(50) {
        let d = item.trim().trim_start_matches('@').to_ascii_lowercase();
        if d.is_empty() {
            continue;
        }
        if d.len() > 128
            || !d.contains('.')
            || d.chars()
                .any(|c| c.is_whitespace() || c.is_control() || c == '/')
        {
            return Err(ApiError::bad_request(
                "invalid_sender_domain",
                format!("发件人域名格式无效：{item}"),
            ));
        }
        if !out.contains(&d) {
            out.push(d);
        }
    }
    Ok(out)
}

pub async fn get_or_init_channel_email_inbox(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    actor_id: Uuid,
    base_url: &str,
) -> ApiResult<ChannelEmailInboxDto> {
    let domain = inbound_email_domain(base_url);
    if let Some(row) = fetch_inbox_row(pool, channel_id).await? {
        return Ok(row_to_dto(&row, &domain));
    }
    let id = Uuid::new_v4();
    let token = generate_address_token();
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO channel_email_inboxes
         (id, workspace_id, channel_id, address_token, enabled, allow_outbound_reply, allowed_sender_domains, created_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, false, true, ARRAY[]::text[], $5, $6, $6)
         ON CONFLICT (channel_id) DO NOTHING",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(channel_id)
    .bind(&token)
    .bind(actor_id)
    .bind(now)
    .execute(pool)
    .await?;

    let row = fetch_inbox_row(pool, channel_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(row_to_dto(&row, &domain))
}

pub async fn update_channel_email_inbox(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    actor_id: Uuid,
    req: &UpdateChannelEmailInboxRequest,
    base_url: &str,
) -> ApiResult<ChannelEmailInboxDto> {
    let _ =
        get_or_init_channel_email_inbox(pool, workspace_id, channel_id, actor_id, base_url).await?;
    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let current = sqlx::query(
        "SELECT enabled, allow_outbound_reply, allowed_sender_domains
         FROM channel_email_inboxes WHERE channel_id = $1 FOR UPDATE",
    )
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;
    let enabled = req.enabled.unwrap_or_else(|| current.get("enabled"));
    let allow_outbound_reply = req
        .allow_outbound_reply
        .unwrap_or_else(|| current.get("allow_outbound_reply"));
    let domains: Vec<String> = match req.allowed_sender_domains.as_deref() {
        Some(list) => normalize_domain_list(list)?,
        None => current.get("allowed_sender_domains"),
    };
    sqlx::query(
        "UPDATE channel_email_inboxes
         SET enabled = $2, allow_outbound_reply = $3, allowed_sender_domains = $4, updated_at = now()
         WHERE channel_id = $1",
    )
    .bind(channel_id)
    .bind(enabled)
    .bind(allow_outbound_reply)
    .bind(&domains)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let domain = inbound_email_domain(base_url);
    let row = fetch_inbox_row(pool, channel_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(row_to_dto(&row, &domain))
}

pub async fn rotate_channel_email_inbox_address(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    actor_id: Uuid,
    base_url: &str,
) -> ApiResult<ChannelEmailInboxDto> {
    let _ =
        get_or_init_channel_email_inbox(pool, workspace_id, channel_id, actor_id, base_url).await?;
    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let token = generate_address_token();
    sqlx::query(
        "UPDATE channel_email_inboxes SET address_token = $2, updated_at = now() WHERE channel_id = $1",
    )
    .bind(channel_id)
    .bind(&token)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let domain = inbound_email_domain(base_url);
    let row = fetch_inbox_row(pool, channel_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok(row_to_dto(&row, &domain))
}

pub async fn resolve_inbox_by_token(
    pool: &PgPool,
    address_token: &str,
) -> ApiResult<ResolvedEmailInbox> {
    let row = sqlx::query(
        "SELECT i.id, i.workspace_id, i.channel_id, i.address_token, i.enabled,
                i.allow_outbound_reply, i.allowed_sender_domains, i.created_by
         FROM channel_email_inboxes i
         JOIN workspaces ws ON ws.id = i.workspace_id AND ws.suspended_at IS NULL
         JOIN channels c ON c.id = i.channel_id AND c.workspace_id = i.workspace_id
         WHERE i.address_token = $1",
    )
    .bind(address_token.trim().to_ascii_lowercase())
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(ResolvedEmailInbox {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        channel_id: row.get("channel_id"),
        address_token: row.get("address_token"),
        enabled: row.get("enabled"),
        allow_outbound_reply: row.get("allow_outbound_reply"),
        allowed_sender_domains: row.get("allowed_sender_domains"),
        created_by: row.get("created_by"),
    })
}

pub async fn touch_inbox_received(pool: &PgPool, inbox_id: Uuid) {
    let _ = sqlx::query("UPDATE channel_email_inboxes SET last_received_at = now() WHERE id = $1")
        .bind(inbox_id)
        .execute(pool)
        .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn record_email_thread_mapping(
    pool: &PgPool,
    message_id: Uuid,
    workspace_id: Uuid,
    channel_id: Uuid,
    external_message_id: &str,
    from_email: &str,
    from_name: Option<&str>,
    to_address: &str,
    subject: &str,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO email_thread_mappings
         (message_id, workspace_id, channel_id, external_message_id, from_email, from_name, to_address, subject)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
         ON CONFLICT (message_id) DO NOTHING",
    )
    .bind(message_id)
    .bind(workspace_id)
    .bind(channel_id)
    .bind(external_message_id)
    .bind(from_email)
    .bind(from_name)
    .bind(to_address)
    .bind(subject)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn find_parent_message_for_in_reply_to(
    pool: &PgPool,
    channel_id: Uuid,
    in_reply_to: &str,
) -> ApiResult<Option<Uuid>> {
    let cleaned = in_reply_to.trim();
    if cleaned.is_empty() {
        return Ok(None);
    }
    let row: Option<Uuid> = sqlx::query_scalar(
        "SELECT m.id
         FROM email_thread_mappings em
         JOIN messages m ON m.id = em.message_id AND m.deleted_at IS NULL AND m.parent_id IS NULL
         WHERE em.channel_id = $1 AND em.external_message_id = $2
         ORDER BY em.created_at DESC
         LIMIT 1",
    )
    .bind(channel_id)
    .bind(cleaned)
    .fetch_optional(pool)
    .await?;
    Ok(row)
}

pub async fn get_email_thread_mapping(
    pool: &PgPool,
    channel_id: Uuid,
    message_id: Uuid,
) -> ApiResult<EmailThreadMappingRow> {
    let row = sqlx::query(
        "SELECT message_id, workspace_id, channel_id, external_message_id, from_email, from_name, to_address, subject
         FROM email_thread_mappings
         WHERE channel_id = $1 AND message_id = $2",
    )
    .bind(channel_id)
    .bind(message_id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)?;
    Ok(EmailThreadMappingRow {
        message_id: row.get("message_id"),
        workspace_id: row.get("workspace_id"),
        channel_id: row.get("channel_id"),
        external_message_id: row.get("external_message_id"),
        from_email: row.get("from_email"),
        from_name: row.get("from_name"),
        to_address: row.get("to_address"),
        subject: row.get("subject"),
    })
}

pub fn sender_domain_allowed(from_email: &str, allowed_domains: &[String]) -> bool {
    let Some(clean) = extract_bare_email(from_email) else {
        return false;
    };
    if allowed_domains.is_empty() {
        return true;
    }
    let Some((_, domain)) = clean.split_once('@') else {
        return false;
    };
    allowed_domains.iter().any(|allowed| allowed == domain)
}

fn normalize_auth_domain(raw: &str) -> Option<String> {
    let trimmed = raw
        .trim()
        .trim_matches(|c: char| matches!(c, '"' | '\'' | '<' | '>' | '(' | ')' | ';' | ','));
    let domain_part = trimmed
        .rsplit_once('@')
        .map(|(_, d)| d)
        .unwrap_or(trimmed)
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if domain_part.is_empty()
        || !domain_part.contains('.')
        || domain_part
            .bytes()
            .any(|b| !(b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
    {
        return None;
    }
    Some(domain_part)
}

fn domains_aligned(from_domain: &str, auth_domain: &str) -> bool {
    let f = from_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    let a = auth_domain
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if f.is_empty() || a.is_empty() || !a.contains('.') {
        return false;
    }
    f == a || f.ends_with(&format!(".{a}"))
}

/// Verifies that the inbound email carries an explicit passing SPF/DKIM/DMARC authentication
/// verdict aligned with the RFC 5322 `From:` domain. Used whenever `allowed_sender_domains`
/// is non-empty so forged `From:` headers cannot bypass domain allowlists.
pub fn sender_auth_aligned_with_from(from_email: &str, auth: &InboundEmailAuthVerdict) -> bool {
    let Some(clean) = extract_bare_email(from_email) else {
        return false;
    };
    let Some((_, from_domain)) = clean.split_once('@') else {
        return false;
    };
    if auth.dmarc_explicit_fail {
        return false;
    }
    if auth.dmarc_pass
        && auth
            .dmarc_domain
            .as_deref()
            .is_none_or(|d| domains_aligned(from_domain, d))
    {
        return true;
    }
    if auth.dkim_pass
        && auth
            .dkim_domains
            .iter()
            .any(|d| domains_aligned(from_domain, d))
    {
        return true;
    }
    if auth.spf_pass
        && auth
            .spf_domain
            .as_deref()
            .is_some_and(|d| domains_aligned(from_domain, d))
    {
        return true;
    }
    false
}

fn collect_headers_from_json(obj: &serde_json::Map<String, Value>, target: &str) -> Vec<String> {
    let mut out = Vec::new();
    for key in ["headers", "Headers"] {
        if let Some(val) = obj.get(key) {
            if let Some(map) = val.as_object() {
                for (k, v) in map {
                    if k.eq_ignore_ascii_case(target) {
                        if let Some(s) = v.as_str() {
                            out.push(s.to_string());
                        } else if let Some(arr) = v.as_array() {
                            for item in arr {
                                if let Some(s) = item.as_str() {
                                    out.push(s.to_string());
                                }
                            }
                        }
                    }
                }
            } else if let Some(arr) = val.as_array() {
                for item in arr {
                    let Some(m) = item.as_object() else {
                        continue;
                    };
                    let name = first_str(m, &["name", "Name"]).unwrap_or("");
                    if name.eq_ignore_ascii_case(target)
                        && let Some(v) = first_str(m, &["value", "Value"])
                    {
                        out.push(v.to_string());
                    }
                }
            }
        }
    }
    out
}

fn parse_auth_results_header(raw: &str, verdict: &mut InboundEmailAuthVerdict) {
    // Strip parenthesized RFC 8601 comments so tokens like `dmarc=pass (p=REJECT ...)` parse cleanly.
    let mut cleaned = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '(' => {
                depth += 1;
                cleaned.push(' ');
            }
            ')' => {
                depth = depth.saturating_sub(1);
                cleaned.push(' ');
            }
            _ if depth == 0 => cleaned.push(ch),
            _ => {}
        }
    }
    for clause in cleaned.split(';') {
        let tokens: Vec<&str> = clause.split_whitespace().collect();
        if tokens.is_empty() {
            continue;
        }
        let Some((mech_raw, res_raw)) = tokens[0].split_once('=') else {
            continue;
        };
        let mech = mech_raw.trim().to_ascii_lowercase();
        let res = res_raw.trim().to_ascii_lowercase();
        let prop = |key: &str| -> Option<String> {
            for t in &tokens[1..] {
                if let Some((pk, pv)) = t.split_once('=')
                    && pk.eq_ignore_ascii_case(key)
                {
                    return normalize_auth_domain(pv);
                }
            }
            None
        };
        match mech.as_str() {
            "dmarc" => {
                if res == "pass" {
                    verdict.dmarc_pass = true;
                    if let Some(d) = prop("header.from") {
                        verdict.dmarc_domain = Some(d);
                    }
                } else if matches!(res.as_str(), "fail" | "reject" | "quarantine" | "permerror") {
                    verdict.dmarc_explicit_fail = true;
                }
            }
            "dkim" if res == "pass" => {
                verdict.dkim_pass = true;
                if let Some(d) = prop("header.d").or_else(|| prop("header.i")) {
                    verdict.dkim_domains.push(d);
                }
            }
            "spf" if res == "pass" => {
                verdict.spf_pass = true;
                if let Some(d) = prop("smtp.mailfrom")
                    .or_else(|| prop("header.from"))
                    .or_else(|| prop("smtp.helo"))
                {
                    verdict.spf_domain = Some(d);
                }
            }
            _ => {}
        }
    }
}

fn extract_sender_auth_verdict(obj: &serde_json::Map<String, Value>) -> InboundEmailAuthVerdict {
    let mut verdict = InboundEmailAuthVerdict::default();
    for hdr in collect_headers_from_json(obj, "authentication-results") {
        parse_auth_results_header(&hdr, &mut verdict);
    }
    for hdr in collect_headers_from_json(obj, "received-spf") {
        let trimmed = hdr.trim_start();
        if trimmed
            .split_whitespace()
            .next()
            .is_some_and(|w| w.eq_ignore_ascii_case("pass"))
        {
            verdict.spf_pass = true;
            for part in trimmed.split([';', ' ', '\t']) {
                if let Some((k, v)) = part.split_once('=')
                    && (k.eq_ignore_ascii_case("envelope-from") || k.eq_ignore_ascii_case("domain"))
                    && let Some(d) = normalize_auth_domain(v)
                {
                    verdict.spf_domain = Some(d);
                    break;
                }
            }
        }
    }
    let apply_structured = |m: &serde_json::Map<String, Value>, v: &mut InboundEmailAuthVerdict| {
        if let Some(val) = m.get("dmarc") {
            if let Some(s) = val.as_str() {
                if s.eq_ignore_ascii_case("pass") {
                    v.dmarc_pass = true;
                } else if matches!(
                    s.trim().to_ascii_lowercase().as_str(),
                    "fail" | "reject" | "quarantine"
                ) {
                    v.dmarc_explicit_fail = true;
                }
            } else if let Some(sub) = val.as_object() {
                let st = first_str(sub, &["result", "status", "verdict"])
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if st == "pass" {
                    v.dmarc_pass = true;
                    if let Some(d) =
                        first_str(sub, &["domain", "header_from"]).and_then(normalize_auth_domain)
                    {
                        v.dmarc_domain = Some(d);
                    }
                } else if matches!(st.as_str(), "fail" | "reject" | "quarantine") {
                    v.dmarc_explicit_fail = true;
                }
            }
        }
        if let Some(val) = m.get("dkim") {
            if let Some(sub) = val.as_object() {
                let st = first_str(sub, &["result", "status", "verdict"])
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if st == "pass" {
                    v.dkim_pass = true;
                    if let Some(d) =
                        first_str(sub, &["domain", "d"]).and_then(normalize_auth_domain)
                    {
                        v.dkim_domains.push(d);
                    }
                }
            } else if let Some(s) = val.as_str()
                && s.eq_ignore_ascii_case("pass")
            {
                v.dkim_pass = true;
                if let Some(d) = first_str(m, &["dkim_domain"]).and_then(normalize_auth_domain) {
                    v.dkim_domains.push(d);
                }
            }
        }
        if let Some(val) = m.get("spf") {
            if let Some(sub) = val.as_object() {
                let st = first_str(sub, &["result", "status", "verdict"])
                    .unwrap_or("")
                    .trim()
                    .to_ascii_lowercase();
                if st == "pass" {
                    v.spf_pass = true;
                    if let Some(d) =
                        first_str(sub, &["domain", "mailfrom"]).and_then(normalize_auth_domain)
                    {
                        v.spf_domain = Some(d);
                    }
                }
            } else if let Some(s) = val.as_str()
                && s.eq_ignore_ascii_case("pass")
            {
                v.spf_pass = true;
                if let Some(d) =
                    first_str(m, &["spf_domain", "envelope_from"]).and_then(normalize_auth_domain)
                {
                    v.spf_domain = Some(d);
                }
            }
        }
    };
    apply_structured(obj, &mut verdict);
    if let Some(auth_obj) = obj.get("auth").and_then(Value::as_object) {
        apply_structured(auth_obj, &mut verdict);
    }
    verdict
}

/// Verifies inbound webhook secret / HMAC / Svix header when `OARCHAT_INBOUND_EMAIL_SECRET` is configured.
pub fn verify_inbound_email_webhook_auth(
    provider: &str,
    headers: &HeaderMap,
    raw_body: &[u8],
    is_deployed_env: bool,
) -> ApiResult<()> {
    let secret = std::env::var("OARCHAT_INBOUND_EMAIL_SECRET")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let Some(secret) = secret else {
        if is_deployed_env {
            return Err(ApiError::unauthorized(
                "inbound_email_secret_unconfigured",
                "生产环境需配置 OARCHAT_INBOUND_EMAIL_SECRET 以校验邮件入站回调",
            ));
        }
        return Ok(());
    };
    verify_inbound_email_webhook_auth_with_secret(
        provider,
        headers,
        raw_body,
        &secret,
        Utc::now().timestamp(),
    )
}

/// Testable helper validating Svix/Resend, `x-oarchat-signature-256`, or provider shared-secret headers.
pub fn verify_inbound_email_webhook_auth_with_secret(
    provider: &str,
    headers: &HeaderMap,
    raw_body: &[u8],
    secret: &str,
    now_unix_secs: i64,
) -> ApiResult<()> {
    // 1. Real Resend / Svix (and Standard Webhooks) verification:
    //    `v1,<base64(HMAC-SHA256(base64_decode(secret_without_whsec_), "{svix-id}.{svix-timestamp}.{raw_body}"))>`
    let svix_sig = headers
        .get("svix-signature")
        .or_else(|| headers.get("webhook-signature"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    if let Some(sig_hdr) = svix_sig {
        let svix_id = headers
            .get("svix-id")
            .or_else(|| headers.get("webhook-id"))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let svix_ts = headers
            .get("svix-timestamp")
            .or_else(|| headers.get("webhook-timestamp"))
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty());
        if let (Some(id), Some(ts_str)) = (svix_id, svix_ts)
            && verify_svix_signature(secret, id, ts_str, raw_body, sig_hdr, now_unix_secs)
        {
            return Ok(());
        }
        tracing::warn!(
            provider,
            "Svix/Resend inbound email webhook signature failed"
        );
        return Err(ApiError::unauthorized(
            "invalid_inbound_email_signature",
            "Resend/Svix 邮件入站签名校验失败",
        ));
    }

    // 2. Shared token header (Cloudflare Email Worker / Postmark / OarChat custom forwarder)
    let provided_token = headers
        .get("x-oarchat-inbound-secret")
        .or_else(|| headers.get("x-postmark-secret"))
        .or_else(|| headers.get("x-cloudflare-email-secret"))
        .and_then(|v| v.to_str().ok())
        .map(str::trim);
    if let Some(tok) = provided_token
        && ct_eq(tok.as_bytes(), secret.as_bytes())
    {
        return Ok(());
    }

    // 3. OarChat hex HMAC header (`sha256=<hex>`)
    if let Some(sig) = headers
        .get("x-oarchat-signature-256")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
    {
        let clean = sig.strip_prefix("sha256=").unwrap_or(sig);
        if verify_hmac_hex(secret, raw_body, clean) {
            return Ok(());
        }
    }
    tracing::warn!(provider, "inbound email webhook authentication failed");
    Err(ApiError::unauthorized(
        "invalid_inbound_email_signature",
        "邮件入站 Webhook 鉴权失败",
    ))
}

const SVIX_TIMESTAMP_TOLERANCE_SECS: i64 = 300;

/// Verifies a Resend / Svix `svix-signature` header (`v1,<b64> [v1,<b64> ...]`).
pub fn verify_svix_signature(
    secret: &str,
    svix_id: &str,
    svix_timestamp: &str,
    raw_body: &[u8],
    svix_signature_header: &str,
    now_unix_secs: i64,
) -> bool {
    let Ok(ts) = svix_timestamp.parse::<i64>() else {
        return false;
    };
    if ts <= 0 || now_unix_secs.abs_diff(ts) > SVIX_TIMESTAMP_TOLERANCE_SECS as u64 {
        return false;
    }
    let key_bytes = if let Some(b64_part) = secret.strip_prefix("whsec_") {
        let Ok(decoded) =
            base64::Engine::decode(&base64::engine::general_purpose::STANDARD, b64_part.trim())
        else {
            return false;
        };
        decoded
    } else {
        secret.as_bytes().to_vec()
    };
    if key_bytes.is_empty() {
        return false;
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(&key_bytes) else {
        return false;
    };
    mac.update(svix_id.as_bytes());
    mac.update(b".");
    mac.update(svix_timestamp.as_bytes());
    mac.update(b".");
    mac.update(raw_body);
    let expected_b64 = base64::Engine::encode(
        &base64::engine::general_purpose::STANDARD,
        mac.finalize().into_bytes(),
    );

    for entry in svix_signature_header.split_whitespace() {
        if let Some(sig_b64) = entry.strip_prefix("v1,")
            && ct_eq(sig_b64.as_bytes(), expected_b64.as_bytes())
        {
            return true;
        }
    }
    false
}

/// Normalizes Cloudflare Email Routing / Resend Inbound / Postmark Inbound JSON payloads.
pub fn parse_inbound_email_payload(
    provider: &str,
    payload: &Value,
) -> ApiResult<ParsedInboundEmail> {
    let provider = provider.trim().to_ascii_lowercase();
    if !matches!(provider.as_str(), "cloudflare" | "resend" | "postmark") {
        return Err(ApiError::bad_request(
            "invalid_email_provider",
            "仅支持 cloudflare / resend / postmark 邮件入站通道",
        ));
    }
    let root = payload
        .get("data")
        .filter(|v| v.is_object())
        .unwrap_or(payload);
    let obj = root.as_object().ok_or_else(|| {
        ApiError::bad_request("invalid_email_payload", "邮件回调体必须是 JSON 对象")
    })?;

    let (recipient_address, recipient_token) = find_channel_recipient(obj)?;

    let from_raw = first_str(obj, &["from", "From", "sender"])
        .or_else(|| {
            obj.get("FromFull")
                .and_then(|v| v.get("Email"))
                .and_then(Value::as_str)
        })
        .ok_or_else(|| ApiError::bad_request("email_missing_sender", "邮件缺少发件人地址"))?;
    let (from_name_parsed, from_email) = parse_name_and_email(from_raw)
        .ok_or_else(|| ApiError::bad_request("email_invalid_sender", "发件人邮箱格式无效"))?;
    let from_name = first_str(obj, &["from_name", "FromName"])
        .or_else(|| {
            obj.get("FromFull")
                .and_then(|v| v.get("Name"))
                .and_then(Value::as_str)
        })
        .map(|s| s.trim().chars().take(80).collect::<String>())
        .filter(|s| !s.is_empty())
        .or(from_name_parsed);

    let subject: String = first_str(obj, &["subject", "Subject"])
        .unwrap_or("(无主题)")
        .trim()
        .chars()
        .take(200)
        .collect();

    let text_part = first_str(
        obj,
        &["text", "TextBody", "stripped_text", "StrippedTextReply"],
    );
    let html_part = first_str(obj, &["html", "HtmlBody"]);
    let raw_body = match text_part.filter(|s| !s.trim().is_empty()) {
        Some(t) => clean_plain_email_body(t),
        None => html_part
            .map(sanitize_email_html_to_text)
            .unwrap_or_default(),
    };
    let cleaned_text: String = raw_body
        .chars()
        .take(crate::models::DEFAULT_MAX_MESSAGE_CHARS)
        .collect();

    let external_message_id = first_str(obj, &["message_id", "MessageID", "Message-Id", "id"])
        .or_else(|| header_from_json(obj, "message-id"))
        .map(|s| s.trim().chars().take(256).collect::<String>())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| format!("<{}@oarchat.inbound>", Uuid::new_v4()));

    let in_reply_to = first_str(obj, &["in_reply_to", "In-Reply-To"])
        .or_else(|| header_from_json(obj, "in-reply-to"))
        .map(|s| s.trim().chars().take(256).collect::<String>())
        .filter(|s| !s.is_empty());

    let is_auto_reply = detect_auto_reply_loop(obj);
    let sender_auth = extract_sender_auth_verdict(obj);

    let mut attachments = Vec::new();
    if let Some(arr) = obj
        .get("attachments")
        .or_else(|| obj.get("Attachments"))
        .and_then(Value::as_array)
    {
        for item in arr.iter().take(5) {
            let Some(aobj) = item.as_object() else {
                continue;
            };
            let filename = first_str(aobj, &["filename", "Name", "name"])
                .unwrap_or("attachment.bin")
                .trim()
                .chars()
                .take(120)
                .collect::<String>();
            let content_type = first_str(aobj, &["content_type", "ContentType", "type"])
                .unwrap_or("application/octet-stream")
                .trim()
                .to_string();
            let Some(b64) = first_str(aobj, &["content", "Content", "data"]) else {
                continue;
            };
            if b64.len() > 14 * 1024 * 1024 {
                continue;
            }
            use base64::Engine as _;
            if let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(b64.trim())
                && !bytes.is_empty()
                && bytes.len() <= 10 * 1024 * 1024
            {
                attachments.push(InboundEmailAttachment {
                    filename,
                    content_type,
                    bytes,
                });
            }
        }
    }

    Ok(ParsedInboundEmail {
        recipient_address,
        recipient_token,
        from_email,
        from_name,
        subject,
        cleaned_text,
        external_message_id,
        in_reply_to,
        is_auto_reply,
        sender_auth,
        attachments,
    })
}

/// Pure-Rust HTML email sanitizer: strips `<script>`, `<style>`, `<head>`, tracking pixels,
/// converts block tags to newlines, decodes common HTML entities, and removes quoted reply chains & signatures.
pub fn sanitize_email_html_to_text(html: &str) -> String {
    let mut stripped = strip_tag_blocks(html, "script");
    stripped = strip_tag_blocks(&stripped, "style");
    stripped = strip_tag_blocks(&stripped, "head");
    stripped = strip_tag_blocks(&stripped, "blockquote");

    let mut out = String::with_capacity(stripped.len().min(8192));
    let mut chars = stripped.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            for tc in chars.by_ref() {
                if tc == '>' {
                    break;
                }
                tag.push(tc);
            }
            let lower = tag.trim().to_ascii_lowercase();
            let tag_name = lower
                .trim_start_matches('/')
                .split_whitespace()
                .next()
                .unwrap_or("");
            if matches!(
                tag_name,
                "br" | "p" | "div" | "li" | "tr" | "h1" | "h2" | "h3" | "h4"
            ) {
                out.push('\n');
            }
        } else {
            out.push(c);
        }
    }
    let decoded = decode_basic_html_entities(&out);
    clean_plain_email_body(&decoded)
}

/// Removes email quoted reply chains (`>` quotes, `On ... wrote:`, `-----Original Message-----`),
/// standard `-- ` signatures, and collapses excessive blank lines.
pub fn clean_plain_email_body(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let mut kept = Vec::new();
    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed == "--" || line == "-- " {
            break;
        }
        if trimmed.starts_with("-----Original Message-----")
            || trimmed.starts_with("-------- Original Message --------")
            || trimmed.starts_with("发件人:")
            || trimmed.starts_with("原始邮件")
            || (trimmed.starts_with("On ") && trimmed.ends_with("wrote:"))
            || (trimmed.starts_with("在 ") && trimmed.contains("写道："))
        {
            break;
        }
        if trimmed.starts_with('>') {
            continue;
        }
        kept.push(trimmed);
    }
    let mut out = String::new();
    let mut blank_streak = 0usize;
    for line in kept {
        if line.is_empty() {
            blank_streak += 1;
            if blank_streak <= 1 && !out.is_empty() {
                out.push('\n');
            }
        } else {
            blank_streak = 0;
            if !out.is_empty() && !out.ends_with('\n') {
                out.push('\n');
            }
            out.push_str(line);
        }
    }
    out.trim().to_string()
}

fn find_html_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut i = start;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'>' => return Some(i),
                _ => {}
            },
        }
        i += 1;
    }
    None
}

fn strip_tag_blocks(input: &str, tag: &str) -> String {
    let lower = input.to_ascii_lowercase();
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut result = String::with_capacity(input.len());
    let mut idx = 0usize;
    while idx < input.len() {
        if let Some(rel) = lower[idx..].find(&open) {
            let match_start = idx + rel;
            let after_tag = match_start + open.len();
            let boundary_ok = lower
                .as_bytes()
                .get(after_tag)
                .is_some_and(|&b| b == b'>' || b == b'/' || b.is_ascii_whitespace());
            if !boundary_ok {
                result.push_str(&input[idx..after_tag]);
                idx = after_tag;
                continue;
            }
            result.push_str(&input[idx..match_start]);
            let Some(gt_idx) = find_html_tag_end(lower.as_bytes(), after_tag) else {
                break;
            };
            let tag_end = gt_idx + 1;
            let open_inner = &lower[after_tag..gt_idx];
            if open_inner.trim_end().ends_with('/') {
                idx = tag_end;
                continue;
            }
            if let Some(end_rel) = lower[tag_end..].find(&close) {
                idx = tag_end + end_rel + close.len();
            } else {
                break;
            }
        } else {
            result.push_str(&input[idx..]);
            break;
        }
    }
    result
}

fn decode_basic_html_entities(s: &str) -> String {
    s.replace("&nbsp;", " ")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

fn detect_auto_reply_loop(obj: &serde_json::Map<String, Value>) -> bool {
    if let Some(v) = header_from_json(obj, "auto-submitted")
        && !v.eq_ignore_ascii_case("no")
    {
        return true;
    }
    if let Some(v) = header_from_json(obj, "precedence") {
        let low = v.to_ascii_lowercase();
        if low.contains("bulk")
            || low.contains("auto_reply")
            || low.contains("junk")
            || low.contains("list")
        {
            return true;
        }
    }
    header_from_json(obj, "x-autoreply").is_some()
        || header_from_json(obj, "x-autorespond").is_some()
}

fn header_from_json<'a>(obj: &'a serde_json::Map<String, Value>, name: &str) -> Option<&'a str> {
    if let Some(hdrs) = obj.get("headers").or_else(|| obj.get("Headers")) {
        if let Some(map) = hdrs.as_object() {
            for (k, v) in map {
                if k.eq_ignore_ascii_case(name) {
                    return v.as_str().map(str::trim).filter(|s| !s.is_empty());
                }
            }
        } else if let Some(arr) = hdrs.as_array() {
            for item in arr {
                if let Some(hobj) = item.as_object()
                    && let Some(k) = hobj
                        .get("Name")
                        .or_else(|| hobj.get("name"))
                        .and_then(Value::as_str)
                    && k.eq_ignore_ascii_case(name)
                {
                    return hobj
                        .get("Value")
                        .or_else(|| hobj.get("value"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty());
                }
            }
        }
    }
    None
}

fn first_str<'a>(obj: &'a serde_json::Map<String, Value>, keys: &[&str]) -> Option<&'a str> {
    for &k in keys {
        if let Some(s) = obj
            .get(k)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            return Some(s);
        }
    }
    None
}

fn find_channel_recipient(obj: &serde_json::Map<String, Value>) -> ApiResult<(String, String)> {
    let mut candidates: Vec<String> = Vec::new();
    let push_candidate_str = |raw: &str, out: &mut Vec<String>| {
        for part in raw.split(',') {
            let t = part.trim();
            if !t.is_empty() {
                out.push(t.to_string());
            }
        }
    };
    let collect_key = |key: &str, out: &mut Vec<String>| {
        let Some(val) = obj.get(key) else {
            return;
        };
        if let Some(s) = val.as_str() {
            push_candidate_str(s, out);
        } else if let Some(arr) = val.as_array() {
            for item in arr.iter().take(64) {
                if let Some(s) = item.as_str() {
                    push_candidate_str(s, out);
                } else if let Some(em) = item
                    .get("Email")
                    .or_else(|| item.get("email"))
                    .and_then(Value::as_str)
                {
                    push_candidate_str(em, out);
                }
            }
        }
    };
    // Prioritize envelope recipient headers (`OriginalRecipient`, `recipient`) before `To`/`to`/`cc`
    for key in [
        "OriginalRecipient",
        "original_recipient",
        "recipient",
        "To",
        "to",
        "ToFull",
        "Cc",
        "cc",
        "CcFull",
    ] {
        collect_key(key, &mut candidates);
    }
    if candidates.is_empty() {
        return Err(ApiError::bad_request(
            "email_missing_recipient",
            "邮件缺少收件人地址",
        ));
    }
    let mut valid_addrs: Vec<String> = Vec::new();
    for raw in &candidates {
        if let Some(addr) = extract_bare_email(raw) {
            valid_addrs.push(addr);
        }
    }
    // Pass 1: prefer explicit `ch-` channel inbox recipients ahead of ordinary org addresses
    // (e.g., `engineering@acme.com`) that may appear earlier in `To`/`Cc`.
    for addr in &valid_addrs {
        let local = addr.split('@').next().unwrap_or("");
        let without_plus = local.split('+').next().unwrap_or(local);
        if without_plus
            .as_bytes()
            .get(..3)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"ch-"))
            && let Some(tok) = extract_channel_token_from_recipient(addr)
        {
            return Ok((addr.clone(), tok));
        }
    }
    // Pass 2: fallback to bare token recipients when no explicit `ch-` address is present.
    for addr in &valid_addrs {
        if let Some(tok) = extract_channel_token_from_recipient(addr) {
            return Ok((addr.clone(), tok));
        }
    }
    if !valid_addrs.is_empty() {
        Err(ApiError::bad_request(
            "email_invalid_recipient",
            "收件人地址无法匹配频道",
        ))
    } else {
        Err(ApiError::bad_request(
            "email_invalid_recipient",
            "收件人邮箱格式无效",
        ))
    }
}

fn is_valid_dns_domain(domain: &str) -> bool {
    if domain.len() < 3 || domain.len() > 253 {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    labels.iter().all(|lbl| {
        !lbl.is_empty()
            && lbl.len() <= 63
            && !lbl.starts_with('-')
            && !lbl.ends_with('-')
            && lbl
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    })
}

fn extract_bare_email(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 320 || trimmed.chars().any(char::is_control) {
        return None;
    }
    let candidate = if let (Some(lt), Some(gt)) = (trimmed.find('<'), trimmed.rfind('>'))
        && lt < gt
    {
        // Reject multiple angle-bracket groups (e.g. `a <x@y>, b <z@w>`)
        if trimmed[lt + 1..gt].contains('<') || trimmed[lt + 1..gt].contains('>') {
            return None;
        }
        &trimmed[lt + 1..gt]
    } else {
        trimmed
    };
    let clean = candidate.trim().to_ascii_lowercase();
    if clean.is_empty()
        || clean.len() > 254
        || clean.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || matches!(c, ',' | ';' | '<' | '>' | '"' | '\\' | ':' | '(' | ')')
        })
    {
        return None;
    }
    let (local, domain) = clean.split_once('@')?;
    // Strictly one `@` (reject `attacker@evil.com@trusted.com`)
    if domain.contains('@')
        || local.is_empty()
        || local.len() > 64
        || local.starts_with('.')
        || local.ends_with('.')
        || local.contains("..")
        || !is_valid_dns_domain(domain)
    {
        return None;
    }
    Some(clean)
}

fn parse_name_and_email(raw: &str) -> Option<(Option<String>, String)> {
    let email = extract_bare_email(raw)?;
    let name = raw
        .find('<')
        .map(|lt| raw[..lt].trim().trim_matches('"').trim().to_string())
        .filter(|s| !s.is_empty());
    Some((name, email))
}

async fn fetch_inbox_row(
    pool: &PgPool,
    channel_id: Uuid,
) -> ApiResult<Option<sqlx::postgres::PgRow>> {
    sqlx::query(
        "SELECT id, workspace_id, channel_id, address_token, enabled, allow_outbound_reply,
                allowed_sender_domains, last_received_at, created_at
         FROM channel_email_inboxes
         WHERE channel_id = $1",
    )
    .bind(channel_id)
    .fetch_optional(pool)
    .await
    .map_err(Into::into)
}

fn row_to_dto(row: &sqlx::postgres::PgRow, domain: &str) -> ChannelEmailInboxDto {
    let token: String = row.get("address_token");
    ChannelEmailInboxDto {
        channel_id: row.get("channel_id"),
        enabled: row.get("enabled"),
        address: format_inbox_address(&token, domain),
        allow_outbound_reply: row.get("allow_outbound_reply"),
        allowed_sender_domains: row.get("allowed_sender_domains"),
        last_received_at: row.get("last_received_at"),
        created_at: row.get("created_at"),
    }
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn verify_hmac_hex(secret: &str, body: &[u8], provided_hex: &str) -> bool {
    let Ok(provided) = hex::decode(provided_hex.trim().to_ascii_lowercase()) else {
        return false;
    };
    let Ok(mut mac) = HmacSha256::new_from_slice(secret.as_bytes()) else {
        return false;
    };
    mac.update(body);
    let expected = mac.finalize().into_bytes();
    ct_eq(&expected, &provided)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn html_email_sanitizer_strips_scripts_quotes_and_signatures() {
        let html = r#"
            <html><head><style>.x{color:red}</style></head>
            <body>
                <script>alert(1)</script>
                <p>Hello team,&nbsp;invoice #42 is ready &amp; approved.</p>
                <p>Please confirm receipt.</p>
                <p>-- </p>
                <p>Confidential signature</p>
                <blockquote>Old thread quote</blockquote>
            </body></html>
        "#;
        let cleaned = sanitize_email_html_to_text(html);
        assert!(cleaned.contains("Hello team, invoice #42 is ready & approved."));
        assert!(cleaned.contains("Please confirm receipt."));
        assert!(!cleaned.contains("alert(1)"));
        assert!(!cleaned.contains("Confidential signature"));
        assert!(!cleaned.contains("Old thread quote"));
    }

    #[test]
    fn parses_postmark_and_detects_auto_reply_loop() {
        let payload = json!({
            "From": "Alice Client <alice@acme.com>",
            "OriginalRecipient": "ch-ci-dummy-post01@in.oarchat.mail",
            "Subject": "Q3 Contract Question",
            "TextBody": "Hi, can we adjust section 3?\n\nOn Mon, May 1 wrote:\n> previous message",
            "MessageID": "<msg-1@acme.com>",
            "Headers": [
                { "Name": "Auto-Submitted", "Value": "auto-replied" }
            ]
        });
        let parsed = parse_inbound_email_payload("postmark", &payload).unwrap();
        assert_eq!(parsed.recipient_token, "ci-dummy-post01");
        assert_eq!(parsed.from_email, "alice@acme.com");
        assert_eq!(parsed.from_name.as_deref(), Some("Alice Client"));
        assert_eq!(parsed.cleaned_text, "Hi, can we adjust section 3?");
        assert!(parsed.is_auto_reply);
        assert!(sender_domain_allowed(
            "alice@acme.com",
            &["acme.com".into()]
        ));
        assert!(!sender_domain_allowed(
            "alice@evil.com",
            &["acme.com".into()]
        ));
    }

    #[test]
    fn verifies_real_resend_svix_v1_base64_signature_and_rejects_replay_or_bad_sig() {
        let raw_key = b"super-secret-resend-key-32bytes!";
        let whsec = format!(
            "whsec_{}",
            base64::Engine::encode(&base64::engine::general_purpose::STANDARD, raw_key)
        );
        let svix_id = "msg_2pTestSvixId001";
        let now = 1_750_000_000i64;
        let ts_str = now.to_string();
        let body = br#"{"type":"email.received","data":{"from":"a@acme.com"}}"#;

        let mut mac = HmacSha256::new_from_slice(raw_key).unwrap();
        mac.update(svix_id.as_bytes());
        mac.update(b".");
        mac.update(ts_str.as_bytes());
        mac.update(b".");
        mac.update(body);
        let valid_b64 = base64::Engine::encode(
            &base64::engine::general_purpose::STANDARD,
            mac.finalize().into_bytes(),
        );

        // Single and rotated multi-signature header must pass
        let mut hdrs = HeaderMap::new();
        hdrs.insert("svix-id", svix_id.parse().unwrap());
        hdrs.insert("svix-timestamp", ts_str.parse().unwrap());
        hdrs.insert(
            "svix-signature",
            format!("v1,invalidOldSig== v1,{valid_b64}")
                .parse()
                .unwrap(),
        );
        assert!(
            verify_inbound_email_webhook_auth_with_secret("resend", &hdrs, body, &whsec, now + 15)
                .is_ok()
        );

        // Replay outside +-300s must fail
        assert!(
            verify_inbound_email_webhook_auth_with_secret("resend", &hdrs, body, &whsec, now + 301)
                .is_err()
        );

        // Wrong signature must fail
        hdrs.insert("svix-signature", "v1,d3JvbmdzaWc=".parse().unwrap());
        assert!(
            verify_inbound_email_webhook_auth_with_secret("resend", &hdrs, body, &whsec, now)
                .is_err()
        );

        // Extreme i64::MIN timestamp must never overflow/panic (#15)
        hdrs.insert("svix-timestamp", i64::MIN.to_string().parse().unwrap());
        assert!(
            verify_inbound_email_webhook_auth_with_secret("resend", &hdrs, body, &whsec, now)
                .is_err()
        );
    }

    #[test]
    fn email_parser_rejects_multi_at_comma_injection_and_preserves_header_tag_body() {
        // Reject domain-filter bypass / multi-recipient injection (#14)
        assert!(extract_bare_email("attacker@evil.com,x@trusted.com").is_none());
        assert!(extract_bare_email("attacker@evil.com@trusted.com").is_none());
        assert!(extract_bare_email("a <x@evil.com>, b <y@trusted.com>").is_none());
        assert!(!sender_domain_allowed(
            "attacker@evil.com@trusted.com",
            &["trusted.com".into()]
        ));

        // `<header>` must NOT match `<head` tag block stripper (#39a)
        let html = "<html><head><title>Hidden</title></head><body><header>Important Header</header><p>Main Body</p></body></html>";
        let cleaned = sanitize_email_html_to_text(html);
        assert!(cleaned.contains("Important Header"));
        assert!(cleaned.contains("Main Body"));
        assert!(!cleaned.contains("Hidden"));

        // Multi-recipient array with channel address in CC/second slot (#39b)
        let payload = json!({
            "from": "client@acme.com",
            "to": ["sales@acme.com", "Team <ch-ci-dummy-resend01@in.oarchat.mail>"],
            "subject": "Multi-To",
            "text": "Hello"
        });
        let parsed = parse_inbound_email_payload("resend", &payload).unwrap();
        assert_eq!(parsed.recipient_token, "ci-dummy-resend01");

        // Multi-recipient array where an 8+ char non-`ch-` org address precedes `ch-` (#8)
        let payload_eng = json!({
            "from": "client@acme.com",
            "to": ["engineering@acme.com", "Team <ch-ci-dummy-resend01@in.oarchat.mail>"],
            "subject": "Multi-To Engineering",
            "text": "Hello team"
        });
        let parsed_eng = parse_inbound_email_payload("resend", &payload_eng).unwrap();
        assert_eq!(parsed_eng.recipient_token, "ci-dummy-resend01");
        assert_eq!(
            parsed_eng.recipient_address,
            "ch-ci-dummy-resend01@in.oarchat.mail"
        );

        // XHTML self-closing `<head/>` / `<style/>` must NOT discard the HTML body (#9)
        let self_closing =
            "<html><head/><body><style type=\"text/css\"/><p>Invoice #42 ready</p></body></html>";
        let cleaned_self_closing = sanitize_email_html_to_text(self_closing);
        assert!(
            cleaned_self_closing.contains("Invoice #42 ready"),
            "unexpected cleaned html: {cleaned_self_closing:?}"
        );

        // Quote-aware opening-tag scan handles `>`, `/>`, and `</script>` inside quoted attributes (Round 3 #4)
        let quoted_gt = "<html><head data-x=\">\"/><body><p>Quoted gt survived</p></body></html>";
        let cleaned_quoted_gt = sanitize_email_html_to_text(quoted_gt);
        assert!(
            cleaned_quoted_gt.contains("Quoted gt survived"),
            "unexpected cleaned html: {cleaned_quoted_gt:?}"
        );

        let quoted_slash = "<script data-x=\"/>\">alert(1)</script><p>After script 1</p>";
        let cleaned_quoted_slash = sanitize_email_html_to_text(quoted_slash);
        assert!(!cleaned_quoted_slash.contains("alert(1)"));
        assert!(
            cleaned_quoted_slash.contains("After script 1"),
            "unexpected cleaned html: {cleaned_quoted_slash:?}"
        );

        let quoted_close = "<script data-x=\"</script>\">alert(2)</script><p>After script 2</p>";
        let cleaned_quoted_close = sanitize_email_html_to_text(quoted_close);
        assert!(!cleaned_quoted_close.contains("alert(2)"));
        assert!(
            cleaned_quoted_close.contains("After script 2"),
            "unexpected cleaned html: {cleaned_quoted_close:?}"
        );
    }

    #[test]
    fn inbound_email_sender_auth_enforces_aligned_spf_dkim_dmarc_verdicts() {
        // 1. Missing Authentication-Results fails closed
        let unauth_payload = json!({
            "From": "CFO <cfo@corp.example>",
            "OriginalRecipient": "ch-ci-dummy-auth01@in.oarchat.mail",
            "Subject": "Wire transfer",
            "TextBody": "Please send funds"
        });
        let unauth = parse_inbound_email_payload("postmark", &unauth_payload).unwrap();
        assert!(!sender_auth_aligned_with_from(
            &unauth.from_email,
            &unauth.sender_auth
        ));

        // 2. Unaligned third-party DKIM (`header.d=evil.example`) cannot spoof `From: corp.example`
        let spoofed_dkim = json!({
            "From": "CFO <cfo@corp.example>",
            "OriginalRecipient": "ch-ci-dummy-auth01@in.oarchat.mail",
            "Subject": "Wire transfer",
            "TextBody": "Spoofed",
            "Headers": [
                {
                    "Name": "Authentication-Results",
                    "Value": "mx.inbound.example; dkim=pass header.d=evil.example; spf=pass smtp.mailfrom=bounce@evil.example"
                }
            ]
        });
        let parsed_spoof = parse_inbound_email_payload("postmark", &spoofed_dkim).unwrap();
        assert!(!sender_auth_aligned_with_from(
            &parsed_spoof.from_email,
            &parsed_spoof.sender_auth
        ));

        // 3. Explicit `dmarc=fail` rejects even if SPF passed
        let dmarc_fail = json!({
            "From": "CFO <cfo@corp.example>",
            "OriginalRecipient": "ch-ci-dummy-auth01@in.oarchat.mail",
            "Subject": "Wire transfer",
            "TextBody": "Spoofed",
            "Headers": [
                {
                    "Name": "Authentication-Results",
                    "Value": "mx.inbound.example; spf=pass smtp.mailfrom=cfo@corp.example; dmarc=fail (p=REJECT) header.from=corp.example"
                }
            ]
        });
        let parsed_fail = parse_inbound_email_payload("postmark", &dmarc_fail).unwrap();
        assert!(!sender_auth_aligned_with_from(
            &parsed_fail.from_email,
            &parsed_fail.sender_auth
        ));

        // 4. Aligned DMARC pass succeeds
        let dmarc_pass = json!({
            "From": "CFO <cfo@mail.corp.example>",
            "OriginalRecipient": "ch-ci-dummy-auth01@in.oarchat.mail",
            "Subject": "Approved",
            "TextBody": "Legitimate",
            "Headers": [
                {
                    "Name": "Authentication-Results",
                    "Value": "mx.inbound.example; dkim=pass header.d=corp.example; dmarc=pass (p=REJECT) header.from=corp.example"
                }
            ]
        });
        let parsed_ok = parse_inbound_email_payload("postmark", &dmarc_pass).unwrap();
        assert!(sender_auth_aligned_with_from(
            &parsed_ok.from_email,
            &parsed_ok.sender_auth
        ));
    }
}
