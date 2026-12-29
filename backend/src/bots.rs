//! Workspace Bots & scoped Bearer REST API (messages, cards, ephemeral, R2 file upload).

use crate::dynamic_config::ConfigCrypto;
use crate::error::{ApiError, ApiResult};
use chrono::Utc;
use oarchat_protocol::{
    CreateWorkspaceBotRequest, CreatedWorkspaceBotDto, UpdateWorkspaceBotRequest, WorkspaceBotDto,
};
use rand::Rng;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
pub const ALLOWED_BOT_SCOPES: &[&str] = &[
    "messages:write",
    "files:write",
    "ephemeral:write",
    "cards:action",
];
const MAX_BOTS_PER_WORKSPACE: i64 = 50;
const MAX_CHANNELS_PER_BOT: usize = 50;

#[derive(Debug, Clone)]
pub struct AuthenticatedBot {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub name: String,
    pub icon_emoji: Option<String>,
    pub avatar_file_id: Option<Uuid>,
    pub created_by: Uuid,
    pub scopes: Vec<String>,
    pub channel_ids: Vec<Uuid>,
}

impl AuthenticatedBot {
    pub fn has_scope(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }

    pub fn allows_channel(&self, channel_id: Uuid) -> bool {
        self.channel_ids.contains(&channel_id)
    }
}

pub fn bot_token_hash(token: &str) -> String {
    format!("{:x}", Sha256::digest(token.trim().as_bytes()))
}

fn generate_bot_signing_secret() -> String {
    let mut rng = rand::thread_rng();
    let sfx: String = (0..32)
        .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
        .collect();
    format!("oar_whsec_{sfx}")
}

fn encrypt_bot_signing_secret(crypto: &ConfigCrypto, secret: &str) -> ApiResult<Vec<u8>> {
    let mut m = Map::new();
    m.insert("secret".into(), Value::String(secret.to_string()));
    crypto
        .encrypt_json("bot_signing_secret", &m)
        .map_err(ApiError::Internal)
}

fn decrypt_bot_signing_secret(crypto: &ConfigCrypto, enc: &[u8]) -> ApiResult<String> {
    let map = crypto
        .decrypt_json("bot_signing_secret", enc)
        .map_err(ApiError::Internal)?;
    map.get("secret")
        .and_then(Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| ApiError::Internal(anyhow::anyhow!("missing bot signing secret field")))
}

pub async fn load_bot_signing_secret(
    pool: &PgPool,
    crypto: &ConfigCrypto,
    workspace_id: Uuid,
    bot_id: Uuid,
) -> ApiResult<Option<String>> {
    let enc_opt: Option<Option<Vec<u8>>> = sqlx::query_scalar(
        "SELECT signing_secret_enc
         FROM workspace_bots
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(bot_id)
    .bind(workspace_id)
    .fetch_optional(pool)
    .await?;
    let Some(Some(enc)) = enc_opt else {
        return Ok(None);
    };
    Ok(Some(decrypt_bot_signing_secret(crypto, &enc)?))
}

fn generate_bot_token() -> (String, String, String) {
    let sfx: String = {
        let mut rng = rand::thread_rng();
        (0..36)
            .map(|_| ALPHABET[rng.gen_range(0..ALPHABET.len())] as char)
            .collect()
    };
    let token = format!("oar_bot_live_{sfx}");
    let prefix: String = token.chars().take(19).collect();
    let hash = bot_token_hash(&token);
    (token, prefix, hash)
}

pub fn normalize_bot_name(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    let len = trimmed.chars().count();
    if len == 0 || len > 60 {
        return Err(ApiError::bad_request(
            "bot_name_length",
            "Bot 名称需在 1–60 个字符之间",
        ));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(ApiError::bad_request(
            "bot_name_invalid",
            "Bot 名称不能包含控制字符",
        ));
    }
    Ok(trimmed.to_string())
}

pub fn normalize_bot_emoji(raw: Option<&str>) -> Option<String> {
    let trimmed = raw?.trim();
    if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
        return None;
    }
    Some(trimmed.chars().take(8).collect())
}

pub fn normalize_bot_scopes(raw: &[String]) -> ApiResult<Vec<String>> {
    if raw.is_empty() {
        return Ok(vec!["messages:write".to_string()]);
    }
    let mut out = Vec::new();
    for s in raw {
        let trimmed = s.trim();
        if !ALLOWED_BOT_SCOPES.contains(&trimmed) {
            return Err(ApiError::bad_request(
                "invalid_bot_scope",
                format!("不支持的 Bot 权限：{trimmed}"),
            ));
        }
        if !out.iter().any(|x| x == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    Ok(out)
}

fn dedup_channel_ids(ids: &[Uuid]) -> ApiResult<Vec<Uuid>> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for &cid in ids {
        if seen.insert(cid) {
            out.push(cid);
        }
    }
    if out.len() > MAX_CHANNELS_PER_BOT {
        return Err(ApiError::bad_request(
            "bot_channel_limit",
            format!("单个 Bot 最多授权 {MAX_CHANNELS_PER_BOT} 个频道"),
        ));
    }
    Ok(out)
}

async fn validate_bot_avatar_file(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    actor_id: Uuid,
    avatar_file_id: Option<Uuid>,
    max_avatar_bytes: i64,
) -> ApiResult<Option<Uuid>> {
    let Some(fid) = avatar_file_id else {
        return Ok(None);
    };
    let stored = match crate::files::validate_avatar_file_with_max_in_tx(
        tx,
        fid,
        actor_id,
        max_avatar_bytes,
    )
    .await
    {
        Ok(f) => f,
        Err(ApiError::NotFound) => {
            return Err(ApiError::bad_request(
                "invalid_bot_avatar",
                "Bot 头像图片不存在或不属于当前工作区",
            ));
        }
        Err(err) => return Err(err),
    };
    if stored.workspace_id != workspace_id {
        return Err(ApiError::bad_request(
            "invalid_bot_avatar",
            "Bot 头像图片不存在或不属于当前工作区",
        ));
    }
    let purpose: String = sqlx::query_scalar("SELECT purpose FROM files WHERE id = $1")
        .bind(fid)
        .fetch_one(&mut **tx)
        .await?;
    if purpose != crate::files::FILE_PURPOSE_AVATAR {
        return Err(ApiError::bad_request(
            "invalid_bot_avatar",
            "Bot 头像必须为专门上传的头像图片",
        ));
    }
    Ok(Some(fid))
}

pub async fn list_workspace_bots(
    pool: &PgPool,
    workspace_id: Uuid,
) -> ApiResult<Vec<WorkspaceBotDto>> {
    let rows = sqlx::query(
        "SELECT id, workspace_id, name, icon_emoji, avatar_file_id, description, token_prefix, scopes, enabled,
                (signing_secret_enc IS NOT NULL) AS has_signing_secret, last_used_at, created_at
         FROM workspace_bots
         WHERE workspace_id = $1 AND revoked_at IS NULL
         ORDER BY created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;

    let bot_ids: Vec<Uuid> = rows.iter().map(|r| r.get("id")).collect();
    let mut channel_map: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    if !bot_ids.is_empty() {
        let scope_rows: Vec<(Uuid, Uuid)> = sqlx::query_as(
            "SELECT bot_id, channel_id FROM bot_channel_scopes WHERE bot_id = ANY($1::uuid[]) ORDER BY created_at ASC",
        )
        .bind(&bot_ids)
        .fetch_all(pool)
        .await?;
        for (bid, cid) in scope_rows {
            channel_map.entry(bid).or_default().push(cid);
        }
    }

    Ok(rows
        .into_iter()
        .map(|r| {
            let id: Uuid = r.get("id");
            WorkspaceBotDto {
                id,
                workspace_id: r.get("workspace_id"),
                name: r.get("name"),
                icon_emoji: r.get("icon_emoji"),
                avatar_file_id: r.get("avatar_file_id"),
                description: r.get("description"),
                token_prefix: r.get("token_prefix"),
                scopes: r.get("scopes"),
                channel_ids: channel_map.remove(&id).unwrap_or_default(),
                enabled: r.get("enabled"),
                has_signing_secret: r.get("has_signing_secret"),
                last_used_at: r.get("last_used_at"),
                created_at: r.get("created_at"),
            }
        })
        .collect())
}

pub async fn create_workspace_bot(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: &CreateWorkspaceBotRequest,
    crypto: &ConfigCrypto,
    max_avatar_bytes: i64,
) -> ApiResult<CreatedWorkspaceBotDto> {
    let name = normalize_bot_name(&req.name)?;
    let icon_emoji = normalize_bot_emoji(req.icon_emoji.as_deref());
    let description: String = req.description.trim().chars().take(240).collect();
    let scopes = normalize_bot_scopes(&req.scopes)?;
    let channel_ids = dedup_channel_ids(&req.channel_ids)?;

    let mut tx = pool.begin().await?;
    let avatar_file_id = validate_bot_avatar_file(
        &mut tx,
        workspace_id,
        actor_id,
        req.avatar_file_id,
        max_avatar_bytes,
    )
    .await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let active_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_bots WHERE workspace_id = $1 AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_count >= MAX_BOTS_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "bot_limit",
            format!("每个工作区最多创建 {MAX_BOTS_PER_WORKSPACE} 个 Bot"),
        ));
    }

    if !channel_ids.is_empty() {
        let actor_role: String = sqlx::query_scalar(
            "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .bind(actor_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::Forbidden)?;
        let rows = sqlx::query(
            "SELECT c.id, c.kind,
                    EXISTS (
                        SELECT 1 FROM channel_members cm
                        WHERE cm.channel_id = c.id AND cm.user_id = $3
                    ) AS actor_is_member
             FROM channels c
             WHERE c.workspace_id = $1 AND c.id = ANY($2::uuid[]) AND c.kind <> 'direct'",
        )
        .bind(workspace_id)
        .bind(&channel_ids)
        .bind(actor_id)
        .fetch_all(&mut *tx)
        .await?;
        if rows.len() != channel_ids.len() {
            return Err(ApiError::bad_request(
                "invalid_bot_channels",
                "授权频道列表中包含无效频道或私信频道",
            ));
        }
        if actor_role != "owner"
            && rows.iter().any(|r| {
                r.get::<String, _>("kind") == "private" && !r.get::<bool, _>("actor_is_member")
            })
        {
            return Err(ApiError::Forbidden);
        }
    }

    let id = Uuid::new_v4();
    let now = Utc::now();
    let (token, prefix, hash) = generate_bot_token();
    let signing_secret = generate_bot_signing_secret();
    let signing_secret_enc = encrypt_bot_signing_secret(crypto, &signing_secret)?;
    let signing_secret_hash = bot_token_hash(&signing_secret);
    sqlx::query(
        "INSERT INTO workspace_bots
         (id, workspace_id, name, icon_emoji, avatar_file_id, description, token_prefix, token_hash,
          signing_secret_enc, signing_secret_hash, scopes, enabled, created_by, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, true, $12, $13)",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&icon_emoji)
    .bind(avatar_file_id)
    .bind(&description)
    .bind(&prefix)
    .bind(&hash)
    .bind(&signing_secret_enc)
    .bind(&signing_secret_hash)
    .bind(&scopes)
    .bind(actor_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    for cid in &channel_ids {
        sqlx::query("INSERT INTO bot_channel_scopes (bot_id, channel_id) VALUES ($1, $2)")
            .bind(id)
            .bind(cid)
            .execute(&mut *tx)
            .await?;
    }

    tx.commit().await?;
    Ok(CreatedWorkspaceBotDto {
        bot: WorkspaceBotDto {
            id,
            workspace_id,
            name,
            icon_emoji,
            avatar_file_id,
            description,
            token_prefix: prefix,
            scopes,
            channel_ids,
            enabled: true,
            has_signing_secret: true,
            last_used_at: None,
            created_at: now,
        },
        token,
        signing_secret: Some(signing_secret),
    })
}

pub async fn update_workspace_bot(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    bot_id: Uuid,
    req: &UpdateWorkspaceBotRequest,
    max_avatar_bytes: i64,
) -> ApiResult<WorkspaceBotDto> {
    let mut tx = pool.begin().await?;
    let mut prevalidated_avatar: Option<Uuid> = None;
    if let Some(Some(fid)) = req.avatar_file_id {
        let cur_av: Option<Option<Uuid>> = sqlx::query_scalar(
            "SELECT avatar_file_id
             FROM workspace_bots
             WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
        )
        .bind(bot_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(cur_av) = cur_av else {
            return Err(ApiError::NotFound);
        };
        if cur_av != Some(fid) {
            validate_bot_avatar_file(&mut tx, workspace_id, actor_id, Some(fid), max_avatar_bytes)
                .await?;
            prevalidated_avatar = Some(fid);
        }
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let row = sqlx::query(
        "SELECT id, workspace_id, name, icon_emoji, avatar_file_id, description, token_prefix, scopes, enabled,
                (signing_secret_enc IS NOT NULL) AS has_signing_secret, last_used_at, created_at
         FROM workspace_bots
         WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL
         FOR UPDATE",
    )
    .bind(bot_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let name = match req.name.as_deref() {
        Some(n) => normalize_bot_name(n)?,
        None => row.get("name"),
    };
    let icon_emoji = match req.icon_emoji.as_deref() {
        Some(e) => normalize_bot_emoji(Some(e)),
        None => row.get("icon_emoji"),
    };
    let existing_avatar: Option<Uuid> = row.get("avatar_file_id");
    let avatar_file_id: Option<Uuid> = match req.avatar_file_id {
        Some(Some(fid)) if Some(fid) == existing_avatar || prevalidated_avatar == Some(fid) => {
            Some(fid)
        }
        Some(Some(fid)) => {
            validate_bot_avatar_file(&mut tx, workspace_id, actor_id, Some(fid), max_avatar_bytes)
                .await?
        }
        Some(None) => None,
        None => existing_avatar,
    };
    let description: String = match req.description.as_deref() {
        Some(d) => d.trim().chars().take(240).collect(),
        None => row.get("description"),
    };
    let scopes: Vec<String> = match req.scopes.as_deref() {
        Some(s) => normalize_bot_scopes(s)?,
        None => row.get("scopes"),
    };
    let enabled: bool = req.enabled.unwrap_or_else(|| row.get("enabled"));

    sqlx::query(
        "UPDATE workspace_bots
         SET name = $2, icon_emoji = $3, avatar_file_id = $4, description = $5, scopes = $6, enabled = $7
         WHERE id = $1",
    )
    .bind(bot_id)
    .bind(&name)
    .bind(&icon_emoji)
    .bind(avatar_file_id)
    .bind(&description)
    .bind(&scopes)
    .bind(enabled)
    .execute(&mut *tx)
    .await?;

    let channel_ids = if let Some(ref cids) = req.channel_ids {
        let deduped = dedup_channel_ids(cids)?;
        if !deduped.is_empty() {
            let actor_role: String = sqlx::query_scalar(
                "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
            )
            .bind(workspace_id)
            .bind(actor_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::Forbidden)?;
            let rows = sqlx::query(
                "SELECT c.id, c.kind,
                        EXISTS (
                            SELECT 1 FROM channel_members cm
                            WHERE cm.channel_id = c.id AND cm.user_id = $3
                        ) AS actor_is_member
                 FROM channels c
                 WHERE c.workspace_id = $1 AND c.id = ANY($2::uuid[]) AND c.kind <> 'direct'",
            )
            .bind(workspace_id)
            .bind(&deduped)
            .bind(actor_id)
            .fetch_all(&mut *tx)
            .await?;
            if rows.len() != deduped.len() {
                return Err(ApiError::bad_request(
                    "invalid_bot_channels",
                    "授权频道列表中包含无效频道或私信频道",
                ));
            }
            if actor_role != "owner"
                && rows.iter().any(|r| {
                    r.get::<String, _>("kind") == "private" && !r.get::<bool, _>("actor_is_member")
                })
            {
                return Err(ApiError::Forbidden);
            }
        }
        sqlx::query("DELETE FROM bot_channel_scopes WHERE bot_id = $1")
            .bind(bot_id)
            .execute(&mut *tx)
            .await?;
        for cid in &deduped {
            sqlx::query("INSERT INTO bot_channel_scopes (bot_id, channel_id) VALUES ($1, $2)")
                .bind(bot_id)
                .bind(cid)
                .execute(&mut *tx)
                .await?;
        }
        deduped
    } else {
        sqlx::query_scalar(
            "SELECT channel_id FROM bot_channel_scopes WHERE bot_id = $1 ORDER BY created_at ASC",
        )
        .bind(bot_id)
        .fetch_all(&mut *tx)
        .await?
    };

    tx.commit().await?;
    Ok(WorkspaceBotDto {
        id: bot_id,
        workspace_id,
        name,
        icon_emoji,
        avatar_file_id,
        description,
        token_prefix: row.get("token_prefix"),
        scopes,
        channel_ids,
        enabled,
        has_signing_secret: row.get("has_signing_secret"),
        last_used_at: row.get("last_used_at"),
        created_at: row.get("created_at"),
    })
}

pub async fn rotate_bot_token(
    pool: &PgPool,
    workspace_id: Uuid,
    bot_id: Uuid,
    crypto: &ConfigCrypto,
) -> ApiResult<CreatedWorkspaceBotDto> {
    let mut tx = pool.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let (token, prefix, hash) = generate_bot_token();
    let signing_secret = generate_bot_signing_secret();
    let signing_secret_enc = encrypt_bot_signing_secret(crypto, &signing_secret)?;
    let signing_secret_hash = bot_token_hash(&signing_secret);
    let row = sqlx::query(
        "UPDATE workspace_bots
         SET token_prefix = $3, token_hash = $4, signing_secret_enc = $5, signing_secret_hash = $6
         WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL
         RETURNING id, workspace_id, name, icon_emoji, avatar_file_id, description, token_prefix, scopes, enabled, last_used_at, created_at",
    )
    .bind(bot_id)
    .bind(workspace_id)
    .bind(&prefix)
    .bind(&hash)
    .bind(&signing_secret_enc)
    .bind(&signing_secret_hash)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let channel_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT channel_id FROM bot_channel_scopes WHERE bot_id = $1 ORDER BY created_at ASC",
    )
    .bind(bot_id)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(CreatedWorkspaceBotDto {
        bot: WorkspaceBotDto {
            id: row.get("id"),
            workspace_id: row.get("workspace_id"),
            name: row.get("name"),
            icon_emoji: row.get("icon_emoji"),
            avatar_file_id: row.get("avatar_file_id"),
            description: row.get("description"),
            token_prefix: row.get("token_prefix"),
            scopes: row.get("scopes"),
            channel_ids,
            enabled: row.get("enabled"),
            has_signing_secret: true,
            last_used_at: row.get("last_used_at"),
            created_at: row.get("created_at"),
        },
        token,
        signing_secret: Some(signing_secret),
    })
}

pub async fn revoke_workspace_bot(
    pool: &PgPool,
    workspace_id: Uuid,
    bot_id: Uuid,
) -> ApiResult<()> {
    let affected = sqlx::query(
        "UPDATE workspace_bots SET revoked_at = COALESCE(revoked_at, now()), enabled = false
         WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
    )
    .bind(bot_id)
    .bind(workspace_id)
    .execute(pool)
    .await?
    .rows_affected();
    if affected == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

pub async fn authenticate_bot_bearer(
    pool: &PgPool,
    raw_token: &str,
) -> ApiResult<AuthenticatedBot> {
    let trimmed = raw_token.trim();
    if !trimmed.starts_with("oar_bot_live_") || trimmed.len() > 128 {
        return Err(ApiError::unauthorized(
            "invalid_bot_token",
            "无效的 Bot Bearer Token",
        ));
    }
    let row = sqlx::query(
        "SELECT b.id, b.workspace_id, b.name, b.icon_emoji, b.avatar_file_id, b.created_by, b.scopes
         FROM workspace_bots b
         JOIN workspaces ws ON ws.id = b.workspace_id AND ws.suspended_at IS NULL
         WHERE b.token_hash = $1 AND b.revoked_at IS NULL AND b.enabled = true",
    )
    .bind(bot_token_hash(trimmed))
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ApiError::unauthorized("invalid_bot_token", "Bot Token 无效、已停用或已吊销"))?;

    let bot_id: Uuid = row.get("id");
    let channel_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT channel_id FROM bot_channel_scopes WHERE bot_id = $1")
            .bind(bot_id)
            .fetch_all(pool)
            .await?;

    Ok(AuthenticatedBot {
        id: bot_id,
        workspace_id: row.get("workspace_id"),
        name: row.get("name"),
        icon_emoji: row.get("icon_emoji"),
        avatar_file_id: row.get("avatar_file_id"),
        created_by: row.get("created_by"),
        scopes: row.get("scopes"),
        channel_ids,
    })
}

pub async fn touch_bot_last_used(pool: &PgPool, bot_id: Uuid) {
    let _ = sqlx::query("UPDATE workspace_bots SET last_used_at = now() WHERE id = $1")
        .bind(bot_id)
        .execute(pool)
        .await;
}

/// Parsed fields from a `multipart/form-data` upload on `POST /v1/bot/files`.
/// Stores `file_range` as a zero-copy byte range into the request buffer to avoid duplicating up to 32 MiB on the heap.
#[derive(Debug, Default)]
pub struct ParsedBotMultipart {
    pub channel_id: Option<Uuid>,
    pub parent_id: Option<Uuid>,
    pub text: String,
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub file_range: std::ops::Range<usize>,
}

/// Zero-dependency bounded RFC 2046 `multipart/form-data` parser for Bot file uploads.
pub fn parse_bot_multipart(
    content_type_header: &str,
    body: &[u8],
) -> ApiResult<ParsedBotMultipart> {
    let boundary = extract_multipart_boundary(content_type_header).ok_or_else(|| {
        ApiError::bad_request(
            "invalid_multipart",
            "缺少合法的 multipart/form-data boundary 参数",
        )
    })?;
    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();
    let mut out = ParsedBotMultipart::default();

    let mut pos = find_subslice(body, delim_bytes)
        .ok_or_else(|| ApiError::bad_request("invalid_multipart", "未找到 multipart 分界符"))?;
    let mut parts_seen = 0usize;

    loop {
        pos += delim_bytes.len();
        if body.get(pos..pos + 2) == Some(b"--") {
            break;
        }
        if body.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        } else if body.get(pos..pos + 1) == Some(b"\n") {
            pos += 1;
        } else {
            break;
        }
        parts_seen += 1;
        if parts_seen > 16 {
            return Err(ApiError::bad_request(
                "multipart_too_many_parts",
                "multipart 表单字段数量超出上限",
            ));
        }

        let Some(next_rel) = find_subslice(&body[pos..], delim_bytes) else {
            break;
        };
        let part_start = pos;
        let mut part_end = part_start + next_rel;
        if part_end >= part_start + 2 && &body[part_end - 2..part_end] == b"\r\n" {
            part_end -= 2;
        } else if part_end > part_start && body[part_end - 1] == b'\n' {
            part_end -= 1;
        }
        let part = &body[part_start..part_end];
        pos += next_rel;

        // Search a bounded header prefix (8 KiB) for both CRLF and LF header terminators,
        // picking whichever appears earliest so binary payloads containing `\r\n\r\n` cannot
        // shadow an earlier LF-only header separator.
        let hdr_search_cap = part.len().min(8 * 1024);
        let hdr_prefix = &part[..hdr_search_cap];
        let crlf_idx = find_subslice(hdr_prefix, b"\r\n\r\n").map(|i| (i, 4usize));
        let lf_idx = find_subslice(hdr_prefix, b"\n\n").map(|i| (i, 2usize));
        let Some((sep_idx, sep_len)) = (match (crlf_idx, lf_idx) {
            (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        }) else {
            continue;
        };
        let (hdr_bytes, val_start, val_end) =
            (&part[..sep_idx], part_start + sep_idx + sep_len, part_end);
        let val_bytes = &body[val_start..val_end];
        let hdr_str = std::str::from_utf8(hdr_bytes).unwrap_or("");
        let mut field_name = None::<String>;
        let mut file_name = None::<String>;
        let mut part_ct = None::<String>;
        for line in hdr_str.lines() {
            let lower = line.to_ascii_lowercase();
            if lower.starts_with("content-disposition:") {
                field_name = extract_header_param(line, "name");
                file_name = extract_header_param(line, "filename");
            } else if lower.starts_with("content-type:")
                && let Some((_, v)) = line.split_once(':')
            {
                part_ct = Some(v.trim().to_string());
            }
        }
        match field_name.as_deref() {
            Some("channel_id") => {
                let s = std::str::from_utf8(val_bytes).unwrap_or("").trim();
                out.channel_id = Some(Uuid::parse_str(s).map_err(|_| {
                    ApiError::bad_request("invalid_channel_id", "channel_id 不是合法的 UUID")
                })?);
            }
            Some("parent_id") => {
                let s = std::str::from_utf8(val_bytes).unwrap_or("").trim();
                if !s.is_empty() {
                    out.parent_id = Some(Uuid::parse_str(s).map_err(|_| {
                        ApiError::bad_request("invalid_parent_id", "parent_id 不是合法的 UUID")
                    })?);
                }
            }
            Some("text") | Some("caption") => {
                out.text = std::str::from_utf8(val_bytes)
                    .unwrap_or("")
                    .trim()
                    .to_string();
            }
            Some("filename") => {
                let s = std::str::from_utf8(val_bytes).unwrap_or("").trim();
                if !s.is_empty() {
                    out.filename = Some(s.to_string());
                }
            }
            Some("file") => {
                if out.filename.is_none() {
                    out.filename = file_name;
                }
                if out.content_type.is_none() {
                    out.content_type = part_ct;
                }
                out.file_range = val_start..val_end;
            }
            _ => {}
        }
    }
    Ok(out)
}

fn extract_multipart_boundary(ct: &str) -> Option<String> {
    for seg in ct.split(';').skip(1) {
        let seg = seg.trim();
        if let Some((k, v)) = seg.split_once('=')
            && k.trim().eq_ignore_ascii_case("boundary")
        {
            let b = v.trim().trim_matches('"');
            if !b.is_empty() && b.len() <= 128 {
                return Some(b.to_string());
            }
        }
    }
    None
}

fn extract_header_param(line: &str, key: &str) -> Option<String> {
    for seg in line.split(';').skip(1) {
        let seg = seg.trim();
        if let Some((k, v)) = seg.split_once('=')
            && k.trim().eq_ignore_ascii_case(key)
        {
            let val = v.trim().trim_matches('"');
            return Some(val.to_string());
        }
    }
    None
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bot_scopes_and_token_format_validate_strictly() {
        assert_eq!(
            normalize_bot_scopes(&[]).unwrap(),
            vec!["messages:write".to_string()]
        );
        assert_eq!(
            normalize_bot_scopes(&[
                "messages:write".into(),
                "files:write".into(),
                "messages:write".into(),
            ])
            .unwrap(),
            vec!["messages:write".to_string(), "files:write".to_string()]
        );
        assert!(normalize_bot_scopes(&["admin:all".into()]).is_err());

        let (tok, pfx, hash) = generate_bot_token();
        assert!(tok.starts_with("oar_bot_live_"));
        assert!(pfx.starts_with("oar_bot_live_"));
        assert_eq!(hash.len(), 64);
        assert_eq!(bot_token_hash(&tok), hash);
    }

    #[test]
    fn bot_multipart_parser_extracts_fields_and_binary_file() {
        let cid = Uuid::new_v4();
        let body = format!(
            "--b123\r\n\
             Content-Disposition: form-data; name=\"channel_id\"\r\n\r\n\
             {cid}\r\n\
             --b123\r\n\
             Content-Disposition: form-data; name=\"text\"\r\n\r\n\
             Weekly report attached\r\n\
             --b123\r\n\
             Content-Disposition: form-data; name=\"file\"; filename=\"report.csv\"\r\n\
             Content-Type: text/csv\r\n\r\n\
             a,b\n1,2\r\n\
             --b123--\r\n"
        );
        let parsed =
            parse_bot_multipart("multipart/form-data; boundary=b123", body.as_bytes()).unwrap();
        assert_eq!(parsed.channel_id, Some(cid));
        assert_eq!(parsed.text, "Weekly report attached");
        assert_eq!(parsed.filename.as_deref(), Some("report.csv"));
        assert_eq!(parsed.content_type.as_deref(), Some("text/csv"));
        assert_eq!(&body.as_bytes()[parsed.file_range], b"a,b\n1,2");
    }

    #[test]
    fn bot_multipart_empty_part_and_mixed_lf_crlf_headers_never_panic() {
        // Empty part `--b\r\n--b--` must not panic on slice bounds (#12)
        let empty = b"--b\r\n--b--\r\n";
        let res = parse_bot_multipart("multipart/form-data; boundary=b", empty).unwrap();
        assert!(res.channel_id.is_none());
        assert!(res.file_range.is_empty());

        // LF header terminator appearing BEFORE a CRLF pair inside binary body must win (#38)
        let mixed = b"--b\nContent-Disposition: form-data; name=\"file\"; filename=\"x.bin\"\n\nhello\r\n\r\nworld\n--b--\n";
        let parsed = parse_bot_multipart("multipart/form-data; boundary=b", mixed).unwrap();
        assert_eq!(parsed.filename.as_deref(), Some("x.bin"));
        assert_eq!(&mixed[parsed.file_range], b"hello\r\n\r\nworld");
    }
}
