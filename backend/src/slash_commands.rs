//! Custom Slash Commands, one-time `response_url` tokens, and SSRF-safe HMAC-SHA256
//! outbound callback dispatch for Custom Slash Commands & Action Cards.

use crate::dynamic_config::ConfigCrypto;
use crate::error::{ApiError, ApiResult};
use crate::net_guard::{SsrfSafeDnsResolver, ensure_ssrf_safe_url, read_bounded_response_text};
use chrono::{Duration, Utc};
use hmac::{Hmac, Mac};
use oarchat_protocol::{
    CreateCustomSlashCommandRequest, CreatedCustomSlashCommandDto, CustomSlashCommandDto,
    StructuredCardDto, UpdateCustomSlashCommandRequest,
};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::sync::Arc;
use std::time::{Duration as StdDuration, Instant};
use uuid::Uuid;

type HmacSha256 = Hmac<Sha256>;
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
const RESERVED_BUILTIN_COMMANDS: &[&str] = &[
    "meet", "status", "dnd", "me", "remind", "note", "issue", "help",
];
const MAX_COMMANDS_PER_WORKSPACE: i64 = 50;
const RESPONSE_TOKEN_TTL_MINUTES: i64 = 30;
const MAX_CALLBACK_RESPONSE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone)]
pub struct ResolvedSlashCommand {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub command: String,
    pub callback_url: String,
    pub signing_secret_enc: Vec<u8>,
    pub default_ephemeral: bool,
    pub enabled: bool,
}

#[derive(Debug, Clone)]
pub struct ConsumedResponseToken {
    pub workspace_id: Uuid,
    pub channel_id: Uuid,
    pub parent_id: Option<Uuid>,
    pub user_id: Uuid,
    pub command_name: String,
    pub default_ephemeral: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ExternalCallbackReply {
    #[serde(default)]
    pub response_type: Option<String>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub card: Option<StructuredCardDto>,
    #[serde(default)]
    pub ephemeral_text: Option<String>,
    #[serde(default)]
    pub resolved_label: Option<String>,
}

pub fn normalize_command_name(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim().trim_start_matches('/').to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 32 {
        return Err(ApiError::bad_request(
            "invalid_command_name",
            "命令名称需为 1–32 个小写字母、数字、下划线或连字符",
        ));
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err(ApiError::bad_request(
            "invalid_command_name",
            "命令名称不能为空",
        ));
    };
    if !first.is_ascii_lowercase()
        || !chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
    {
        return Err(ApiError::bad_request(
            "invalid_command_name",
            "命令名称必须以小写字母开头，且仅包含 a-z、0-9、_ 或 -",
        ));
    }
    if RESERVED_BUILTIN_COMMANDS.contains(&trimmed.as_str()) {
        return Err(ApiError::bad_request(
            "reserved_command_name",
            format!("/{trimmed} 是 OarChat 内置指令，不能被覆盖"),
        ));
    }
    Ok(trimmed)
}

pub fn validate_callback_url(raw: &str, allow_loopback: bool) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "invalid_callback_url",
            "回调地址无效或超过 1024 字符",
        ));
    }
    let parsed = reqwest::Url::parse(trimmed)
        .map_err(|_| ApiError::bad_request("invalid_callback_url", "回调地址不是合法的 URL"))?;
    let scheme_ok = parsed.scheme() == "https" || (allow_loopback && parsed.scheme() == "http");
    if !scheme_ok {
        return Err(ApiError::bad_request(
            "invalid_callback_url",
            "安全策略要求回调地址必须使用 https:// 协议",
        ));
    }
    ensure_ssrf_safe_url(&parsed, allow_loopback).map_err(|reason| {
        ApiError::bad_request(
            "callback_url_ssrf_blocked",
            format!("回调地址被 SSRF 防护策略拦截：{reason}"),
        )
    })?;
    Ok(parsed.to_string())
}

pub fn sign_oarchat_webhook(secret: &str, timestamp: i64, raw_body: &[u8]) -> String {
    let mut mac =
        HmacSha256::new_from_slice(secret.as_bytes()).expect("HMAC accepts arbitrary key lengths");
    mac.update(format!("v0:{timestamp}:").as_bytes());
    mac.update(raw_body);
    let hex_sig = hex::encode(mac.finalize().into_bytes());
    format!("v0={hex_sig}")
}

fn generate_signing_secret() -> String {
    let mut rng = rand::thread_rng();
    let sfx: String = (0..32)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect();
    format!("oar_whsec_{sfx}")
}

fn generate_response_token() -> String {
    let mut rng = rand::thread_rng();
    let sfx: String = (0..40)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect();
    format!("oar_resp_{sfx}")
}

fn sha256_hex(s: &str) -> String {
    format!("{:x}", Sha256::digest(s.trim().as_bytes()))
}

fn encrypt_secret(crypto: &ConfigCrypto, secret: &str) -> ApiResult<Vec<u8>> {
    let mut m = Map::new();
    m.insert("secret".into(), Value::String(secret.to_string()));
    crypto
        .encrypt_json("slash_command_secret", &m)
        .map_err(ApiError::Internal)
}

pub fn decrypt_secret(crypto: &ConfigCrypto, enc: &[u8]) -> ApiResult<String> {
    let map = crypto
        .decrypt_json("slash_command_secret", enc)
        .map_err(ApiError::Internal)?;
    map.get("secret")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("missing secret field")))
}

pub async fn list_workspace_slash_commands(
    pool: &PgPool,
    workspace_id: Uuid,
    include_sensitive: bool,
) -> ApiResult<Vec<CustomSlashCommandDto>> {
    let sql = if include_sensitive {
        "SELECT id, workspace_id, command, description, usage_hint, callback_url,
                default_ephemeral, enabled, last_latency_ms, last_status_code, created_at
         FROM custom_slash_commands
         WHERE workspace_id = $1
         ORDER BY command ASC"
    } else {
        "SELECT id, workspace_id, command, description, usage_hint, callback_url,
                default_ephemeral, enabled, last_latency_ms, last_status_code, created_at
         FROM custom_slash_commands
         WHERE workspace_id = $1 AND enabled = true
         ORDER BY command ASC"
    };
    let rows = sqlx::query(sql).bind(workspace_id).fetch_all(pool).await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let mut dto = row_to_dto(row);
            if !include_sensitive {
                dto.callback_url.clear();
                dto.last_latency_ms = None;
                dto.last_status_code = None;
            }
            dto
        })
        .collect())
}

pub async fn create_workspace_slash_command(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: &CreateCustomSlashCommandRequest,
    crypto: &ConfigCrypto,
    allow_loopback: bool,
) -> ApiResult<CreatedCustomSlashCommandDto> {
    let command = normalize_command_name(&req.command)?;
    let callback_url = validate_callback_url(&req.callback_url, allow_loopback)?;
    let description: String = req.description.trim().chars().take(160).collect();
    let usage_hint: String = req.usage_hint.trim().chars().take(120).collect();

    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let count: i64 =
        sqlx::query_scalar("SELECT count(*) FROM custom_slash_commands WHERE workspace_id = $1")
            .bind(workspace_id)
            .fetch_one(&mut *tx)
            .await?;
    if count >= MAX_COMMANDS_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "slash_command_limit",
            format!("每个工作区最多配置 {MAX_COMMANDS_PER_WORKSPACE} 个自定义斜杠命令"),
        ));
    }
    let exists: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM custom_slash_commands WHERE workspace_id = $1 AND command = $2)",
    )
    .bind(workspace_id)
    .bind(&command)
    .fetch_one(&mut *tx)
    .await?;
    if exists {
        return Err(ApiError::conflict(
            "command_already_exists",
            format!("命令 /{command} 已存在"),
        ));
    }

    let secret = generate_signing_secret();
    let secret_enc = encrypt_secret(crypto, &secret)?;
    let secret_hash = sha256_hex(&secret);
    let id = Uuid::new_v4();
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO custom_slash_commands
         (id, workspace_id, command, description, usage_hint, callback_url,
          signing_secret_enc, signing_secret_hash, default_ephemeral, enabled, created_by, created_at, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, true, $10, $11, $11)",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(&command)
    .bind(&description)
    .bind(&usage_hint)
    .bind(&callback_url)
    .bind(&secret_enc)
    .bind(&secret_hash)
    .bind(req.default_ephemeral)
    .bind(actor_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(CreatedCustomSlashCommandDto {
        command: CustomSlashCommandDto {
            id,
            workspace_id,
            command,
            description,
            usage_hint,
            callback_url,
            default_ephemeral: req.default_ephemeral,
            enabled: true,
            has_signing_secret: true,
            last_latency_ms: None,
            last_status_code: None,
            created_at: now,
        },
        signing_secret: secret,
    })
}

pub async fn update_workspace_slash_command(
    pool: &PgPool,
    workspace_id: Uuid,
    command_id: Uuid,
    req: &UpdateCustomSlashCommandRequest,
    allow_loopback: bool,
) -> ApiResult<CustomSlashCommandDto> {
    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let row = sqlx::query(
        "SELECT id, workspace_id, command, description, usage_hint, callback_url,
                default_ephemeral, enabled, last_latency_ms, last_status_code, created_at
         FROM custom_slash_commands
         WHERE id = $1 AND workspace_id = $2
         FOR UPDATE",
    )
    .bind(command_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let description: String = match req.description.as_deref() {
        Some(d) => d.trim().chars().take(160).collect(),
        None => row.get("description"),
    };
    let usage_hint: String = match req.usage_hint.as_deref() {
        Some(h) => h.trim().chars().take(120).collect(),
        None => row.get("usage_hint"),
    };
    let callback_url: String = match req.callback_url.as_deref() {
        Some(u) => validate_callback_url(u, allow_loopback)?,
        None => row.get("callback_url"),
    };
    let default_ephemeral: bool = req
        .default_ephemeral
        .unwrap_or_else(|| row.get("default_ephemeral"));
    let enabled: bool = req.enabled.unwrap_or_else(|| row.get("enabled"));

    sqlx::query(
        "UPDATE custom_slash_commands
         SET description = $2, usage_hint = $3, callback_url = $4,
             default_ephemeral = $5, enabled = $6, updated_at = now()
         WHERE id = $1",
    )
    .bind(command_id)
    .bind(&description)
    .bind(&usage_hint)
    .bind(&callback_url)
    .bind(default_ephemeral)
    .bind(enabled)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(CustomSlashCommandDto {
        id: command_id,
        workspace_id,
        command: row.get("command"),
        description,
        usage_hint,
        callback_url,
        default_ephemeral,
        enabled,
        has_signing_secret: true,
        last_latency_ms: row.get("last_latency_ms"),
        last_status_code: row.get("last_status_code"),
        created_at: row.get("created_at"),
    })
}

pub async fn rotate_slash_command_secret(
    pool: &PgPool,
    workspace_id: Uuid,
    command_id: Uuid,
    crypto: &ConfigCrypto,
) -> ApiResult<CreatedCustomSlashCommandDto> {
    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let secret = generate_signing_secret();
    let secret_enc = encrypt_secret(crypto, &secret)?;
    let secret_hash = sha256_hex(&secret);
    let row = sqlx::query(
        "UPDATE custom_slash_commands
         SET signing_secret_enc = $3, signing_secret_hash = $4, updated_at = now()
         WHERE id = $1 AND workspace_id = $2
         RETURNING id, workspace_id, command, description, usage_hint, callback_url,
                   default_ephemeral, enabled, last_latency_ms, last_status_code, created_at",
    )
    .bind(command_id)
    .bind(workspace_id)
    .bind(&secret_enc)
    .bind(&secret_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    tx.commit().await?;
    Ok(CreatedCustomSlashCommandDto {
        command: row_to_dto(row),
        signing_secret: secret,
    })
}

pub async fn delete_workspace_slash_command(
    pool: &PgPool,
    workspace_id: Uuid,
    command_id: Uuid,
) -> ApiResult<()> {
    let affected =
        sqlx::query("DELETE FROM custom_slash_commands WHERE id = $1 AND workspace_id = $2")
            .bind(command_id)
            .bind(workspace_id)
            .execute(pool)
            .await?
            .rows_affected();
    if affected == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub async fn find_active_slash_command(
    pool: &PgPool,
    workspace_id: Uuid,
    raw_command: &str,
) -> ApiResult<ResolvedSlashCommand> {
    let clean = raw_command
        .trim()
        .trim_start_matches('/')
        .to_ascii_lowercase();
    let row = sqlx::query(
        "SELECT id, workspace_id, command, callback_url, signing_secret_enc, default_ephemeral, enabled
         FROM custom_slash_commands
         WHERE workspace_id = $1 AND command = $2 AND enabled = true",
    )
    .bind(workspace_id)
    .bind(&clean)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        ApiError::bad_request(
            "unknown_slash_command",
            format!("未找到已启用的自定义命令 /{clean}"),
        )
    })?;
    Ok(ResolvedSlashCommand {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        command: row.get("command"),
        callback_url: row.get("callback_url"),
        signing_secret_enc: row.get("signing_secret_enc"),
        default_ephemeral: row.get("default_ephemeral"),
        enabled: row.get("enabled"),
    })
}

pub async fn record_command_metrics(
    pool: &PgPool,
    command_id: Uuid,
    latency_ms: i32,
    status_code: i32,
) {
    let _ = sqlx::query(
        "UPDATE custom_slash_commands
         SET last_latency_ms = $2, last_status_code = $3, updated_at = now()
         WHERE id = $1",
    )
    .bind(command_id)
    .bind(latency_ms)
    .bind(status_code)
    .execute(pool)
    .await;
}

#[allow(clippy::too_many_arguments)]
pub async fn issue_response_token(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    user_id: Uuid,
    command_name: &str,
    default_ephemeral: bool,
) -> ApiResult<String> {
    let token = generate_response_token();
    let token_hash = sha256_hex(&token);
    let expires_at = Utc::now() + Duration::minutes(RESPONSE_TOKEN_TTL_MINUTES);
    sqlx::query(
        "INSERT INTO slash_response_tokens
         (id, token_hash, workspace_id, channel_id, parent_id, user_id, command_name, default_ephemeral, expires_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(Uuid::new_v4())
    .bind(&token_hash)
    .bind(workspace_id)
    .bind(channel_id)
    .bind(parent_id)
    .bind(user_id)
    .bind(command_name)
    .bind(default_ephemeral)
    .bind(expires_at)
    .execute(pool)
    .await?;
    Ok(token)
}

pub async fn consume_response_token(
    pool: &PgPool,
    raw_token: &str,
) -> ApiResult<ConsumedResponseToken> {
    let trimmed = raw_token.trim();
    if trimmed.is_empty() || trimmed.len() > 128 {
        return Err(ApiError::NotFound);
    }
    let row = sqlx::query(
        "UPDATE slash_response_tokens t
         SET used_count = t.used_count + 1
         WHERE t.token_hash = $1
           AND t.expires_at > now()
           AND t.used_count < t.max_uses
           AND EXISTS (
               SELECT 1 FROM workspaces w
               WHERE w.id = t.workspace_id AND w.suspended_at IS NULL
           )
           AND EXISTS (
               SELECT 1 FROM memberships wm
               JOIN users u ON u.id = wm.user_id
               WHERE wm.workspace_id = t.workspace_id
                 AND wm.user_id = t.user_id
                 AND wm.deactivated_at IS NULL
                 AND wm.role <> 'guest'
                 AND u.deactivated_at IS NULL
           )
           AND EXISTS (
               SELECT 1 FROM channel_members cm
               WHERE cm.channel_id = t.channel_id AND cm.user_id = t.user_id
           )
           AND EXISTS (
               SELECT 1 FROM custom_slash_commands csc
               WHERE csc.workspace_id = t.workspace_id
                 AND csc.command = t.command_name
                 AND csc.enabled = true
           )
         RETURNING t.workspace_id, t.channel_id, t.parent_id, t.user_id, t.command_name, t.default_ephemeral",
    )
    .bind(sha256_hex(trimmed))
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        ApiError::unauthorized(
            "response_token_expired",
            "一次性 response_url 已过期、已失效或超过使用次数上限",
        )
    })?;
    Ok(ConsumedResponseToken {
        workspace_id: row.get("workspace_id"),
        channel_id: row.get("channel_id"),
        parent_id: row.get("parent_id"),
        user_id: row.get("user_id"),
        command_name: row.get("command_name"),
        default_ephemeral: row.get("default_ephemeral"),
    })
}

pub async fn purge_expired_response_tokens(pool: &PgPool) -> anyhow::Result<u64> {
    let res = sqlx::query("DELETE FROM slash_response_tokens WHERE expires_at <= now()")
        .execute(pool)
        .await?;
    Ok(res.rows_affected())
}

static CALLBACK_CLIENT_STRICT: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(|| build_callback_http_client(false));
static CALLBACK_CLIENT_LOOPBACK: std::sync::LazyLock<reqwest::Client> =
    std::sync::LazyLock::new(|| build_callback_http_client(true));

fn build_callback_http_client(allow_loopback: bool) -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .dns_resolver(Arc::new(SsrfSafeDnsResolver::new(allow_loopback)))
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(StdDuration::from_secs(3))
        .timeout(StdDuration::from_secs(5))
        .user_agent(concat!("oarchat-server/", env!("CARGO_PKG_VERSION")))
        .build()
        .expect("valid signed callback HTTP client")
}

/// Sends an SSRF-protected, HMAC-SHA256-signed POST request to a custom Slash Command
/// or Action Card callback URL with a 5-second hard timeout and zero redirects.
pub async fn dispatch_signed_callback(
    callback_url: &str,
    signing_secret: &str,
    payload: &Value,
    allow_loopback: bool,
) -> ApiResult<(u16, i32, Option<ExternalCallbackReply>)> {
    let validated = validate_callback_url(callback_url, allow_loopback)?;
    let client = if allow_loopback {
        &*CALLBACK_CLIENT_LOOPBACK
    } else {
        &*CALLBACK_CLIENT_STRICT
    };

    let body_bytes = serde_json::to_vec(payload)
        .map_err(|e| ApiError::Internal(anyhow::anyhow!("callback serialize failed: {e}")))?;
    let ts = Utc::now().timestamp();
    let sig = sign_oarchat_webhook(signing_secret, ts, &body_bytes);

    let start = Instant::now();
    let resp = client
        .post(&validated)
        .header(http::header::CONTENT_TYPE, "application/json")
        .header("X-OarChat-Timestamp", ts.to_string())
        .header("X-OarChat-Signature", sig)
        .body(body_bytes)
        .send()
        .await
        .map_err(|err| {
            tracing::warn!(error = %err.without_url(), "signed callback request failed");
            ApiError::bad_request("callback_unreachable", "外部回调服务不可达或响应超时（5s）")
        })?;
    let latency_ms = start.elapsed().as_millis().min(i32::MAX as u128) as i32;
    let status = resp.status().as_u16();
    let raw_text = read_bounded_response_text(resp, MAX_CALLBACK_RESPONSE_BYTES)
        .await
        .unwrap_or_default();

    if !(200..300).contains(&status) {
        return Ok((status, latency_ms, None));
    }
    let trimmed = raw_text.trim();
    if trimmed.is_empty() {
        return Ok((status, latency_ms, None));
    }
    let parsed = serde_json::from_str::<ExternalCallbackReply>(trimmed).ok();
    Ok((status, latency_ms, parsed))
}

fn row_to_dto(row: sqlx::postgres::PgRow) -> CustomSlashCommandDto {
    CustomSlashCommandDto {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        command: row.get("command"),
        description: row.get("description"),
        usage_hint: row.get("usage_hint"),
        callback_url: row.get("callback_url"),
        default_ephemeral: row.get("default_ephemeral"),
        enabled: row.get("enabled"),
        has_signing_secret: true,
        last_latency_ms: row.get("last_latency_ms"),
        last_status_code: row.get("last_status_code"),
        created_at: row.get("created_at"),
    }
}

/// Loads and decrypts the HMAC signing secret for a custom slash command by ID or name.
pub async fn load_slash_command_signing_secret(
    pool: &PgPool,
    crypto: &ConfigCrypto,
    workspace_id: Uuid,
    command_id: Option<Uuid>,
    command_name: Option<&str>,
) -> ApiResult<Option<String>> {
    let enc: Option<Vec<u8>> = if let Some(cid) = command_id {
        sqlx::query_scalar(
            "SELECT signing_secret_enc FROM custom_slash_commands WHERE id = $1 AND workspace_id = $2",
        )
        .bind(cid)
        .bind(workspace_id)
        .fetch_optional(pool)
        .await?
    } else if let Some(name) = command_name {
        sqlx::query_scalar(
            "SELECT signing_secret_enc FROM custom_slash_commands WHERE workspace_id = $1 AND command = $2",
        )
        .bind(workspace_id)
        .bind(name)
        .fetch_optional(pool)
        .await?
    } else {
        None
    };
    match enc {
        Some(bytes) => Ok(Some(decrypt_secret(crypto, &bytes)?)),
        None => Ok(None),
    }
}

/// Derives an unforgeable server-keyed HMAC secret for Action Card callbacks when no
/// per-integration signing secret (webhook / slash command) is bound to the card.
pub fn derive_card_action_secret(
    server_secret: &str,
    workspace_id: Uuid,
    message_id: Uuid,
) -> String {
    let mut mac = HmacSha256::new_from_slice(server_secret.as_bytes())
        .expect("HMAC-SHA256 accepts any server secret length");
    mac.update(format!("oarchat-card-action-v1:{workspace_id}:{message_id}").as_bytes());
    format!("oar_card_{}", hex::encode(mac.finalize().into_bytes()))
}

/// Strips server-only fields (such as `callback_url`) from a `StructuredCardDto` before sending it to clients.
pub fn sanitize_card_for_client(card: &StructuredCardDto) -> StructuredCardDto {
    let mut cleaned = card.clone();
    cleaned.callback_url = None;
    cleaned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_name_validation_blocks_builtins_and_invalid_chars() {
        assert_eq!(normalize_command_name("/deploy").unwrap(), "deploy");
        assert_eq!(
            normalize_command_name("ops_status-2").unwrap(),
            "ops_status-2"
        );
        assert!(normalize_command_name("/meet").is_err());
        assert!(normalize_command_name("/remind").is_err());
        assert!(normalize_command_name("/note").is_err());
        assert!(normalize_command_name("123bad").is_err());
        assert!(normalize_command_name("bad space").is_err());
    }

    #[test]
    fn callback_url_enforces_https_and_ssrf_guard() {
        assert!(validate_callback_url("https://ops.example.com/slash", false).is_ok());
        assert!(validate_callback_url("http://ops.example.com/slash", false).is_err());
        assert!(validate_callback_url("https://169.254.169.254/latest", false).is_err());
        assert!(validate_callback_url("https://127.0.0.1/slash", false).is_err());
        assert!(validate_callback_url("https://localhost/slash", false).is_err());
        assert!(validate_callback_url("http://127.0.0.1:9999/slash", true).is_ok());
    }

    #[test]
    fn hmac_signature_is_deterministic_v0_hex() {
        let sig =
            sign_oarchat_webhook("oar_whsec_test", 1_700_000_000, br#"{"command":"/deploy"}"#);
        assert!(sig.starts_with("v0="));
        assert_eq!(sig.len(), 3 + 64);
        assert_eq!(
            sig,
            sign_oarchat_webhook("oar_whsec_test", 1_700_000_000, br#"{"command":"/deploy"}"#)
        );
    }

    #[test]
    fn card_action_secret_requires_server_secret_and_is_unforgeable() {
        let ws = Uuid::new_v4();
        let msg = Uuid::new_v4();
        let a = derive_card_action_secret("server-master-secret-A", ws, msg);
        let b = derive_card_action_secret("server-master-secret-B", ws, msg);
        let public_only = format!(
            "oar_card_{}",
            sha256_hex(&format!("{ws}:{msg}:card-action-v1"))
        );
        assert_ne!(a, b);
        assert_ne!(a, public_only);
        assert_eq!(
            a,
            derive_card_action_secret("server-master-secret-A", ws, msg)
        );
    }
}
