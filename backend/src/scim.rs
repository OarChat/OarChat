//! Wave 4 (#18): RFC 7643 / 7644 SCIM 2.0 Provisioning & Instant Offboarding Kill-Switch.

use crate::db;
use crate::ee;
use crate::error::{ApiError, ApiResult};
use crate::models::{CreateScimTokenRequest, CreatedScimTokenResponse, ScimTokenDto};
use crate::state::AppState;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::RngCore;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const SCIM_CONTENT_TYPE: &str = "application/scim+json";
const SCIM_SCHEMA_USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
const SCIM_SCHEMA_GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
const SCIM_SCHEMA_LIST: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
const SCIM_SCHEMA_ERROR: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
const SCIM_SCHEMA_SP_CFG: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";

fn hash_scim_token(raw: &str) -> String {
    format!("{:x}", Sha256::digest(raw.trim().as_bytes()))
}

fn generate_scim_token() -> String {
    let mut buf = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut buf);
    format!("scim_{}", URL_SAFE_NO_PAD.encode(buf))
}

fn api_base_for_state(st: &AppState) -> String {
    let snap = st.runtime.load();
    let raw = if !snap.release.public_api_base_url.trim().is_empty() {
        snap.release.public_api_base_url.trim()
    } else {
        st.public_api_base_url.trim()
    };
    raw.trim_end_matches('/').to_string()
}

pub fn scim_json_response(status: StatusCode, body: Value) -> Response {
    let mut resp = (status, axum::Json(body)).into_response();
    resp.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(SCIM_CONTENT_TYPE),
    );
    resp
}

pub fn scim_error_response(status: StatusCode, detail: impl Into<String>) -> Response {
    scim_json_response(
        status,
        json!({
            "schemas": [SCIM_SCHEMA_ERROR],
            "status": status.as_u16().to_string(),
            "detail": detail.into(),
        }),
    )
}

pub struct ScimAuthContext {
    pub token_id: Uuid,
    pub workspace_id: Uuid,
    pub created_by: Option<Uuid>,
    pub creator_role: String,
}

fn parse_scim_bool(val: Option<&Value>) -> Option<bool> {
    let v = val?;
    if let Some(b) = v.as_bool() {
        return Some(b);
    }
    if let Some(s) = v.as_str() {
        let t = s.trim();
        if t.eq_ignore_ascii_case("true") {
            return Some(true);
        }
        if t.eq_ignore_ascii_case("false") {
            return Some(false);
        }
    }
    None
}

pub async fn authenticate_scim_bearer(
    st: &AppState,
    headers: &HeaderMap,
) -> Result<ScimAuthContext, Response> {
    let raw_token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            scim_error_response(StatusCode::UNAUTHORIZED, "Missing SCIM Bearer token")
        })?;

    let th = hash_scim_token(raw_token);
    let row = sqlx::query(
        "SELECT t.id, t.workspace_id, t.created_by, w.suspended_at
         FROM workspace_scim_tokens t
         JOIN workspaces w ON w.id = t.workspace_id
         WHERE t.token_hash = $1 AND t.revoked_at IS NULL",
    )
    .bind(&th)
    .fetch_optional(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
    .ok_or_else(|| scim_error_response(StatusCode::UNAUTHORIZED, "Invalid SCIM Bearer token"))?;

    if row
        .get::<Option<DateTime<Utc>>, _>("suspended_at")
        .is_some()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is suspended",
        ));
    }

    let token_id: Uuid = row.get("id");
    let workspace_id: Uuid = row.get("workspace_id");
    let created_by: Option<Uuid> = row.get("created_by");

    // Security (P1): Verify the token creator is STILL an active workspace owner/admin.
    // A demoted or removed admin's SCIM token must stop working immediately.
    let creator_role = if let Some(creator_id) = created_by {
        let role_row = sqlx::query(
            "SELECT m.role
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
               AND m.user_id = $2
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL
               AND u.platform_deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .bind(creator_id)
        .fetch_optional(&st.db)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?;
        let Some(r) = role_row else {
            return Err(scim_error_response(
                StatusCode::UNAUTHORIZED,
                "SCIM token creator is no longer an active workspace admin",
            ));
        };
        let role: String = r.get("role");
        if !matches!(role.as_str(), "owner" | "admin") {
            return Err(scim_error_response(
                StatusCode::UNAUTHORIZED,
                "SCIM token creator no longer has admin privileges",
            ));
        }
        role
    } else {
        return Err(scim_error_response(
            StatusCode::UNAUTHORIZED,
            "SCIM token creator is no longer an active workspace admin",
        ));
    };

    let snap = st.runtime.load();
    let caps = ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None)
        .await
        .map_err(|_| {
            scim_error_response(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Entitlement check failed",
            )
        })?;
    if !caps.sso_scim {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "SCIM 2.0 provisioning requires Cloud Business or Self-Hosted Business",
        ));
    }

    let _ = sqlx::query("UPDATE workspace_scim_tokens SET last_used_at = now() WHERE id = $1")
        .bind(token_id)
        .execute(&st.db)
        .await;

    Ok(ScimAuthContext {
        token_id,
        workspace_id,
        created_by,
        creator_role,
    })
}

// ============================================================================
// Admin Management APIs (/v1/workspaces/{ws_id}/scim/tokens)
// ============================================================================

async fn require_ws_admin_with_scim(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let snap = st.runtime.load();
    let caps =
        ee::effective_workspace_capabilities_for_snap(&st.db, workspace_id, &snap, None).await?;
    if !caps.sso_scim {
        return Err(ApiError::forbidden(
            "scim_plan_required",
            "SCIM 2.0 目录同步需要 Cloud Business 或 Self-Hosted Business 方案",
        ));
    }
    Ok(())
}

pub async fn list_scim_tokens(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<Vec<ScimTokenDto>> {
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let rows = sqlx::query(
        "SELECT id, workspace_id, name, token_prefix, created_at, last_used_at, revoked_at
         FROM workspace_scim_tokens
         WHERE workspace_id = $1 AND revoked_at IS NULL
         ORDER BY created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(&st.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| ScimTokenDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            name: r.get("name"),
            token_prefix: r.get("token_prefix"),
            created_at: r.get("created_at"),
            last_used_at: r.get("last_used_at"),
            revoked_at: r.get("revoked_at"),
        })
        .collect())
}

pub async fn create_scim_token(
    st: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    req: &CreateScimTokenRequest,
) -> ApiResult<CreatedScimTokenResponse> {
    require_ws_admin_with_scim(st, workspace_id, actor_id).await?;
    let name = req.name.trim();
    if name.is_empty() || name.chars().count() > 64 {
        return Err(ApiError::bad_request(
            "invalid_scim_token_name",
            "SCIM 令牌名称需在 1–64 个字符之间",
        ));
    }
    let mut tx = st.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let active_cnt: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_scim_tokens WHERE workspace_id = $1 AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_cnt >= 10 {
        return Err(ApiError::bad_request(
            "scim_token_limit",
            "每个工作区最多保留 10 个有效 SCIM 令牌",
        ));
    }
    let id = Uuid::new_v4();
    let raw = generate_scim_token();
    let prefix: String = raw.chars().take(12).collect();
    let hash = hash_scim_token(&raw);
    let now = Utc::now();
    sqlx::query(
        "INSERT INTO workspace_scim_tokens (id, workspace_id, name, token_prefix, token_hash, created_by, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(name)
    .bind(&prefix)
    .bind(&hash)
    .bind(actor_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let endpoint_url = format!("{}/scim/v2", api_base_for_state(st));
    Ok(CreatedScimTokenResponse {
        token: raw,
        endpoint_url,
        info: ScimTokenDto {
            id,
            workspace_id,
            name: name.to_string(),
            token_prefix: prefix,
            created_at: now,
            last_used_at: None,
            revoked_at: None,
        },
    })
}

pub async fn revoke_scim_token(
    st: &AppState,
    workspace_id: Uuid,
    token_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let role = db::workspace_role(&st.db, workspace_id, actor_id).await?;
    if !matches!(role.as_deref(), Some("owner" | "admin")) {
        return Err(ApiError::Forbidden);
    }
    let res = sqlx::query(
        "UPDATE workspace_scim_tokens SET revoked_at = COALESCE(revoked_at, now())
         WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
    )
    .bind(token_id)
    .bind(workspace_id)
    .execute(&st.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(())
}

// ============================================================================
// SCIM 2.0 Protocol Resources & Handlers (/scim/v2/*)
// ============================================================================

pub fn service_provider_config_json() -> Value {
    json!({
        "schemas": [SCIM_SCHEMA_SP_CFG],
        "documentationUri": "https://oarchat.com/docs/sso-scim",
        "patch": { "supported": true },
        "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
        "filter": { "supported": true, "maxResults": 200 },
        "changePassword": { "supported": false },
        "sort": { "supported": false },
        "etag": { "supported": false },
        "authenticationSchemes": [
            {
                "type": "oauthbearertoken",
                "name": "OAuth Bearer Token",
                "description": "SCIM 2.0 Bearer Token issued in OarChat Workspace Settings"
            }
        ]
    })
}

pub fn schemas_json() -> Value {
    json!({
        "schemas": [SCIM_SCHEMA_LIST],
        "totalResults": 2,
        "startIndex": 1,
        "itemsPerPage": 2,
        "Resources": [
            { "id": SCIM_SCHEMA_USER, "name": "User", "description": "OarChat Workspace Member" },
            { "id": SCIM_SCHEMA_GROUP, "name": "Group", "description": "OarChat SCIM Provisioned Group" }
        ]
    })
}

fn scim_user_json(
    base_url: &str,
    id: Uuid,
    email: &str,
    display_name: &str,
    title: Option<&str>,
    active: bool,
    created_at: DateTime<Utc>,
) -> Value {
    json!({
        "schemas": [SCIM_SCHEMA_USER],
        "id": id.to_string(),
        "userName": email,
        "displayName": display_name,
        "title": title.unwrap_or_default(),
        "active": active,
        "emails": [
            { "value": email, "type": "work", "primary": true }
        ],
        "meta": {
            "resourceType": "User",
            "created": created_at.to_rfc3339(),
            "location": format!("{base_url}/scim/v2/Users/{id}"),
        }
    })
}

fn scim_invalid_filter(detail: &str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(
            axum::http::header::CONTENT_TYPE,
            HeaderValue::from_static(SCIM_CONTENT_TYPE),
        )],
        axum::Json(json!({
            "schemas": [SCIM_SCHEMA_ERROR],
            "scimType": "invalidFilter",
            "status": "400",
            "detail": detail,
        })),
    )
        .into_response()
}

/// Locate the top-level `" eq "` operator in a lowercased SCIM filter expression,
/// ignoring `" eq "` inside bracketed value-path expressions (e.g.
/// `emails[type eq "work"].value eq "alice@acme.com"`) and quoted string literals.
fn find_top_level_scim_eq(lower: &str) -> Option<usize> {
    let bytes = lower.as_bytes();
    let mut bracket_depth: usize = 0;
    let mut in_quote: Option<u8> = None;
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' && i + 1 < bytes.len() {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
        } else {
            match b {
                b'"' | b'\'' => in_quote = Some(b),
                b'[' => bracket_depth += 1,
                b']' => bracket_depth = bracket_depth.saturating_sub(1),
                _ if bracket_depth == 0 && bytes[i..].starts_with(b" eq ") => {
                    return Some(i);
                }
                _ => {}
            }
        }
        i += 1;
    }
    None
}

/// Fail-closed RFC 7644 SCIM equality filter parser (`<attr> eq "<value>"`).
/// Rejects unsupported operators (`and`/`or`/`co`/`sw`) or unknown attributes with HTTP 400 `invalidFilter`
/// instead of silently falling back to an unfiltered full-table listing.
fn parse_scim_eq_filter(
    filter: Option<&str>,
    allowed_attrs: &[&str],
) -> Result<Option<(String, String)>, Response> {
    let Some(raw) = filter.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = raw.to_ascii_lowercase();
    let Some(eq_idx) = find_top_level_scim_eq(&lower) else {
        return Err(scim_invalid_filter(
            "Unsupported SCIM filter operator (only `attr eq \"value\"` is supported)",
        ));
    };
    let attr = lower[..eq_idx].trim().replace('\'', "\"");
    if !allowed_attrs.contains(&attr.as_str()) {
        return Err(scim_invalid_filter(&format!(
            "Unsupported SCIM filter attribute `{attr}`"
        )));
    }
    let rhs = raw[eq_idx + 4..].trim();
    let val = if let Some(rest) = rhs.strip_prefix('"') {
        let Some(end) = rest.find('"') else {
            return Err(scim_invalid_filter("Unterminated quoted SCIM filter value"));
        };
        if !rest[end + 1..].trim().is_empty() {
            return Err(scim_invalid_filter(
                "Compound SCIM filters are not supported",
            ));
        }
        rest[..end].trim()
    } else if let Some(rest) = rhs.strip_prefix('\'') {
        let Some(end) = rest.find('\'') else {
            return Err(scim_invalid_filter("Unterminated quoted SCIM filter value"));
        };
        if !rest[end + 1..].trim().is_empty() {
            return Err(scim_invalid_filter(
                "Compound SCIM filters are not supported",
            ));
        }
        rest[..end].trim()
    } else {
        return Err(scim_invalid_filter(
            "SCIM filter string values must be quoted (e.g. `userName eq \"alice@acme.com\"`)",
        ));
    };
    if val.is_empty() {
        return Err(scim_invalid_filter("SCIM filter value must not be empty"));
    }
    Ok(Some((attr, val.to_ascii_lowercase())))
}

fn parse_member_remove_path_uid(path: &str) -> Option<Uuid> {
    let inner = path.strip_prefix("members[")?.strip_suffix(']')?.trim();
    let (_, val) = parse_scim_eq_filter(Some(inner), &["value"]).ok()??;
    Uuid::parse_str(&val).ok()
}

#[derive(Debug, Default, Deserialize)]
pub struct ScimListQuery {
    #[serde(default)]
    pub filter: Option<String>,
    #[serde(default, rename = "startIndex")]
    pub start_index: Option<i64>,
    #[serde(default)]
    pub count: Option<i64>,
}

pub async fn list_scim_users(
    st: &AppState,
    ctx: &ScimAuthContext,
    q: &ScimListQuery,
) -> Result<Value, Response> {
    let base = api_base_for_state(st);
    let filter_email = parse_scim_eq_filter(
        q.filter.as_deref(),
        &["username", "emails.value", "emails[type eq \"work\"].value"],
    )?
    .map(|(_, v)| v);
    let start_idx = q.start_index.unwrap_or(1).max(1);
    let count = q.count.unwrap_or(100).clamp(1, 200);
    let offset = start_idx - 1;

    let rows = sqlx::query(
        "SELECT u.id, u.email, u.display_name, u.title,
                (m.deactivated_at IS NULL AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS active,
                m.joined_at
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND m.role <> 'guest'
           AND ($2::text IS NULL OR lower(u.email) = $2)
         ORDER BY m.joined_at ASC
         LIMIT $3 OFFSET $4",
    )
    .bind(ctx.workspace_id)
    .bind(filter_email.as_deref())
    .bind(count)
    .bind(offset)
    .fetch_all(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Failed to query users"))?;

    let total: i64 = sqlx::query_scalar(
        "SELECT count(*)
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND m.role <> 'guest'
           AND ($2::text IS NULL OR lower(u.email) = $2)",
    )
    .bind(ctx.workspace_id)
    .bind(filter_email.as_deref())
    .fetch_one(&st.db)
    .await
    .unwrap_or(rows.len() as i64);

    let resources: Vec<Value> = rows
        .into_iter()
        .map(|r| {
            scim_user_json(
                &base,
                r.get("id"),
                &r.get::<String, _>("email"),
                &r.get::<String, _>("display_name"),
                r.get::<Option<String>, _>("title").as_deref(),
                r.get("active"),
                r.get("joined_at"),
            )
        })
        .collect();

    Ok(json!({
        "schemas": [SCIM_SCHEMA_LIST],
        "totalResults": total,
        "startIndex": start_idx,
        "itemsPerPage": resources.len(),
        "Resources": resources,
    }))
}

pub async fn get_scim_user(
    st: &AppState,
    ctx: &ScimAuthContext,
    user_id: Uuid,
) -> Result<Value, Response> {
    let base = api_base_for_state(st);
    let r = sqlx::query(
        "SELECT u.id, u.email, u.display_name, u.title,
                (m.deactivated_at IS NULL AND u.deactivated_at IS NULL AND u.platform_deactivated_at IS NULL) AS active,
                m.joined_at
         FROM memberships m
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1 AND m.user_id = $2 AND m.role <> 'guest'",
    )
    .bind(ctx.workspace_id)
    .bind(user_id)
    .fetch_optional(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Database error"))?
    .ok_or_else(|| scim_error_response(StatusCode::NOT_FOUND, "User not found"))?;

    Ok(scim_user_json(
        &base,
        r.get("id"),
        &r.get::<String, _>("email"),
        &r.get::<String, _>("display_name"),
        r.get::<Option<String>, _>("title").as_deref(),
        r.get("active"),
        r.get("joined_at"),
    ))
}

fn extract_scim_email(body: &Value) -> Option<String> {
    let from_un = body
        .get("userName")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.contains('@'));
    if from_un.is_some() {
        return from_un;
    }
    body.get("emails")
        .and_then(Value::as_array)
        .and_then(|arr| {
            arr.iter()
                .find(|e| e.get("primary").and_then(Value::as_bool) == Some(true))
                .or_else(|| arr.first())
        })
        .and_then(|e| e.get("value").and_then(Value::as_str))
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| s.contains('@'))
}

fn extract_scim_display_name(body: &Value, email: &str) -> String {
    body.get("displayName")
        .and_then(Value::as_str)
        .or_else(|| {
            body.get("name")
                .and_then(|n| n.get("formatted"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(48).collect())
        .unwrap_or_else(|| email.split('@').next().unwrap_or("Member").to_string())
}

/// Result of an offboarding kill-switch operation so `api.rs` can broadcast immediate WS revocations.
pub struct ScimOffboardOutcome {
    pub target_user_id: Uuid,
    /// Present only when the user has NO remaining active memberships in other workspaces
    /// (so global session termination & `token_version` bump were performed).
    pub bumped_token_version: Option<i32>,
    pub channel_ids: Vec<Uuid>,
}

/// Security (X-f05c34deef): Inside every SCIM mutation transaction, lock the SCIM bearer token
/// row and its creator's workspace membership `FOR SHARE`, re-verifying that the token has not
/// been revoked and that its creator is still an active owner/admin. Returns the live creator role.
async fn verify_scim_token_active_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    token_id: Option<Uuid>,
    expected_role: &str,
) -> Result<String, Response> {
    let live_role: Option<String> = if let Some(tid) = token_id {
        sqlx::query_scalar(
            "SELECT m.role
             FROM workspace_scim_tokens t
             JOIN memberships m
               ON m.workspace_id = t.workspace_id
              AND m.user_id = t.created_by
             JOIN users u
               ON u.id = m.user_id
             WHERE t.id = $1
               AND t.workspace_id = $2
               AND t.revoked_at IS NULL
               AND m.deactivated_at IS NULL
               AND m.role IN ('owner', 'admin')
               AND u.deactivated_at IS NULL
               AND u.platform_deactivated_at IS NULL
             FOR SHARE OF t, m",
        )
        .bind(tid)
        .bind(workspace_id)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    } else {
        sqlx::query_scalar(
            "SELECT m.role
             FROM workspace_scim_tokens t
             JOIN memberships m
               ON m.workspace_id = t.workspace_id
              AND m.user_id = t.created_by
             JOIN users u
               ON u.id = m.user_id
             WHERE t.workspace_id = $1
               AND t.revoked_at IS NULL
               AND m.deactivated_at IS NULL
               AND m.role IN ('owner', 'admin')
               AND ($2 <> 'owner' OR m.role = 'owner')
               AND u.deactivated_at IS NULL
               AND u.platform_deactivated_at IS NULL
             ORDER BY CASE WHEN m.role = 'owner' THEN 0 ELSE 1 END, t.id ASC
             LIMIT 1
             FOR SHARE OF t, m",
        )
        .bind(workspace_id)
        .bind(expected_role)
        .fetch_optional(&mut **tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    };

    live_role.ok_or_else(|| {
        scim_error_response(
            StatusCode::UNAUTHORIZED,
            "SCIM token has been revoked or creator is no longer an active workspace admin",
        )
    })
}

/// Immediately deactivates a workspace member. When the user belongs solely to this workspace,
/// performs instant offboarding kill-switch (`token_version += 1`, revokes all sessions and push
/// devices); when the user also belongs to another active workspace, revokes only this workspace's
/// membership without disrupting other workspaces' sessions.
pub async fn offboard_scim_user(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_role: &str,
) -> Result<ScimOffboardOutcome, Response> {
    offboard_scim_user_with_token(pool, workspace_id, target_user_id, actor_role, None).await
}

pub async fn offboard_scim_user_for_token(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_role: &str,
    token_id: Uuid,
) -> Result<ScimOffboardOutcome, Response> {
    offboard_scim_user_with_token(
        pool,
        workspace_id,
        target_user_id,
        actor_role,
        Some(token_id),
    )
    .await
}

async fn offboard_scim_user_with_token(
    pool: &PgPool,
    workspace_id: Uuid,
    target_user_id: Uuid,
    actor_role: &str,
    token_id: Option<Uuid>,
) -> Result<ScimOffboardOutcome, Response> {
    let mut tx = pool
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    // Strict global lock order (P1-1): `workspaces -> memberships -> users`.
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }

    let live_actor_role =
        verify_scim_token_active_in_tx(&mut tx, workspace_id, token_id, actor_role).await?;

    // Security (F-75e0b11fce): Exclude external `role = 'guest'` memberships so SCIM DELETE
    // cannot globally offboard workspace guests.
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM memberships
         WHERE workspace_id = $1 AND user_id = $2 AND role <> 'guest'
         FOR UPDATE",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    let Some(role) = role else {
        return Err(scim_error_response(StatusCode::NOT_FOUND, "User not found"));
    };
    if role == "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Cannot deactivate workspace owner via SCIM",
        ));
    }
    if role == "admin" && live_actor_role != "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Admin-created SCIM token cannot deactivate another admin; use an owner-created SCIM token",
        ));
    }

    let channel_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT cm.channel_id FROM channel_members cm JOIN channels c ON c.id = cm.channel_id
         WHERE c.workspace_id = $1 AND cm.user_id = $2",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE memberships SET deactivated_at = COALESCE(deactivated_at, now())
         WHERE workspace_id = $1 AND user_id = $2",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    let target_email: Option<String> =
        sqlx::query_scalar("SELECT lower(email) FROM users WHERE id = $1")
            .bind(target_user_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    // Security (X-7e2a1ad002, X-2af15c5865, X-52b6d6204c, X-67fb52a4c1, X-28c82daa66):
    // Durably revoke workspace invites, SIEM tokens, unconsumed guest magic links,
    // personal exports sourcing this workspace, and in-flight imports requested by the offboarded
    // user in canonical lock order (`workspace_invites -> siem_audit_tokens -> guest_magic_links ->
    // data_export_jobs -> data_import_jobs -> users`, matching `db.rs` and `ops_web.rs`).
    sqlx::query(
        "UPDATE workspace_invites
         SET revoked_at = COALESCE(revoked_at, now())
         WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE siem_audit_tokens
         SET revoked_at = COALESCE(revoked_at, now())
         WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE analytics_api_tokens
         SET revoked_at = COALESCE(revoked_at, now())
         WHERE workspace_id = $1 AND created_by = $2 AND revoked_at IS NULL",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE guest_magic_links
         SET revoked_at = COALESCE(revoked_at, now())
         WHERE workspace_id = $1
           AND revoked_at IS NULL
           AND consumed_at IS NULL
           AND (created_by = $2 OR user_id = $2 OR ($3::text IS NOT NULL AND lower(email) = $3))",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .bind(target_email.as_deref())
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE data_export_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE scope = 'personal'
           AND requested_by = $1
           AND status IN ('queued', 'running', 'ready')
           AND $2 = ANY(source_workspace_ids)",
    )
    .bind(target_user_id)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    sqlx::query(
        "UPDATE data_import_jobs
         SET status = 'canceled',
             error_message = COALESCE(error_message, 'membership_revoked'),
             completed_at = COALESCE(completed_at, now())
         WHERE workspace_id = $1
           AND requested_by = $2
           AND status IN ('queued', 'running')",
    )
    .bind(workspace_id)
    .bind(target_user_id)
    .execute(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    crate::schedules::cancel_user_scheduled_messages_in_workspace_in_tx(
        &mut tx,
        workspace_id,
        target_user_id,
        "scim_offboarded",
    )
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    let target_domain = target_email
        .as_deref()
        .and_then(|e| e.split_once('@').map(|(_, d)| d))
        .unwrap_or("");
    let verified_domains: Vec<String> = sqlx::query_scalar(
        "SELECT verified_email_domains FROM workspace_sso_configs WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    .unwrap_or_default();
    let domain_is_dns_verified =
        !target_domain.is_empty() && verified_domains.iter().any(|d| d == target_domain);

    // When the email domain is NOT DNS-verified, treat active external `guest` memberships in
    // other workspaces as cross-workspace too so an unverified workspace cannot bump global
    // `users.token_version` and revoke sessions held in unrelated workspaces.
    let has_other_active_ws: bool = if domain_is_dns_verified {
        sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM memberships
                 WHERE user_id = $1 AND workspace_id <> $2
                   AND deactivated_at IS NULL AND role <> 'guest'
             )",
        )
        .bind(target_user_id)
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM memberships
                 WHERE user_id = $1 AND workspace_id <> $2
                   AND deactivated_at IS NULL
             )",
        )
        .bind(target_user_id)
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    };

    if let Some(ref email_lower) = target_email {
        sqlx::query(
            "DELETE FROM sso_auth_attempts
             WHERE workspace_id = $1 AND lower(verified_email) = $2",
        )
        .bind(workspace_id)
        .bind(email_lower)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    }

    let bumped_tv = if has_other_active_ws {
        None
    } else {
        // Sole non-guest workspace: increment token_version and revoke all sessions & push devices immediately.
        let (tv, locked_email): (i32, String) = sqlx::query_as(
            "UPDATE users u
             SET token_version = u.token_version + 1,
                 deactivated_at = COALESCE(u.deactivated_at, now()),
                 auth_revoked_at = clock_timestamp()
             WHERE u.id = $1
             RETURNING u.token_version, lower(u.email)",
        )
        .bind(target_user_id)
        .fetch_one(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

        sqlx::query(
            "DELETE FROM oauth_login_attempts WHERE lower(identity->'email'->>'address') = $1",
        )
        .bind(&locked_email)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

        sqlx::query("DELETE FROM sso_auth_attempts WHERE lower(verified_email) = $1")
            .bind(&locked_email)
            .execute(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

        crate::auth::revoke_all_user_sessions_in_tx(&mut tx, target_user_id)
            .await
            .map_err(|_| {
                scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Session revoke failed")
            })?;

        sqlx::query("DELETE FROM push_devices WHERE user_id = $1")
            .bind(target_user_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

        // Security (X-03740e0111): Invalidate unused email OTP/reset/recovery tokens on global deactivation.
        sqlx::query(
            "UPDATE email_tokens SET used_at = COALESCE(used_at, now())
             WHERE user_id = $1 AND used_at IS NULL",
        )
        .bind(target_user_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

        Some(tv)
    };

    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Commit failed"))?;

    Ok(ScimOffboardOutcome {
        target_user_id,
        bumped_token_version: bumped_tv,
        channel_ids,
    })
}

pub async fn create_scim_user(
    st: &AppState,
    ctx: &ScimAuthContext,
    body: &Value,
) -> Result<(Value, Option<ScimOffboardOutcome>), Response> {
    let email = extract_scim_email(body).ok_or_else(|| {
        scim_error_response(
            StatusCode::BAD_REQUEST,
            "Missing valid userName or emails[0].value",
        )
    })?;
    let email_domain = email.split_once('@').map(|(_, d)| d).unwrap_or("");
    if crate::sso::is_public_consumer_email_domain(email_domain) {
        return Err(scim_error_response(
            StatusCode::BAD_REQUEST,
            "Public consumer email domains cannot be provisioned via enterprise SCIM",
        ));
    }
    let domain_row: Option<(Vec<String>, Vec<String>)> = sqlx::query_as(
        "SELECT email_domains, verified_email_domains FROM workspace_sso_configs WHERE workspace_id = $1",
    )
    .bind(ctx.workspace_id)
    .fetch_optional(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let (configured_domains, verified_domains) = domain_row.unwrap_or_default();
    let require_dns =
        crate::sso::requires_dns_domain_verification_for_workspace(st, ctx.workspace_id).await;
    let domain_is_dns_verified = verified_domains.iter().any(|d| d == email_domain);

    if require_dns {
        if !domain_is_dns_verified || !configured_domains.iter().any(|d| d == email_domain) {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Email domain must be DNS-verified in workspace SSO settings before SCIM provisioning",
            ));
        }
    } else if !configured_domains.is_empty()
        && !configured_domains.iter().any(|d| d == email_domain)
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Email domain is not in this workspace's authorized enterprise email_domains",
        ));
    }
    let display_name = extract_scim_display_name(body, &email);
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(32).collect::<String>());
    let active = parse_scim_bool(body.get("active")).unwrap_or(true);
    let snap = st.runtime.load();

    let mut tx = st
        .db
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(ctx.workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, ctx.workspace_id)
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is read-only frozen",
        ));
    }
    let live_creator_role = verify_scim_token_active_in_tx(
        &mut tx,
        ctx.workspace_id,
        Some(ctx.token_id),
        &ctx.creator_role,
    )
    .await?;
    let mut effective_plans = snap.plans.clone();
    effective_plans.self_hosted_unrestricted =
        snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
    if active
        && crate::db::enforce_workspace_seat_quota_in_tx(
            &mut tx,
            ctx.workspace_id,
            &effective_plans,
        )
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace active member seat quota exceeded",
        ));
    }

    // Strict global lock order (P1-1): `workspaces -> memberships -> users`.
    // Lookup existing user ID without locking `users`, lock/insert `memberships` first,
    // then lock/verify/update `users` last so concurrent transactions never invert lock order.
    let existing_uid: Option<Uuid> =
        sqlx::query_scalar("SELECT id FROM users WHERE lower(email) = $1")
            .bind(&email)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    let uid = match existing_uid {
        Some(uid) => {
            let existing_mem: Option<Uuid> = sqlx::query_scalar(
                "SELECT user_id FROM memberships WHERE workspace_id = $1 AND user_id = $2 FOR UPDATE",
            )
            .bind(ctx.workspace_id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            if existing_mem.is_some() {
                return Err(scim_error_response(
                    StatusCode::CONFLICT,
                    "User already exists in workspace",
                ));
            }
            // Security (X-ef71e5af10): Reject SCIM auto-reprovisioning when a workspace member
            // removal tombstone exists; explicit re-adds must go through add_workspace_member.
            let removed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
                "SELECT removed_at FROM workspace_member_removals
                 WHERE workspace_id = $1 AND user_id = $2
                 FOR UPDATE",
            )
            .bind(ctx.workspace_id)
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            if removed_at.is_some() {
                return Err(scim_error_response(
                    StatusCode::FORBIDDEN,
                    "Previously removed workspace member cannot be re-provisioned via SCIM without explicit re-add",
                ));
            }
            if let Err(err) = crate::sso::ensure_user_not_sso_enforced_outside_workspace_in_tx(
                &mut tx,
                uid,
                &email,
                ctx.workspace_id,
            )
            .await
            {
                return match err {
                    ApiError::Forbidden | ApiError::ForbiddenWithCode { .. } => {
                        Err(scim_error_response(
                            StatusCode::FORBIDDEN,
                            "User is bound by another workspace's enforced SSO policy",
                        ))
                    }
                    _ => Err(scim_error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "DB error",
                    )),
                };
            }
            // Security (P0-4 & P0-5): Exclude external `role = 'guest'` memberships so a partner
            // guest invite never blocks enterprise SCIM onboarding. When this domain is DNS-verified,
            // allow onboarding users who also belong to another workspace, skipping global profile overwrite.
            let has_other_active_non_guest_ws: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1 FROM memberships
                     WHERE user_id = $1 AND workspace_id <> $2
                       AND deactivated_at IS NULL AND role <> 'guest'
                 )",
            )
            .bind(uid)
            .bind(ctx.workspace_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            if has_other_active_non_guest_ws && !domain_is_dns_verified {
                return Err(scim_error_response(
                    StatusCode::CONFLICT,
                    "Email already belongs to another workspace",
                ));
            }
            let has_other_active_guest_ws: bool = if !domain_is_dns_verified {
                sqlx::query_scalar(
                    "SELECT EXISTS (
                         SELECT 1 FROM memberships
                         WHERE user_id = $1 AND workspace_id <> $2
                           AND deactivated_at IS NULL AND role = 'guest'
                     )",
                )
                .bind(uid)
                .bind(ctx.workspace_id)
                .fetch_one(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
            } else {
                false
            };
            let has_other_pending_invite: bool = sqlx::query_scalar(
                "SELECT EXISTS (
                     SELECT 1
                     FROM pending_invite_acceptances pia
                     JOIN workspace_invites wi ON wi.id = pia.invite_id
                     WHERE pia.user_id = $1
                       AND wi.workspace_id <> $2
                       AND wi.revoked_at IS NULL
                       AND (wi.expires_at IS NULL OR wi.expires_at > now())
                 )",
            )
            .bind(uid)
            .bind(ctx.workspace_id)
            .fetch_one(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

            let ins_mem = sqlx::query(
                "INSERT INTO memberships (workspace_id, user_id, role, deactivated_at)
                 VALUES ($1, $2, 'member', CASE WHEN $3 THEN NULL ELSE now() END)",
            )
            .bind(ctx.workspace_id)
            .bind(uid)
            .bind(active)
            .execute(&mut *tx)
            .await;
            if let Err(err) = ins_mem {
                if let sqlx::Error::Database(db) = &err
                    && db.code().as_deref() == Some("23505")
                {
                    return Err(scim_error_response(
                        StatusCode::CONFLICT,
                        "User already exists in workspace",
                    ));
                }
                return Err(scim_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB error",
                ));
            }

            if active {
                sqlx::query(
                    "INSERT INTO channel_members (channel_id, user_id)
                     SELECT id, $2 FROM channels WHERE workspace_id = $1 AND kind = 'public'
                     ORDER BY created_at ASC LIMIT 1
                     ON CONFLICT DO NOTHING",
                )
                .bind(ctx.workspace_id)
                .bind(uid)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }

            // Lock `users` LAST and re-verify email & platform deactivation status (any Err rolls back tx).
            let locked_user: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
                "SELECT lower(email), platform_deactivated_at FROM users WHERE id = $1 FOR UPDATE",
            )
            .bind(uid)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            let Some((locked_email, pdeact)) = locked_user else {
                return Err(scim_error_response(
                    StatusCode::CONFLICT,
                    "User account state changed, please retry",
                ));
            };
            if locked_email != email {
                return Err(scim_error_response(
                    StatusCode::CONFLICT,
                    "User email changed concurrently, please retry",
                ));
            }
            if pdeact.is_some() {
                return Err(scim_error_response(
                    StatusCode::FORBIDDEN,
                    "User account is platform deactivated",
                ));
            }

            // Never tamper with global profile or force email_verified if user belongs to another
            // workspace (including active external guest in another workspace when domain is not
            // DNS-verified) or holds a pending invite to another workspace!
            if !has_other_active_non_guest_ws
                && !has_other_active_guest_ws
                && !has_other_pending_invite
            {
                sqlx::query(
                    "UPDATE users SET display_name = $2, title = COALESCE($3, title), email_verified = TRUE, deactivated_at = NULL
                     WHERE id = $1 AND platform_deactivated_at IS NULL",
                )
                .bind(uid)
                .bind(&display_name)
                .bind(title.as_deref())
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
            uid
        }
        None => {
            let uid = Uuid::new_v4();
            let ins_user = sqlx::query(
                "INSERT INTO users (id, email, password_hash, display_name, title, email_verified)
                 VALUES ($1, $2, '!oauth', $3, $4, TRUE)",
            )
            .bind(uid)
            .bind(&email)
            .bind(&display_name)
            .bind(title.as_deref())
            .execute(&mut *tx)
            .await;
            if let Err(err) = ins_user {
                if let sqlx::Error::Database(db) = &err
                    && db.code().as_deref() == Some("23505")
                {
                    return Err(scim_error_response(
                        StatusCode::CONFLICT,
                        "Email already exists",
                    ));
                }
                return Err(scim_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB error",
                ));
            }
            let ins_mem = sqlx::query(
                "INSERT INTO memberships (workspace_id, user_id, role, deactivated_at)
                 VALUES ($1, $2, 'member', CASE WHEN $3 THEN NULL ELSE now() END)",
            )
            .bind(ctx.workspace_id)
            .bind(uid)
            .bind(active)
            .execute(&mut *tx)
            .await;
            if let Err(err) = ins_mem {
                if let sqlx::Error::Database(db) = &err
                    && db.code().as_deref() == Some("23505")
                {
                    return Err(scim_error_response(
                        StatusCode::CONFLICT,
                        "User already exists in workspace",
                    ));
                }
                return Err(scim_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB error",
                ));
            }
            if active {
                sqlx::query(
                    "INSERT INTO channel_members (channel_id, user_id)
                     SELECT id, $2 FROM channels WHERE workspace_id = $1 AND kind = 'public'
                     ORDER BY created_at ASC LIMIT 1
                     ON CONFLICT DO NOTHING",
                )
                .bind(ctx.workspace_id)
                .bind(uid)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
            uid
        }
    };
    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB commit error"))?;

    let offboard = if !active {
        Some(
            offboard_scim_user_with_token(
                &st.db,
                ctx.workspace_id,
                uid,
                &live_creator_role,
                Some(ctx.token_id),
            )
            .await?,
        )
    } else {
        None
    };
    let dto = get_scim_user(st, ctx, uid).await?;
    Ok((dto, offboard))
}

pub async fn replace_scim_user(
    st: &AppState,
    ctx: &ScimAuthContext,
    user_id: Uuid,
    body: &Value,
) -> Result<(Value, Option<ScimOffboardOutcome>), Response> {
    let cur = get_scim_user(st, ctx, user_id).await?;
    let email = cur["userName"].as_str().unwrap_or_default();
    let display_name = extract_scim_display_name(body, email);
    let title = body
        .get("title")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(32).collect::<String>());
    let next_active = parse_scim_bool(body.get("active")).unwrap_or(true);

    apply_scim_user_mutations(
        st,
        ctx,
        user_id,
        Some(display_name),
        Some(title),
        Some(next_active),
    )
    .await
}

pub async fn patch_scim_user(
    st: &AppState,
    ctx: &ScimAuthContext,
    user_id: Uuid,
    body: &Value,
) -> Result<(Value, Option<ScimOffboardOutcome>), Response> {
    let _ = get_scim_user(st, ctx, user_id).await?;
    let ops = body
        .get("Operations")
        .or_else(|| body.get("operations"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            scim_error_response(StatusCode::BAD_REQUEST, "Missing SCIM Patch Operations")
        })?;

    let mut next_display_name: Option<String> = None;
    let mut next_title: Option<Option<String>> = None;
    let mut next_active: Option<bool> = None;

    for op in ops {
        let path = op
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let val = op.get("value");
        match path.as_str() {
            "active" => {
                if let Some(b) = parse_scim_bool(val) {
                    next_active = Some(b);
                }
            }
            "displayname" | "name.formatted" => {
                if let Some(s) = val
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                {
                    next_display_name = Some(s.chars().take(48).collect());
                }
            }
            "title" => {
                next_title = Some(
                    val.and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(|s| s.chars().take(32).collect()),
                );
            }
            "" => {
                if let Some(obj) = val.and_then(Value::as_object) {
                    // Microsoft Entra ID sends string booleans like `{"active": "False"}`
                    if let Some(b) = parse_scim_bool(obj.get("active")) {
                        next_active = Some(b);
                    }
                    if let Some(s) = obj
                        .get("displayName")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                    {
                        next_display_name = Some(s.chars().take(48).collect());
                    }
                    if let Some(t) = obj.get("title").and_then(Value::as_str) {
                        let trimmed = t.trim();
                        next_title =
                            Some((!trimmed.is_empty()).then(|| trimmed.chars().take(32).collect()));
                    }
                }
            }
            _ => {}
        }
    }

    apply_scim_user_mutations(st, ctx, user_id, next_display_name, next_title, next_active).await
}

async fn apply_scim_user_mutations(
    st: &AppState,
    ctx: &ScimAuthContext,
    user_id: Uuid,
    display_name: Option<String>,
    title: Option<Option<String>>,
    active: Option<bool>,
) -> Result<(Value, Option<ScimOffboardOutcome>), Response> {
    // Role hierarchy guard: admin-created SCIM tokens cannot modify/deactivate/reactivate owner or admin
    let target_role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM memberships
         WHERE workspace_id = $1 AND user_id = $2 AND role <> 'guest'",
    )
    .bind(ctx.workspace_id)
    .bind(user_id)
    .fetch_optional(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let Some(target_role) = target_role else {
        return Err(scim_error_response(StatusCode::NOT_FOUND, "User not found"));
    };
    if target_role == "owner" && ctx.creator_role != "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Admin-created SCIM token cannot modify workspace owner",
        ));
    }
    if target_role == "admin" && ctx.creator_role != "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Admin-created SCIM token cannot modify or deactivate another admin; use an owner-created SCIM token",
        ));
    }

    // CRITICAL (P0-5): Execute offboarding (`active: false`) unconditionally BEFORE or regardless
    // of global profile skip so Okta PUT/PATCH payloads carrying both `active: false` and profile
    // attributes NEVER abort offboarding!
    if active == Some(false) {
        let outcome = offboard_scim_user_with_token(
            &st.db,
            ctx.workspace_id,
            user_id,
            &ctx.creator_role,
            Some(ctx.token_id),
        )
        .await?;
        let dto = get_scim_user(st, ctx, user_id).await?;
        return Ok((dto, Some(outcome)));
    }

    let target_email: Option<String> =
        sqlx::query_scalar("SELECT lower(email) FROM users WHERE id = $1")
            .bind(user_id)
            .fetch_optional(&st.db)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let target_domain = target_email
        .as_deref()
        .and_then(|e| e.split_once('@').map(|(_, d)| d))
        .unwrap_or("");
    let verified_domains: Vec<String> = sqlx::query_scalar(
        "SELECT verified_email_domains FROM workspace_sso_configs WHERE workspace_id = $1",
    )
    .bind(ctx.workspace_id)
    .fetch_optional(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    .unwrap_or_default();
    let domain_is_dns_verified =
        !target_domain.is_empty() && verified_domains.iter().any(|d| d == target_domain);

    let has_other_active_ws_for_profile: bool = if domain_is_dns_verified {
        sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM memberships
                 WHERE user_id = $1 AND workspace_id <> $2
                   AND deactivated_at IS NULL AND role <> 'guest'
             )",
        )
        .bind(user_id)
        .bind(ctx.workspace_id)
        .fetch_one(&st.db)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    } else {
        sqlx::query_scalar(
            "SELECT EXISTS (
                 SELECT 1 FROM memberships
                 WHERE user_id = $1 AND workspace_id <> $2
                   AND deactivated_at IS NULL
             )",
        )
        .bind(user_id)
        .bind(ctx.workspace_id)
        .fetch_one(&st.db)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    };

    // For active updates/profile mutations, skip global `users` overwrite when user also belongs
    // to another workspace (including active external guest when domain is not DNS-verified).
    let snap = st.runtime.load();
    let mut tx = st
        .db
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(ctx.workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, ctx.workspace_id)
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is read-only frozen",
        ));
    }
    let live_creator_role = verify_scim_token_active_in_tx(
        &mut tx,
        ctx.workspace_id,
        Some(ctx.token_id),
        &ctx.creator_role,
    )
    .await?;
    // Strict global lock order (P1-1): `workspaces -> memberships -> users`.
    // Lock and mutate `memberships` BEFORE locking/mutating `users`.
    let locked_mem: Option<(String, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT role, deactivated_at FROM memberships
         WHERE workspace_id = $1 AND user_id = $2 AND role <> 'guest' FOR UPDATE",
    )
    .bind(ctx.workspace_id)
    .bind(user_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let Some((locked_role, locked_deact)) = locked_mem else {
        return Err(scim_error_response(StatusCode::NOT_FOUND, "User not found"));
    };
    if locked_role == "owner" && live_creator_role != "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Admin-created SCIM token cannot modify workspace owner",
        ));
    }
    if locked_role == "admin" && live_creator_role != "owner" {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Admin-created SCIM token cannot modify or deactivate another admin; use an owner-created SCIM token",
        ));
    }

    if active == Some(true) {
        // Security (X-ef71e5af10): Do not reactivate a user if a removal tombstone exists.
        let removed_at: Option<DateTime<Utc>> = sqlx::query_scalar(
            "SELECT removed_at FROM workspace_member_removals
             WHERE workspace_id = $1 AND user_id = $2
             FOR UPDATE",
        )
        .bind(ctx.workspace_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
        if removed_at.is_some() {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Previously removed workspace member cannot be reactivated via SCIM without explicit re-add",
            ));
        }
        let mut effective_plans = snap.plans.clone();
        effective_plans.self_hosted_unrestricted =
            snap.plans.is_self_hosted_unrestricted(snap.billing.enabled);
        if locked_deact.is_some()
            && crate::db::enforce_workspace_seat_quota_in_tx(
                &mut tx,
                ctx.workspace_id,
                &effective_plans,
            )
            .await
            .is_err()
        {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace active member seat quota exceeded",
            ));
        }
        sqlx::query(
            "UPDATE memberships SET deactivated_at = NULL WHERE workspace_id = $1 AND user_id = $2",
        )
        .bind(ctx.workspace_id)
        .bind(user_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
        if locked_deact.is_some() {
            sqlx::query(
                "INSERT INTO channel_members (channel_id, user_id)
                 SELECT id, $2 FROM channels WHERE workspace_id = $1 AND kind = 'public'
                 ORDER BY created_at ASC LIMIT 1
                 ON CONFLICT DO NOTHING",
            )
            .bind(ctx.workspace_id)
            .bind(user_id)
            .execute(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
        }
    }

    // Now lock & update `users` LAST (any Err rolls back the membership update cleanly).
    let needs_user_lock = active == Some(true)
        || (!has_other_active_ws_for_profile && (display_name.is_some() || title.is_some()));
    if needs_user_lock {
        let user_row: Option<(Option<DateTime<Utc>>, String)> = sqlx::query_as(
            "SELECT deactivated_at, lower(email) FROM users WHERE id = $1 FOR UPDATE",
        )
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
        let (user_deact, target_email_lower) = match user_row {
            Some(row) => row,
            None => return Err(scim_error_response(StatusCode::NOT_FOUND, "User not found")),
        };
        // Security (REG-sso-owner-lockout & F-43df24a987): Block SCIM reactivation of a dormant
        // membership when the user is bound by another workspace's active `enforce_sso` policy.
        if active == Some(true)
            && locked_deact.is_some()
            && let Err(err) = crate::sso::ensure_user_not_sso_enforced_outside_workspace_in_tx(
                &mut tx,
                user_id,
                &target_email_lower,
                ctx.workspace_id,
            )
            .await
        {
            return match err {
                ApiError::Forbidden | ApiError::ForbiddenWithCode { .. } => {
                    Err(scim_error_response(
                        StatusCode::FORBIDDEN,
                        "User is bound by another workspace's enforced SSO policy",
                    ))
                }
                _ => Err(scim_error_response(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "DB error",
                )),
            };
        }
        if active == Some(true) && has_other_active_ws_for_profile && user_deact.is_some() {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Cannot reactivate global account belonging to another workspace",
            ));
        }
        if !has_other_active_ws_for_profile {
            if let Some(dn) = display_name {
                sqlx::query(
                    "UPDATE users SET display_name = $2, profile_version = profile_version + 1 WHERE id = $1",
                )
                .bind(user_id)
                .bind(dn)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
            if let Some(t) = title {
                sqlx::query(
                    "UPDATE users SET title = $2, profile_version = profile_version + 1 WHERE id = $1",
                )
                .bind(user_id)
                .bind(t)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
            if active == Some(true) {
                if user_deact.is_some() {
                    // Security (X-03740e0111): Invalidate pre-existing unused email tokens on reactivation.
                    sqlx::query(
                        "UPDATE email_tokens SET used_at = COALESCE(used_at, now())
                         WHERE user_id = $1 AND used_at IS NULL",
                    )
                    .bind(user_id)
                    .execute(&mut *tx)
                    .await
                    .map_err(|_| {
                        scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error")
                    })?;
                }
                sqlx::query(
                    "UPDATE users SET deactivated_at = NULL WHERE id = $1 AND platform_deactivated_at IS NULL",
                )
                .bind(user_id)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
        }
    }

    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Commit failed"))?;

    let dto = get_scim_user(st, ctx, user_id).await?;
    Ok((dto, None))
}

// ============================================================================
// SCIM 2.0 Groups (/scim/v2/Groups)
// ============================================================================

async fn build_scim_group_json(
    pool: &PgPool,
    base_url: &str,
    workspace_id: Uuid,
    group_id: Uuid,
) -> Result<Value, Response> {
    let row = sqlx::query(
        "SELECT id, external_id, display_name, created_at, updated_at
         FROM workspace_scim_groups
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(group_id)
    .bind(workspace_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?
    .ok_or_else(|| scim_error_response(StatusCode::NOT_FOUND, "Group not found"))?;

    let member_rows = sqlx::query(
        "SELECT u.id, u.display_name
         FROM workspace_scim_group_members gm
         JOIN users u ON u.id = gm.user_id
         WHERE gm.group_id = $1
         ORDER BY u.display_name ASC",
    )
    .bind(group_id)
    .fetch_all(pool)
    .await
    .unwrap_or_default();

    let members: Vec<Value> = member_rows
        .into_iter()
        .map(|r| {
            let uid: Uuid = r.get("id");
            let dn: String = r.get("display_name");
            json!({
                "value": uid.to_string(),
                "display": dn,
                "$ref": format!("{base_url}/scim/v2/Users/{uid}"),
            })
        })
        .collect();

    Ok(json!({
        "schemas": [SCIM_SCHEMA_GROUP],
        "id": group_id.to_string(),
        "externalId": row.get::<Option<String>, _>("external_id"),
        "displayName": row.get::<String, _>("display_name"),
        "members": members,
        "meta": {
            "resourceType": "Group",
            "created": row.get::<DateTime<Utc>, _>("created_at").to_rfc3339(),
            "lastModified": row.get::<DateTime<Utc>, _>("updated_at").to_rfc3339(),
            "location": format!("{base_url}/scim/v2/Groups/{group_id}"),
        }
    }))
}

pub async fn list_scim_groups(
    st: &AppState,
    ctx: &ScimAuthContext,
    q: &ScimListQuery,
) -> Result<Value, Response> {
    let base = api_base_for_state(st);
    let parsed_filter = parse_scim_eq_filter(q.filter.as_deref(), &["displayname", "externalid"])?;
    let (filter_name, filter_ext) = match parsed_filter {
        Some((attr, val)) if attr == "externalid" => (None, Some(val)),
        Some((_, val)) => (Some(val), None),
        None => (None, None),
    };
    let ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT id FROM workspace_scim_groups
         WHERE workspace_id = $1
           AND ($2::text IS NULL OR lower(display_name) = $2)
           AND ($3::text IS NULL OR lower(COALESCE(external_id, '')) = $3)
         ORDER BY display_name ASC",
    )
    .bind(ctx.workspace_id)
    .bind(filter_name.as_deref())
    .bind(filter_ext.as_deref())
    .fetch_all(&st.db)
    .await
    .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;

    let mut resources = Vec::with_capacity(ids.len());
    for gid in ids {
        resources.push(build_scim_group_json(&st.db, &base, ctx.workspace_id, gid).await?);
    }
    Ok(json!({
        "schemas": [SCIM_SCHEMA_LIST],
        "totalResults": resources.len(),
        "startIndex": 1,
        "itemsPerPage": resources.len(),
        "Resources": resources,
    }))
}

pub async fn get_scim_group(
    st: &AppState,
    ctx: &ScimAuthContext,
    group_id: Uuid,
) -> Result<Value, Response> {
    build_scim_group_json(&st.db, &api_base_for_state(st), ctx.workspace_id, group_id).await
}

pub async fn create_scim_group(
    st: &AppState,
    ctx: &ScimAuthContext,
    body: &Value,
) -> Result<Value, Response> {
    let display_name = body
        .get("displayName")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 80)
        .ok_or_else(|| scim_error_response(StatusCode::BAD_REQUEST, "Invalid Group displayName"))?;
    let external_id = body
        .get("externalId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let mut tx = st
        .db
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(ctx.workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, ctx.workspace_id)
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is read-only frozen",
        ));
    }
    let _ = verify_scim_token_active_in_tx(
        &mut tx,
        ctx.workspace_id,
        Some(ctx.token_id),
        &ctx.creator_role,
    )
    .await?;
    let gid = Uuid::new_v4();
    let ins = sqlx::query(
        "INSERT INTO workspace_scim_groups (id, workspace_id, external_id, display_name)
         VALUES ($1, $2, $3, $4)",
    )
    .bind(gid)
    .bind(ctx.workspace_id)
    .bind(external_id)
    .bind(display_name)
    .execute(&mut *tx)
    .await;
    if let Err(err) = ins {
        if let sqlx::Error::Database(db) = &err
            && db.code().as_deref() == Some("23505")
        {
            return Err(scim_error_response(
                StatusCode::CONFLICT,
                "Group displayName already exists",
            ));
        }
        return Err(scim_error_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Failed to create SCIM group",
        ));
    }

    if let Some(members) = body.get("members").and_then(Value::as_array) {
        for m in members {
            if let Some(uid) = m
                .get("value")
                .and_then(Value::as_str)
                .and_then(|s| Uuid::parse_str(s).ok())
            {
                sqlx::query(
                    "INSERT INTO workspace_scim_group_members (group_id, user_id)
                     SELECT $1, m.user_id FROM memberships m
                     WHERE m.workspace_id = $2 AND m.user_id = $3 AND m.role <> 'guest'
                     ON CONFLICT DO NOTHING",
                )
                .bind(gid)
                .bind(ctx.workspace_id)
                .bind(uid)
                .execute(&mut *tx)
                .await
                .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
            }
        }
    }
    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Commit failed"))?;

    get_scim_group(st, ctx, gid).await
}

pub async fn patch_scim_group(
    st: &AppState,
    ctx: &ScimAuthContext,
    group_id: Uuid,
    body: &Value,
) -> Result<Value, Response> {
    let _ = get_scim_group(st, ctx, group_id).await?;
    let ops = body
        .get("Operations")
        .or_else(|| body.get("operations"))
        .and_then(Value::as_array)
        .ok_or_else(|| scim_error_response(StatusCode::BAD_REQUEST, "Missing Operations"))?;

    let mut tx = st
        .db
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(ctx.workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, ctx.workspace_id)
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is read-only frozen",
        ));
    }
    let _ = verify_scim_token_active_in_tx(
        &mut tx,
        ctx.workspace_id,
        Some(ctx.token_id),
        &ctx.creator_role,
    )
    .await?;

    for op in ops {
        let kind = op
            .get("op")
            .and_then(Value::as_str)
            .unwrap_or("replace")
            .to_ascii_lowercase();
        let path = op
            .get("path")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let val = op.get("value");

        if path == "displayname" {
            if let Some(dn) = val
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.chars().count() <= 80)
            {
                let upd = sqlx::query(
                    "UPDATE workspace_scim_groups SET display_name = $2, updated_at = now() WHERE id = $1",
                )
                .bind(group_id)
                .bind(dn)
                .execute(&mut *tx)
                .await;
                if let Err(err) = upd {
                    if let sqlx::Error::Database(db) = &err
                        && db.code().as_deref() == Some("23505")
                    {
                        return Err(scim_error_response(
                            StatusCode::CONFLICT,
                            "Group displayName already exists",
                        ));
                    }
                    return Err(scim_error_response(
                        StatusCode::INTERNAL_SERVER_ERROR,
                        "DB error",
                    ));
                }
            }
        } else if path.starts_with("members") {
            match kind.as_str() {
                "replace" => {
                    sqlx::query("DELETE FROM workspace_scim_group_members WHERE group_id = $1")
                        .bind(group_id)
                        .execute(&mut *tx)
                        .await
                        .map_err(|_| {
                            scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error")
                        })?;
                    if let Some(arr) = val.and_then(Value::as_array) {
                        for m in arr {
                            if let Some(uid) = m
                                .get("value")
                                .and_then(Value::as_str)
                                .and_then(|s| Uuid::parse_str(s).ok())
                            {
                                sqlx::query(
                                    "INSERT INTO workspace_scim_group_members (group_id, user_id)
                                     SELECT $1, m.user_id FROM memberships m
                                     WHERE m.workspace_id = $2 AND m.user_id = $3 AND m.role <> 'guest'
                                     ON CONFLICT DO NOTHING",
                                )
                                .bind(group_id)
                                .bind(ctx.workspace_id)
                                .bind(uid)
                                .execute(&mut *tx)
                                .await
                                .map_err(|_| {
                                    scim_error_response(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "DB error",
                                    )
                                })?;
                            }
                        }
                    }
                }
                "add" => {
                    if let Some(arr) = val.and_then(Value::as_array) {
                        for m in arr {
                            if let Some(uid) = m
                                .get("value")
                                .and_then(Value::as_str)
                                .and_then(|s| Uuid::parse_str(s).ok())
                            {
                                sqlx::query(
                                    "INSERT INTO workspace_scim_group_members (group_id, user_id)
                                     SELECT $1, m.user_id FROM memberships m
                                     WHERE m.workspace_id = $2 AND m.user_id = $3 AND m.role <> 'guest'
                                     ON CONFLICT DO NOTHING",
                                )
                                .bind(group_id)
                                .bind(ctx.workspace_id)
                                .bind(uid)
                                .execute(&mut *tx)
                                .await
                                .map_err(|_| {
                                    scim_error_response(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "DB error",
                                    )
                                })?;
                            }
                        }
                    }
                }
                "remove" => {
                    if let Some(arr) = val.and_then(Value::as_array) {
                        for m in arr {
                            if let Some(uid) = m
                                .get("value")
                                .and_then(Value::as_str)
                                .and_then(|s| Uuid::parse_str(s).ok())
                            {
                                sqlx::query(
                                    "DELETE FROM workspace_scim_group_members WHERE group_id = $1 AND user_id = $2",
                                )
                                .bind(group_id)
                                .bind(uid)
                                .execute(&mut *tx)
                                .await
                                .map_err(|_| {
                                    scim_error_response(
                                        StatusCode::INTERNAL_SERVER_ERROR,
                                        "DB error",
                                    )
                                })?;
                            }
                        }
                    } else if let Some(uid) = parse_member_remove_path_uid(&path) {
                        sqlx::query(
                            "DELETE FROM workspace_scim_group_members WHERE group_id = $1 AND user_id = $2",
                        )
                        .bind(group_id)
                        .bind(uid)
                        .execute(&mut *tx)
                        .await
                        .map_err(|_| {
                            scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error")
                        })?;
                    }
                }
                _ => {}
            }
        }
    }

    sqlx::query("UPDATE workspace_scim_groups SET updated_at = now() WHERE id = $1")
        .bind(group_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Commit failed"))?;
    get_scim_group(st, ctx, group_id).await
}

pub async fn delete_scim_group(
    st: &AppState,
    ctx: &ScimAuthContext,
    group_id: Uuid,
) -> Result<(), Response> {
    let mut tx = st
        .db
        .begin()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    let ws_susp: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(ctx.workspace_id)
            .fetch_optional(&mut *tx)
            .await
            .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    match ws_susp {
        None => {
            return Err(scim_error_response(
                StatusCode::NOT_FOUND,
                "Workspace not found",
            ));
        }
        Some(Some(_)) => {
            return Err(scim_error_response(
                StatusCode::FORBIDDEN,
                "Workspace is suspended",
            ));
        }
        Some(None) => {}
    }
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, ctx.workspace_id)
        .await
        .is_err()
    {
        return Err(scim_error_response(
            StatusCode::FORBIDDEN,
            "Workspace is read-only frozen",
        ));
    }
    let _ = verify_scim_token_active_in_tx(
        &mut tx,
        ctx.workspace_id,
        Some(ctx.token_id),
        &ctx.creator_role,
    )
    .await?;
    let res = sqlx::query("DELETE FROM workspace_scim_groups WHERE id = $1 AND workspace_id = $2")
        .bind(group_id)
        .bind(ctx.workspace_id)
        .execute(&mut *tx)
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "DB error"))?;
    if res.rows_affected() == 0 {
        return Err(scim_error_response(
            StatusCode::NOT_FOUND,
            "Group not found",
        ));
    }
    tx.commit()
        .await
        .map_err(|_| scim_error_response(StatusCode::INTERNAL_SERVER_ERROR, "Commit failed"))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{parse_scim_bool, parse_scim_eq_filter};
    use axum::http::StatusCode;
    use serde_json::json;

    #[test]
    fn parse_scim_bool_handles_entra_id_string_booleans() {
        assert_eq!(parse_scim_bool(Some(&json!(true))), Some(true));
        assert_eq!(parse_scim_bool(Some(&json!(false))), Some(false));
        assert_eq!(parse_scim_bool(Some(&json!("True"))), Some(true));
        assert_eq!(parse_scim_bool(Some(&json!("False"))), Some(false));
        assert_eq!(parse_scim_bool(Some(&json!("  false  "))), Some(false));
        assert_eq!(parse_scim_bool(Some(&json!("TRUE"))), Some(true));
        assert_eq!(parse_scim_bool(Some(&json!("yes"))), None);
        assert_eq!(parse_scim_bool(Some(&json!(1))), None);
        assert_eq!(parse_scim_bool(None), None);
    }

    #[test]
    fn parse_scim_eq_filter_fails_closed_on_unsupported_operators_or_attrs() {
        let allowed = ["username", "emails.value", "emails[type eq \"work\"].value"];
        assert_eq!(
            parse_scim_eq_filter(Some("userName eq \"alice@acme.com\""), &allowed).unwrap(),
            Some(("username".to_string(), "alice@acme.com".to_string()))
        );
        // P1-5: Microsoft Entra ID nested value-path filter with both double and single quotes
        assert_eq!(
            parse_scim_eq_filter(
                Some("emails[type eq \"work\"].value eq \"Alice@Acme.com\""),
                &allowed
            )
            .unwrap(),
            Some((
                "emails[type eq \"work\"].value".to_string(),
                "alice@acme.com".to_string()
            ))
        );
        assert_eq!(
            parse_scim_eq_filter(
                Some("emails[type eq 'work'].value eq 'Alice@Acme.com'"),
                &allowed
            )
            .unwrap(),
            Some((
                "emails[type eq \"work\"].value".to_string(),
                "alice@acme.com".to_string()
            ))
        );
        assert_eq!(parse_scim_eq_filter(None, &allowed).unwrap(), None);
        for bad in [
            "userName co \"alice\"",
            "userName eq \"a@b.com\" or active eq true",
            "unknownAttr eq \"foo\"",
            "userName eq unquoted",
            "emails[type eq \"work\"].value",
        ] {
            let err_resp = parse_scim_eq_filter(Some(bad), &allowed).unwrap_err();
            assert_eq!(
                err_resp.status(),
                StatusCode::BAD_REQUEST,
                "SCIM filter `{bad}` must fail closed with 400"
            );
        }
    }
}
