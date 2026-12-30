//! REST API, Outbound Runner Heartbeat, and Blind E2EE WebSocket Relay for OarChat Pilot.

use crate::auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{attach_pilot_card, normalize_body_full_with_limits_and_card};
use crate::pilot::{
    RUNNER_TOKEN_PREFIX, compute_live_host_status, generate_prefixed_id, random_token,
    scrub_secrets_for_channel_card, sha256_hex, truncate_clean,
};
use crate::state::AppState;
use axum::Json;
use axum::extract::ws::{Message as WsMessage, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use futures_util::{SinkExt, StreamExt};
use oarchat_protocol::{
    AutoPairPilotHostRequest, AutoPairPilotHostResponse, CreatePilotAgentRequest,
    CreatePilotHostRequest, CreatePilotHostResponse, CreatePilotProjectRequest,
    CreatePilotWorkspaceRequest, MessageDto, PilotAgentDto, PilotAttentionStateDto, PilotCardDto,
    PilotDeviceKeyDto, PilotDiffFileDto, PilotFileEntryDto, PilotHarnessCapabilityDto,
    PilotHostDto, PilotHostHeartbeatRequest, PilotHostHeartbeatResponse, PilotOverviewResponse,
    PilotPermissionRequestDto, PilotProjectDto, PilotRelayEnvelopeDto, PilotTerminalInputRequest,
    PilotTerminalOutputDto, PilotTimelineItemDto, PilotWorkspaceDetailResponse, PilotWorkspaceDto,
    RegisterPilotDeviceKeyRequest, ResolvePilotPermissionRequest, RotatePilotHostTokenResponse,
    SendPilotPromptRequest, SharePilotCardRequest, UpdatePilotWorkspaceRequest,
};
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

type St = State<AppState>;

const PILOT_WRITE_LIMIT_PER_MIN: u32 = 120;
const PILOT_MAX_HOSTS_PER_WORKSPACE: i64 = 64;
const PILOT_MAX_PROJECTS_PER_WORKSPACE: i64 = 128;
const PILOT_MAX_WORKSPACES_PER_WORKSPACE: i64 = 256;

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

async fn authenticate_user_session(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
    let raw = bearer_token(headers).ok_or(ApiError::Unauthorized)?;
    if raw.starts_with(RUNNER_TOKEN_PREFIX)
        || raw.starts_with("ocm_live_")
        || raw.starts_with("oca_live_")
    {
        return Err(ApiError::forbidden(
            "pilot_runner_token_not_user_session",
            "Runner tokens cannot access workspace user endpoints",
        ));
    }
    let (user_id, _, _) = auth::require_ws_session(raw, state).await?;
    Ok(user_id)
}

async fn authenticate_runner_token(
    state: &AppState,
    headers: &HeaderMap,
) -> ApiResult<(String, Uuid)> {
    let raw = bearer_token(headers).ok_or(ApiError::Unauthorized)?;
    if !raw.starts_with(RUNNER_TOKEN_PREFIX) {
        return Err(ApiError::Unauthorized);
    }
    let hash = sha256_hex(raw);
    let row: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT id, workspace_id
         FROM pilot_hosts
         WHERE token_hash = $1 AND deleted_at IS NULL",
    )
    .bind(&hash)
    .fetch_optional(&state.db)
    .await?;
    row.ok_or(ApiError::Unauthorized)
}

async fn require_workspace_non_guest(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<(Uuid, String)> {
    let user_id = authenticate_user_session(state, headers).await?;
    let role = db::workspace_role(&state.db, workspace_id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if role == "guest" {
        return Err(ApiError::forbidden(
            "guest_pilot_forbidden",
            "External guests cannot access OarChat Pilot",
        ));
    }
    Ok((user_id, role))
}

async fn require_workspace_admin(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<Uuid> {
    let (user_id, role) = require_workspace_non_guest(state, headers, workspace_id).await?;
    if role != "owner" && role != "admin" {
        return Err(ApiError::forbidden(
            "pilot_admin_required",
            "Only workspace owners and admins can manage Pilot runner hosts",
        ));
    }
    Ok(user_id)
}

async fn enforce_pilot_write_rate(
    state: &AppState,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    crate::api::enforce_rate(
        state,
        "pilot_write",
        &format!("{workspace_id}:{user_id}"),
        PILOT_WRITE_LIMIT_PER_MIN,
        60,
    )
    .await
}

fn runner_ws_url(state: &AppState) -> String {
    let base = state.public_api_base_url.trim_end_matches('/');
    let base = if base.is_empty() {
        state.app_base_url.trim_end_matches('/')
    } else {
        base
    };
    if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}/v1/pilot/ws/runner")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}/v1/pilot/ws/runner")
    } else {
        format!("{base}/v1/pilot/ws/runner")
    }
}

fn host_dto_from_row(state: &AppState, row: &sqlx::postgres::PgRow) -> PilotHostDto {
    let id: String = row.get("id");
    let stored_status: String = row.get("status");
    let last_seen_at: Option<DateTime<Utc>> = row.get("last_seen_at");
    let ws_connected = state.memory.pilot_relay.is_runner_connected(&id);
    let status = compute_live_host_status(&stored_status, last_seen_at, ws_connected);
    let harnesses: Vec<PilotHarnessCapabilityDto> = row
        .try_get::<serde_json::Value, _>("harnesses_json")
        .ok()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();

    PilotHostDto {
        id,
        workspace_id: row.get("workspace_id"),
        name: row.get("name"),
        os_name: row.get("os_name"),
        arch: row.get("arch"),
        runner_version: row.get("runner_version"),
        status,
        transport_kind: row.get("transport_kind"),
        latency_ms: row.get("latency_ms"),
        active_workspaces: row.get::<i32, _>("active_workspaces").max(0) as u32,
        harnesses,
        uds_path: row.get("uds_path"),
        runner_x25519_pubkey_b64: row.try_get("runner_x25519_pubkey_b64").ok().flatten(),
        is_local_auto: row.try_get("is_local_auto").unwrap_or(false),
        last_seen_at,
        created_at: row.get("created_at"),
    }
}

fn workspace_dto_from_row(row: &sqlx::postgres::PgRow) -> PilotWorkspaceDto {
    PilotWorkspaceDto {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        project_id: row.get("project_id"),
        project_name: row.try_get("project_name").ok().flatten(),
        host_id: row.get("host_id"),
        host_name: row.try_get("host_name").unwrap_or_default(),
        title: row.get("title"),
        branch: row.get("branch"),
        base_ref: row.get("base_ref"),
        isolation_mode: row.get("isolation_mode"),
        ref_mode: row.get("ref_mode"),
        launch_mode: row.get("launch_mode"),
        worktree_path: row.get("worktree_path"),
        status: row.get("status"),
        provider: row.get("provider"),
        model: row.get("model"),
        agent_mode: row.get("agent_mode"),
        pinned: row.get("pinned"),
        unread: row.get("unread"),
        pr_number: row
            .get::<Option<i32>, _>("pr_number")
            .map(|n| n.max(0) as u32),
        pr_status: row.get("pr_status"),
        ci_status: row.get("ci_status"),
        additions: row.get::<i32, _>("additions").max(0) as u32,
        deletions: row.get::<i32, _>("deletions").max(0) as u32,
        context_used_pct: row.get("context_used_pct"),
        active_agent_count: row
            .try_get::<i64, _>("active_agent_count")
            .unwrap_or(0)
            .max(0) as u32,
        pending_permission_count: row
            .try_get::<i64, _>("pending_permission_count")
            .unwrap_or(0)
            .max(0) as u32,
        updated_at: row.get("updated_at"),
        created_at: row.get("created_at"),
    }
}

pub async fn get_pilot_overview(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<Json<PilotOverviewResponse>> {
    let (_user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;

    let host_rows = sqlx::query(
        "SELECT * FROM pilot_hosts
         WHERE workspace_id = $1 AND deleted_at IS NULL
         ORDER BY created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    let hosts: Vec<PilotHostDto> = host_rows
        .iter()
        .map(|r| host_dto_from_row(&state, r))
        .collect();

    let project_rows = sqlx::query(
        "SELECT p.*,
                (SELECT COUNT(*) FROM pilot_workspaces pw
                 WHERE pw.project_id = p.id AND pw.archived_at IS NULL) AS active_workspace_count
         FROM pilot_projects p
         WHERE p.workspace_id = $1 AND p.deleted_at IS NULL
         ORDER BY p.created_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    let projects: Vec<PilotProjectDto> = project_rows
        .iter()
        .map(|r| PilotProjectDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            host_id: r.get("host_id"),
            name: r.get("name"),
            repo_path: r.get("repo_path"),
            icon_badge: r.get("icon_badge"),
            accent_kind: r.get("accent_kind"),
            default_branch: r.get("default_branch"),
            active_workspace_count: r.get::<i64, _>("active_workspace_count").max(0) as u32,
            created_at: r.get("created_at"),
        })
        .collect();

    let ws_rows = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                (SELECT COUNT(*) FROM pilot_agents a
                 WHERE a.pilot_workspace_id = pw.id AND a.status = 'working') AS active_agent_count,
                (SELECT COUNT(*) FROM pilot_permissions perm
                 WHERE perm.pilot_workspace_id = pw.id AND perm.status = 'pending') AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.workspace_id = $1 AND pw.archived_at IS NULL
         ORDER BY pw.pinned DESC, pw.updated_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    let workspaces: Vec<PilotWorkspaceDto> = ws_rows.iter().map(workspace_dto_from_row).collect();

    let active_working_count = workspaces.iter().filter(|w| w.status == "working").count() as u32;
    let pending_permission_count: u32 = workspaces.iter().map(|w| w.pending_permission_count).sum();
    let total_additions: u32 = workspaces.iter().map(|w| w.additions).sum();
    let total_deletions: u32 = workspaces.iter().map(|w| w.deletions).sum();
    let online_hosts = hosts.iter().filter(|h| h.status == "online").count() as u32;
    let capacity_slots = (online_hosts.max(1) * 4) as f64;
    let usage_pct = if active_working_count > 0 {
        ((active_working_count as f64 / capacity_slots) * 100.0).clamp(5.0, 100.0)
    } else if !workspaces.is_empty() {
        (((workspaces.len() as f64) / (capacity_slots * 2.0)) * 100.0).clamp(0.0, 85.0)
    } else {
        0.0
    };
    let usage_label = if online_hosts > 0 {
        format!("Runner Fleet · {online_hosts} online · {active_working_count} working")
    } else {
        "Runner Fleet".to_string()
    };

    Ok(Json(PilotOverviewResponse {
        hosts,
        projects,
        workspaces,
        active_working_count,
        pending_permission_count,
        total_additions,
        total_deletions,
        usage_label,
        usage_pct,
        runner_ws_url: runner_ws_url(&state),
        synced_at: Utc::now(),
    }))
}

pub async fn create_pilot_host(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<CreatePilotHostRequest>,
) -> ApiResult<Json<CreatePilotHostResponse>> {
    let user_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_pilot_write_rate(&state, workspace_id, user_id).await?;

    let name = truncate_clean(&req.name, 80);
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "pilot_host_name_required",
            "Host name is required",
        ));
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pilot_hosts WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;
    if count >= PILOT_MAX_HOSTS_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "pilot_host_limit_reached",
            "Workspace host limit reached",
        ));
    }

    let id = generate_prefixed_id("phost", &name);
    let raw_token = random_token(RUNNER_TOKEN_PREFIX, 32);
    let token_hash = sha256_hex(&raw_token);
    let os_name = req
        .os_name
        .as_deref()
        .map(|s| truncate_clean(s, 40))
        .unwrap_or_default();
    let arch = req
        .arch
        .as_deref()
        .map(|s| truncate_clean(s, 24))
        .unwrap_or_default();

    let row = sqlx::query(
        "INSERT INTO pilot_hosts
         (id, workspace_id, name, token_hash, os_name, arch, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7)
         RETURNING *",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&token_hash)
    .bind(&os_name)
    .bind(&arch)
    .bind(user_id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(CreatePilotHostResponse {
        host: host_dto_from_row(&state, &row),
        runner_token: raw_token,
        runner_ws_url: runner_ws_url(&state),
    }))
}

pub(crate) fn validate_machine_fingerprint(raw: &str) -> Result<String, ApiError> {
    let fp = raw.trim();
    if fp.len() < 16
        || fp.len() > 96
        || !fp
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ApiError::bad_request(
            "pilot_machine_fingerprint_invalid",
            "Machine fingerprint must be 16..96 ASCII alphanumeric/hyphen/underscore characters",
        ));
    }
    Ok(fp.to_string())
}

/// Idempotently auto-pairs the calling desktop user's local machine as a Pilot runner host.
///
/// Allowed for all non-guest workspace members (`owner`, `admin`, `member`); external guests
/// receive `403 guest_pilot_forbidden`.
pub async fn auto_pair_pilot_host(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<AutoPairPilotHostRequest>,
) -> ApiResult<Json<AutoPairPilotHostResponse>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    enforce_pilot_write_rate(&state, workspace_id, user_id).await?;

    let fingerprint = validate_machine_fingerprint(&req.machine_fingerprint)?;
    let name_clean = truncate_clean(&req.name, 80);
    let name = if name_clean.is_empty() {
        "My Computer".to_string()
    } else {
        name_clean
    };
    let os_name = req
        .os_name
        .as_deref()
        .map(|s| truncate_clean(s, 40))
        .unwrap_or_default();
    let arch = req
        .arch
        .as_deref()
        .map(|s| truncate_clean(s, 24))
        .unwrap_or_default();

    let existing = sqlx::query(
        "SELECT * FROM pilot_hosts
         WHERE workspace_id = $1 AND created_by = $2 AND machine_fingerprint = $3 AND deleted_at IS NULL
         LIMIT 1",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(&fingerprint)
    .fetch_optional(&state.db)
    .await?;

    if let Some(row) = existing {
        let host_id: String = row.get("id");
        let need_token = req.force_rotate || !req.has_local_token;
        if need_token {
            let raw_token = random_token(RUNNER_TOKEN_PREFIX, 32);
            let token_hash = sha256_hex(&raw_token);
            let updated = sqlx::query(
                "UPDATE pilot_hosts
                 SET token_hash = $2,
                     os_name = COALESCE(NULLIF($3, ''), os_name),
                     arch = COALESCE(NULLIF($4, ''), arch),
                     is_local_auto = TRUE,
                     updated_at = now()
                 WHERE id = $1 AND deleted_at IS NULL
                 RETURNING *",
            )
            .bind(&host_id)
            .bind(&token_hash)
            .bind(&os_name)
            .bind(&arch)
            .fetch_one(&state.db)
            .await?;
            return Ok(Json(AutoPairPilotHostResponse {
                host: host_dto_from_row(&state, &updated),
                runner_token: Some(raw_token),
                runner_ws_url: runner_ws_url(&state),
                already_paired: true,
            }));
        }

        let updated = sqlx::query(
            "UPDATE pilot_hosts
             SET os_name = COALESCE(NULLIF($2, ''), os_name),
                 arch = COALESCE(NULLIF($3, ''), arch),
                 updated_at = now()
             WHERE id = $1 AND deleted_at IS NULL
             RETURNING *",
        )
        .bind(&host_id)
        .bind(&os_name)
        .bind(&arch)
        .fetch_one(&state.db)
        .await?;
        return Ok(Json(AutoPairPilotHostResponse {
            host: host_dto_from_row(&state, &updated),
            runner_token: None,
            runner_ws_url: runner_ws_url(&state),
            already_paired: true,
        }));
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pilot_hosts WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;
    if count >= PILOT_MAX_HOSTS_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "pilot_host_limit_reached",
            "Workspace host limit reached",
        ));
    }

    let id = generate_prefixed_id("phost", &name);
    let raw_token = random_token(RUNNER_TOKEN_PREFIX, 32);
    let token_hash = sha256_hex(&raw_token);

    let insert_res = sqlx::query(
        "INSERT INTO pilot_hosts
         (id, workspace_id, name, token_hash, os_name, arch, created_by, machine_fingerprint, is_local_auto)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, TRUE)
         RETURNING *",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&token_hash)
    .bind(&os_name)
    .bind(&arch)
    .bind(user_id)
    .bind(&fingerprint)
    .fetch_one(&state.db)
    .await;

    match insert_res {
        Ok(row) => Ok(Json(AutoPairPilotHostResponse {
            host: host_dto_from_row(&state, &row),
            runner_token: Some(raw_token),
            runner_ws_url: runner_ws_url(&state),
            already_paired: false,
        })),
        Err(sqlx::Error::Database(db_err)) if db_err.code().as_deref() == Some("23505") => {
            // Concurrent desktop window raced on first auto-pair; return existing paired host
            let row = sqlx::query(
                "SELECT * FROM pilot_hosts
                 WHERE workspace_id = $1 AND created_by = $2 AND machine_fingerprint = $3 AND deleted_at IS NULL
                 LIMIT 1",
            )
            .bind(workspace_id)
            .bind(user_id)
            .bind(&fingerprint)
            .fetch_one(&state.db)
            .await?;
            Ok(Json(AutoPairPilotHostResponse {
                host: host_dto_from_row(&state, &row),
                runner_token: None,
                runner_ws_url: runner_ws_url(&state),
                already_paired: true,
            }))
        }
        Err(err) => Err(err.into()),
    }
}

pub async fn rotate_pilot_host_token(
    State(state): St,
    Path(host_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<RotatePilotHostTokenResponse>> {
    let ws_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM pilot_hosts WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&host_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let user_id = require_workspace_admin(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    let raw_token = random_token(RUNNER_TOKEN_PREFIX, 32);
    let token_hash = sha256_hex(&raw_token);
    sqlx::query(
        "UPDATE pilot_hosts SET token_hash = $2, updated_at = now()
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&host_id)
    .bind(&token_hash)
    .execute(&state.db)
    .await?;

    Ok(Json(RotatePilotHostTokenResponse {
        host_id,
        runner_token: raw_token,
        runner_ws_url: runner_ws_url(&state),
    }))
}

pub async fn delete_pilot_host(
    State(state): St,
    Path(host_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let row: Option<(Uuid, Option<Uuid>, bool)> = sqlx::query_as(
        "SELECT workspace_id, created_by, is_local_auto
         FROM pilot_hosts WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&host_id)
    .fetch_optional(&state.db)
    .await?;
    let (ws_id, created_by, is_local_auto) = row.ok_or(ApiError::NotFound)?;
    let (user_id, role) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    let can_delete =
        role == "owner" || role == "admin" || (is_local_auto && created_by == Some(user_id));
    if !can_delete {
        return Err(ApiError::forbidden(
            "pilot_admin_required",
            "Only workspace owners and admins can manage Pilot runner hosts",
        ));
    }
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    sqlx::query(
        "UPDATE pilot_hosts SET deleted_at = now(), status = 'offline', updated_at = now()
         WHERE id = $1",
    )
    .bind(&host_id)
    .execute(&state.db)
    .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_pilot_project(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<CreatePilotProjectRequest>,
) -> ApiResult<Json<PilotProjectDto>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    enforce_pilot_write_rate(&state, workspace_id, user_id).await?;

    let name = truncate_clean(&req.name, 80);
    let repo_path = truncate_clean(&req.repo_path, 320);
    if name.is_empty() || repo_path.is_empty() {
        return Err(ApiError::bad_request(
            "pilot_project_fields_required",
            "Project name and repo_path are required",
        ));
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pilot_projects WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;
    if count >= PILOT_MAX_PROJECTS_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "pilot_project_limit_reached",
            "Workspace project limit reached",
        ));
    }

    let id = generate_prefixed_id("pproj", &name);
    let icon_badge = req
        .icon_badge
        .as_deref()
        .map(|s| truncate_clean(s, 3))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            name.chars()
                .next()
                .map(|c| c.to_uppercase().to_string())
                .unwrap_or_else(|| "P".to_string())
        });
    let accent_kind = match req.accent_kind.as_deref() {
        Some("sage" | "amber" | "violet" | "slate" | "ink") => {
            req.accent_kind.as_deref().unwrap().to_string()
        }
        _ => "ink".to_string(),
    };
    let default_branch = req
        .default_branch
        .as_deref()
        .map(|s| truncate_clean(s, 80))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string());

    let row = sqlx::query(
        "INSERT INTO pilot_projects
         (id, workspace_id, host_id, name, repo_path, icon_badge, accent_kind, default_branch, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)
         RETURNING *",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&req.host_id)
    .bind(&name)
    .bind(&repo_path)
    .bind(&icon_badge)
    .bind(&accent_kind)
    .bind(&default_branch)
    .bind(user_id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(PilotProjectDto {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        host_id: row.get("host_id"),
        name: row.get("name"),
        repo_path: row.get("repo_path"),
        icon_badge: row.get("icon_badge"),
        accent_kind: row.get("accent_kind"),
        default_branch: row.get("default_branch"),
        active_workspace_count: 0,
        created_at: row.get("created_at"),
    }))
}

pub async fn delete_pilot_project(
    State(state): St,
    Path(project_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let ws_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM pilot_projects WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    sqlx::query("UPDATE pilot_projects SET deleted_at = now() WHERE id = $1")
        .bind(&project_id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_pilot_workspace(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<CreatePilotWorkspaceRequest>,
) -> ApiResult<Json<PilotWorkspaceDto>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    enforce_pilot_write_rate(&state, workspace_id, user_id).await?;

    let title = truncate_clean(&req.title, 160);
    if title.is_empty() {
        return Err(ApiError::bad_request(
            "pilot_workspace_title_required",
            "Workspace title is required",
        ));
    }

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM pilot_workspaces WHERE workspace_id = $1 AND archived_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;
    if count >= PILOT_MAX_WORKSPACES_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "pilot_workspace_limit_reached",
            "Active Pilot workspace limit reached",
        ));
    }

    let id = generate_prefixed_id("pws", &title);
    let isolation_mode = match req.isolation_mode.as_deref() {
        Some("local") => "local",
        Some("existing") => "existing",
        _ => "worktree",
    };
    let existing_worktree_path = req
        .existing_worktree_path
        .as_deref()
        .map(|s| truncate_clean(s, 512))
        .filter(|s| !s.is_empty());
    if isolation_mode == "existing" && existing_worktree_path.is_none() {
        return Err(ApiError::bad_request(
            "pilot_existing_worktree_required",
            "Please select an existing worktree path",
        ));
    }
    let ref_mode = match req.ref_mode.as_deref() {
        Some("checkout") => "checkout",
        _ => "branch_off",
    };
    let launch_mode = match req.launch_mode.as_deref() {
        Some("terminal") => "terminal",
        _ => "chat",
    };
    let effective_pr_number = (isolation_mode == "worktree")
        .then_some(req.pr_number)
        .flatten()
        .filter(|&n| n > 0);
    let base_ref = req
        .base_ref
        .as_deref()
        .map(|s| truncate_clean(s, 100))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "main".to_string());
    let branch = req
        .branch
        .as_deref()
        .map(|s| truncate_clean(s, 100))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if isolation_mode == "worktree" {
                if let Some(pr_num) = effective_pr_number {
                    if !base_ref.is_empty() && base_ref != "main" && base_ref != "origin/main" {
                        base_ref.clone()
                    } else {
                        format!("pr/{pr_num}")
                    }
                } else if ref_mode == "checkout" {
                    base_ref
                        .strip_prefix("origin/")
                        .unwrap_or(&base_ref)
                        .to_string()
                } else {
                    format!("feat/{}", id.trim_start_matches("pws-"))
                }
            } else {
                base_ref.clone()
            }
        });
    let initial_worktree_path = existing_worktree_path.clone().unwrap_or_default();
    let provider = req
        .provider
        .as_deref()
        .map(|s| truncate_clean(s, 64))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "codex".to_string());
    let model = req
        .model
        .as_deref()
        .map(|s| truncate_clean(s, 128))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "gpt-5.4".to_string());
    let agent_mode = req
        .agent_mode
        .as_deref()
        .map(|s| truncate_clean(s, 32))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "plan".to_string());
    let resolved_host_id: Option<String> = if req.host_id.is_some() {
        req.host_id.clone()
    } else {
        // Auto-select caller's local auto-paired host first, otherwise any online host in workspace
        let candidates: Vec<(String, Option<Uuid>, bool, String, Option<DateTime<Utc>>)> =
            sqlx::query_as(
                "SELECT id, created_by, is_local_auto, status, last_seen_at
                 FROM pilot_hosts
                 WHERE workspace_id = $1 AND deleted_at IS NULL
                 ORDER BY is_local_auto DESC, created_at ASC",
            )
            .bind(workspace_id)
            .fetch_all(&state.db)
            .await?;
        let online_pick = |want_mine: bool| {
            candidates
                .iter()
                .find_map(|(hid, cby, is_local, st, seen)| {
                    let is_online = compute_live_host_status(
                        st,
                        *seen,
                        state.memory.pilot_relay.is_runner_connected(hid),
                    ) == "online";
                    if is_online && (!want_mine || (*is_local && *cby == Some(user_id))) {
                        Some(hid.clone())
                    } else {
                        None
                    }
                })
        };
        online_pick(true)
            .or_else(|| online_pick(false))
            .or_else(|| candidates.first().map(|(hid, _, _, _, _)| hid.clone()))
    };
    let has_prompt = req
        .initial_prompt
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let initial_status = if has_prompt { "working" } else { "idle" };

    let mut tx = state.db.begin().await?;
    sqlx::query(
        "INSERT INTO pilot_workspaces
         (id, workspace_id, project_id, host_id, title, branch, base_ref, isolation_mode,
          ref_mode, launch_mode, worktree_path, status, provider, model, agent_mode, pr_number, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17)",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&req.project_id)
    .bind(&resolved_host_id)
    .bind(&title)
    .bind(&branch)
    .bind(&base_ref)
    .bind(isolation_mode)
    .bind(ref_mode)
    .bind(launch_mode)
    .bind(&initial_worktree_path)
    .bind(initial_status)
    .bind(&provider)
    .bind(&model)
    .bind(&agent_mode)
    .bind(effective_pr_number.map(|n| n as i32))
    .bind(user_id)
    .execute(&mut *tx)
    .await?;

    let agent_id = generate_prefixed_id("pagent", &provider);
    sqlx::query(
        "INSERT INTO pilot_agents
         (id, pilot_workspace_id, workspace_id, provider, model, agent_mode, status, title)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(&agent_id)
    .bind(&id)
    .bind(workspace_id)
    .bind(&provider)
    .bind(&model)
    .bind(&agent_mode)
    .bind(initial_status)
    .bind(&title)
    .execute(&mut *tx)
    .await?;

    if let Some(prompt) = req
        .initial_prompt
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let ev_id = generate_prefixed_id("pev", "user");
        sqlx::query(
            "INSERT INTO pilot_timeline_events
             (id, pilot_workspace_id, workspace_id, agent_id, kind, role_label, content)
             VALUES ($1, $2, $3, $4, 'user', 'User', $5)",
        )
        .bind(&ev_id)
        .bind(&id)
        .bind(workspace_id)
        .bind(&agent_id)
        .bind(prompt)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    // Look up project repo_path so runner can create real CoW worktree
    let project_repo_path: Option<String> = if let Some(ref pid) = req.project_id {
        sqlx::query_scalar(
            "SELECT repo_path FROM pilot_projects
             WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
        )
        .bind(pid)
        .bind(workspace_id)
        .fetch_optional(&state.db)
        .await?
    } else {
        None
    };

    // Dispatch workspace creation command to the target runner if online.
    if let Some(ref host_id) = resolved_host_id {
        state.memory.pilot_relay.send_to_runner(
            host_id,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: id.clone(),
                seq: 0,
                kind: "workspace_create".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({
                    "agent_id": agent_id,
                    "repo_path": project_repo_path,
                    "existing_worktree_path": existing_worktree_path,
                    "branch": branch,
                    "base_ref": base_ref,
                    "isolation_mode": isolation_mode,
                    "ref_mode": ref_mode,
                    "pr_number": effective_pr_number,
                    "launch_mode": launch_mode,
                    "provider": provider,
                    "model": model,
                    "thinking_option_id": req.thinking_option_id,
                    "agent_mode": agent_mode,
                    "initial_prompt": req.initial_prompt,
                    "import_session_id": req.import_session_id,
                })),
                ts: Utc::now(),
            },
        );
    }

    let row = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                (SELECT COUNT(*) FROM pilot_agents a
                 WHERE a.pilot_workspace_id = pw.id AND a.status = 'working') AS active_agent_count,
                (SELECT COUNT(*) FROM pilot_permissions perm
                 WHERE perm.pilot_workspace_id = pw.id AND perm.status = 'pending') AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.id = $1",
    )
    .bind(&id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(workspace_dto_from_row(&row)))
}

pub async fn get_pilot_workspace_detail(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<PilotWorkspaceDetailResponse>> {
    let row = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                (SELECT COUNT(*) FROM pilot_agents a
                 WHERE a.pilot_workspace_id = pw.id AND a.status = 'working') AS active_agent_count,
                (SELECT COUNT(*) FROM pilot_permissions perm
                 WHERE perm.pilot_workspace_id = pw.id AND perm.status = 'pending') AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.id = $1 AND pw.archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace = workspace_dto_from_row(&row);
    let (_user_id, _) =
        require_workspace_non_guest(&state, &headers, workspace.workspace_id).await?;

    let agent_rows = sqlx::query(
        "SELECT * FROM pilot_agents WHERE pilot_workspace_id = $1 ORDER BY started_at ASC",
    )
    .bind(&pilot_ws_id)
    .fetch_all(&state.db)
    .await?;
    let agents: Vec<PilotAgentDto> = agent_rows
        .iter()
        .map(|r| PilotAgentDto {
            id: r.get("id"),
            pilot_workspace_id: r.get("pilot_workspace_id"),
            provider: r.get("provider"),
            model: r.get("model"),
            agent_mode: r.get("agent_mode"),
            status: r.get("status"),
            title: r.get("title"),
            context_used_pct: r.get("context_used_pct"),
            worked_secs: r.get::<i64, _>("worked_secs").max(0) as u64,
            started_at: r.get("started_at"),
            updated_at: r.get("updated_at"),
        })
        .collect();

    let ev_rows = sqlx::query(
        "SELECT * FROM pilot_timeline_events
         WHERE pilot_workspace_id = $1
         ORDER BY seq ASC
         LIMIT 200",
    )
    .bind(&pilot_ws_id)
    .fetch_all(&state.db)
    .await?;
    let timeline: Vec<PilotTimelineItemDto> = ev_rows
        .iter()
        .map(|r| PilotTimelineItemDto {
            id: r.get("id"),
            pilot_workspace_id: r.get("pilot_workspace_id"),
            agent_id: r.get("agent_id"),
            seq: r.get("seq"),
            kind: r.get("kind"),
            role_label: r.get("role_label"),
            content: r.get("content"),
            tool_name: r.get("tool_name"),
            tool_command: r.get("tool_command"),
            tool_status: r.get("tool_status"),
            tool_duration_ms: r
                .get::<Option<i64>, _>("tool_duration_ms")
                .map(|v| v.max(0) as u64),
            permission_id: r.get("permission_id"),
            file_path: r.get("file_path"),
            line_number: r
                .get::<Option<i32>, _>("line_number")
                .map(|v| v.max(0) as u32),
            created_at: r.get("created_at"),
        })
        .collect();

    let perm_rows = sqlx::query(
        "SELECT * FROM pilot_permissions
         WHERE pilot_workspace_id = $1
         ORDER BY created_at DESC
         LIMIT 50",
    )
    .bind(&pilot_ws_id)
    .fetch_all(&state.db)
    .await?;
    let permissions: Vec<PilotPermissionRequestDto> = perm_rows
        .iter()
        .map(|r| PilotPermissionRequestDto {
            id: r.get("id"),
            pilot_workspace_id: r.get("pilot_workspace_id"),
            agent_id: r.get("agent_id"),
            tool_name: r.get("tool_name"),
            command_preview: r.get("command_preview"),
            command_sha256: r.get("command_sha256"),
            cwd: r.get("cwd"),
            risk_level: r.get("risk_level"),
            status: r.get("status"),
            nonce: r.get("nonce"),
            expires_at: r.get("expires_at"),
            created_at: r.get("created_at"),
            resolved_at: r.get("resolved_at"),
            resolved_by_device: r.get("resolved_by_device"),
        })
        .collect();

    let live_snap = state
        .memory
        .pilot_relay
        .get_workspace_snapshot(&pilot_ws_id);

    Ok(Json(PilotWorkspaceDetailResponse {
        workspace,
        agents,
        timeline,
        permissions,
        diff_files: live_snap.diff_files,
        files: live_snap.files,
        terminal_tail: live_snap.terminal_tail,
    }))
}

pub async fn update_pilot_workspace(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdatePilotWorkspaceRequest>,
) -> ApiResult<Json<PilotWorkspaceDto>> {
    let ws_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    let clean_title = req.title.as_deref().map(|t| truncate_clean(t, 160));
    let clean_status = req.status.as_deref().filter(|s| {
        matches!(
            *s,
            "working" | "needs_input" | "review" | "idle" | "done" | "archived"
        )
    });

    sqlx::query(
        "UPDATE pilot_workspaces
         SET title = COALESCE($2, title),
             status = COALESCE($3, status),
             pinned = COALESCE($4, pinned),
             unread = COALESCE($5, unread),
             provider = COALESCE($6, provider),
             model = COALESCE($7, model),
             agent_mode = COALESCE($8, agent_mode),
             additions = COALESCE($9, additions),
             deletions = COALESCE($10, deletions),
             updated_at = now()
         WHERE id = $1",
    )
    .bind(&pilot_ws_id)
    .bind(&clean_title)
    .bind(clean_status)
    .bind(req.pinned)
    .bind(req.unread)
    .bind(&req.provider)
    .bind(&req.model)
    .bind(&req.agent_mode)
    .bind(req.additions.map(|v| v as i32))
    .bind(req.deletions.map(|v| v as i32))
    .execute(&state.db)
    .await?;

    let row = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                (SELECT COUNT(*) FROM pilot_agents a
                 WHERE a.pilot_workspace_id = pw.id AND a.status = 'working') AS active_agent_count,
                (SELECT COUNT(*) FROM pilot_permissions perm
                 WHERE perm.pilot_workspace_id = pw.id AND perm.status = 'pending') AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.id = $1",
    )
    .bind(&pilot_ws_id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(workspace_dto_from_row(&row)))
}

pub async fn archive_pilot_workspace(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let info: Option<(Uuid, Option<String>, String)> = sqlx::query_as(
        "SELECT workspace_id, host_id, isolation_mode FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id, isolation_mode)) = info else {
        return Err(ApiError::NotFound);
    };

    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    sqlx::query(
        "UPDATE pilot_workspaces
         SET archived_at = now(), status = 'archived', updated_at = now()
         WHERE id = $1",
    )
    .bind(&pilot_ws_id)
    .execute(&state.db)
    .await?;

    state
        .memory
        .pilot_relay
        .remove_workspace_snapshot(&pilot_ws_id);
    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id,
                seq: 0,
                kind: "workspace_archive".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({ "teardown_worktree": isolation_mode == "worktree" })),
                ts: Utc::now(),
            },
        );
    }

    Ok(StatusCode::NO_CONTENT)
}

pub async fn create_pilot_agent(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<CreatePilotAgentRequest>,
) -> ApiResult<Json<PilotAgentDto>> {
    let info: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT workspace_id, host_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id)) = info else {
        return Err(ApiError::NotFound);
    };
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    let provider = req
        .provider
        .as_deref()
        .map(|s| truncate_clean(s, 32))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "claude".to_string());
    let model = req
        .model
        .as_deref()
        .map(|s| truncate_clean(s, 64))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            if provider == "codex" {
                "gpt-5.4".to_string()
            } else if provider == "claude" {
                "claude-opus-4-6".to_string()
            } else {
                "default".to_string()
            }
        });
    let agent_mode = req
        .agent_mode
        .as_deref()
        .map(|s| truncate_clean(s, 32))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "plan".to_string());
    let title = req
        .title
        .as_deref()
        .map(|s| truncate_clean(s, 64))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| provider.clone());

    let agent_id = generate_prefixed_id("pagent", &provider);
    let row = sqlx::query(
        "INSERT INTO pilot_agents
         (id, pilot_workspace_id, workspace_id, provider, model, agent_mode, status, title)
         VALUES ($1, $2, $3, $4, $5, $6, 'idle', $7)
         RETURNING *",
    )
    .bind(&agent_id)
    .bind(&pilot_ws_id)
    .bind(ws_id)
    .bind(&provider)
    .bind(&model)
    .bind(&agent_mode)
    .bind(&title)
    .fetch_one(&state.db)
    .await?;

    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id.clone(),
                seq: 0,
                kind: "agent_create".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({
                    "agent_id": agent_id,
                    "provider": provider,
                    "model": model,
                    "thinking_option_id": req.thinking_option_id,
                    "agent_mode": agent_mode,
                })),
                ts: Utc::now(),
            },
        );
    }

    Ok(Json(PilotAgentDto {
        id: row.get("id"),
        pilot_workspace_id: row.get("pilot_workspace_id"),
        provider: row.get("provider"),
        model: row.get("model"),
        agent_mode: row.get("agent_mode"),
        status: row.get("status"),
        title: row.get("title"),
        context_used_pct: row.get("context_used_pct"),
        worked_secs: row.get::<i64, _>("worked_secs").max(0) as u64,
        started_at: row.get("started_at"),
        updated_at: row.get("updated_at"),
    }))
}

pub async fn cancel_pilot_turn(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let info: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT workspace_id, host_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id)) = info else {
        return Err(ApiError::NotFound);
    };
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    sqlx::query("UPDATE pilot_workspaces SET status = 'idle', updated_at = now() WHERE id = $1")
        .bind(&pilot_ws_id)
        .execute(&state.db)
        .await?;
    sqlx::query(
        "UPDATE pilot_agents SET status = 'idle', updated_at = now() WHERE pilot_workspace_id = $1",
    )
    .bind(&pilot_ws_id)
    .execute(&state.db)
    .await?;
    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id,
                seq: 0,
                kind: "cancel_turn".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({})),
                ts: Utc::now(),
            },
        );
    }
    Ok(StatusCode::NO_CONTENT)
}

pub async fn send_pilot_prompt(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<SendPilotPromptRequest>,
) -> ApiResult<Json<PilotTimelineItemDto>> {
    let info: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT workspace_id, host_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id)) = info else {
        return Err(ApiError::NotFound);
    };

    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    let prompt = req.prompt.trim();
    if prompt.is_empty() {
        return Err(ApiError::bad_request(
            "pilot_prompt_empty",
            "Prompt text cannot be empty",
        ));
    }

    let kind = if req.steer_file_path.is_some() {
        "steer"
    } else {
        "user"
    };
    let ev_id = generate_prefixed_id("pev", kind);
    let row = sqlx::query(
        "INSERT INTO pilot_timeline_events
         (id, pilot_workspace_id, workspace_id, agent_id, kind, role_label, content, file_path, line_number)
         VALUES ($1, $2, $3, $4, $5, 'User', $6, $7, $8)
         RETURNING *",
    )
    .bind(&ev_id)
    .bind(&pilot_ws_id)
    .bind(ws_id)
    .bind(&req.agent_id)
    .bind(kind)
    .bind(prompt)
    .bind(&req.steer_file_path)
    .bind(req.steer_line.map(|n| n as i32))
    .fetch_one(&state.db)
    .await?;

    sqlx::query("UPDATE pilot_workspaces SET status = 'working', updated_at = now() WHERE id = $1")
        .bind(&pilot_ws_id)
        .execute(&state.db)
        .await?;

    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id.clone(),
                seq: row.get("seq"),
                kind: "prompt".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({
                    "agent_id": req.agent_id,
                    "provider": req.provider,
                    "model": req.model,
                    "thinking_option_id": req.thinking_option_id,
                    "agent_mode": req.agent_mode,
                    "prompt": prompt,
                    "steer_file_path": req.steer_file_path,
                    "steer_line": req.steer_line,
                })),
                ts: Utc::now(),
            },
        );
    }

    Ok(Json(PilotTimelineItemDto {
        id: row.get("id"),
        pilot_workspace_id: row.get("pilot_workspace_id"),
        agent_id: row.get("agent_id"),
        seq: row.get("seq"),
        kind: row.get("kind"),
        role_label: row.get("role_label"),
        content: row.get("content"),
        tool_name: row.get("tool_name"),
        tool_command: row.get("tool_command"),
        tool_status: row.get("tool_status"),
        tool_duration_ms: None,
        permission_id: row.get("permission_id"),
        file_path: row.get("file_path"),
        line_number: row
            .get::<Option<i32>, _>("line_number")
            .map(|n| n.max(0) as u32),
        created_at: row.get("created_at"),
    }))
}

pub async fn resolve_pilot_permission(
    State(state): St,
    Path(perm_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<ResolvePilotPermissionRequest>,
) -> ApiResult<Json<PilotPermissionRequestDto>> {
    if !matches!(req.decision.as_str(), "allow" | "allow_session" | "deny") {
        return Err(ApiError::bad_request(
            "invalid_permission_decision",
            "Decision must be allow, allow_session, or deny",
        ));
    }

    let existing = sqlx::query(
        "SELECT p.*, pw.host_id
         FROM pilot_permissions p
         JOIN pilot_workspaces pw ON pw.id = p.pilot_workspace_id
         WHERE p.id = $1",
    )
    .bind(&perm_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let ws_id: Uuid = existing.get("workspace_id");
    let pilot_ws_id: String = existing.get("pilot_workspace_id");
    let host_id: Option<String> = existing.get("host_id");
    let current_status: String = existing.get("status");
    let expires_at: DateTime<Utc> = existing.get("expires_at");

    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    if current_status != "pending" {
        return Err(ApiError::bad_request(
            "permission_already_resolved",
            "This permission request has already been resolved",
        ));
    }
    if Utc::now() > expires_at {
        sqlx::query("UPDATE pilot_permissions SET status = 'expired' WHERE id = $1")
            .bind(&perm_id)
            .execute(&state.db)
            .await?;
        return Err(ApiError::bad_request(
            "permission_expired",
            "This permission request has expired",
        ));
    }

    let next_status = if req.decision == "deny" {
        "denied"
    } else {
        "approved"
    };
    let signed_json = req
        .signed_approval
        .as_ref()
        .and_then(|s| serde_json::to_value(s).ok());
    let device_id = req
        .signed_approval
        .as_ref()
        .map(|s| s.signer_device_id.clone());

    let updated = sqlx::query(
        "UPDATE pilot_permissions
         SET status = $2,
             signed_approval_json = $3,
             resolved_by = $4,
             resolved_by_device = $5,
             resolved_at = now()
         WHERE id = $1
         RETURNING *",
    )
    .bind(&perm_id)
    .bind(next_status)
    .bind(&signed_json)
    .bind(user_id)
    .bind(&device_id)
    .fetch_one(&state.db)
    .await?;

    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id,
                seq: 0,
                kind: "permission_resolve".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: device_id.clone(),
                control: Some(json!({
                    "permission_id": perm_id,
                    "decision": req.decision,
                    "signed_approval": req.signed_approval,
                })),
                ts: Utc::now(),
            },
        );
    }

    Ok(Json(PilotPermissionRequestDto {
        id: updated.get("id"),
        pilot_workspace_id: updated.get("pilot_workspace_id"),
        agent_id: updated.get("agent_id"),
        tool_name: updated.get("tool_name"),
        command_preview: updated.get("command_preview"),
        command_sha256: updated.get("command_sha256"),
        cwd: updated.get("cwd"),
        risk_level: updated.get("risk_level"),
        status: updated.get("status"),
        nonce: updated.get("nonce"),
        expires_at: updated.get("expires_at"),
        created_at: updated.get("created_at"),
        resolved_at: updated.get("resolved_at"),
        resolved_by_device: updated.get("resolved_by_device"),
    }))
}

pub async fn send_pilot_terminal_input(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<PilotTerminalInputRequest>,
) -> ApiResult<StatusCode> {
    let info: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT workspace_id, host_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id)) = info else {
        return Err(ApiError::NotFound);
    };
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    if let Some(hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            &hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id,
                seq: 0,
                kind: "terminal_in".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({
                    "data": req.data,
                    "cols": req.cols,
                    "rows": req.rows,
                })),
                ts: Utc::now(),
            },
        );
    }
    Ok(StatusCode::ACCEPTED)
}

pub async fn update_pilot_attention(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<PilotAttentionStateDto>,
) -> ApiResult<StatusCode> {
    let ws_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    state
        .memory
        .pilot_relay
        .set_client_focus(&pilot_ws_id, user_id, &req.client_id, req.focused);
    Ok(StatusCode::NO_CONTENT)
}

pub async fn register_pilot_device_key(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<RegisterPilotDeviceKeyRequest>,
) -> ApiResult<Json<PilotDeviceKeyDto>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    let label = truncate_clean(&req.device_label, 80);
    if label.is_empty() || req.ed25519_pubkey_b64.trim().is_empty() {
        return Err(ApiError::bad_request(
            "pilot_device_key_invalid",
            "Device label and Ed25519 public key are required",
        ));
    }
    let ed_pub = req.ed25519_pubkey_b64.trim();
    let x_pub = req
        .x25519_pubkey_b64
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    // Deduplicate per `(user_id, workspace_id, ed25519_pubkey_b64)` so restarts/re-logins
    // update the existing active device record instead of creating duplicate E2EE fan-out rows.
    let existing = sqlx::query(
        "SELECT id FROM pilot_device_keys
         WHERE user_id = $1 AND workspace_id = $2
           AND ed25519_pubkey_b64 = $3 AND revoked_at IS NULL
         ORDER BY created_at ASC
         LIMIT 1",
    )
    .bind(user_id)
    .bind(workspace_id)
    .bind(ed_pub)
    .fetch_optional(&state.db)
    .await?;

    let row = if let Some(found) = existing {
        let existing_id: String = found.get("id");
        sqlx::query(
            "UPDATE pilot_device_keys
             SET device_label = $2,
                 x25519_pubkey_b64 = COALESCE($3, x25519_pubkey_b64)
             WHERE id = $1
             RETURNING *",
        )
        .bind(&existing_id)
        .bind(&label)
        .bind(x_pub)
        .fetch_one(&state.db)
        .await?
    } else {
        let id = generate_prefixed_id("pdev", &label);
        sqlx::query(
            "INSERT INTO pilot_device_keys
             (id, user_id, workspace_id, device_label, ed25519_pubkey_b64, x25519_pubkey_b64)
             VALUES ($1, $2, $3, $4, $5, $6)
             RETURNING *",
        )
        .bind(&id)
        .bind(user_id)
        .bind(workspace_id)
        .bind(&label)
        .bind(ed_pub)
        .bind(x_pub)
        .fetch_one(&state.db)
        .await?
    };

    let dto = PilotDeviceKeyDto {
        id: row.get("id"),
        user_id: row.get("user_id"),
        device_label: row.get("device_label"),
        ed25519_pubkey_b64: row.get("ed25519_pubkey_b64"),
        x25519_pubkey_b64: row.get("x25519_pubkey_b64"),
        created_at: row.get("created_at"),
    };

    // Push newly registered device public key to all online runners in this workspace
    let host_ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM pilot_hosts WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    let sync_env = PilotRelayEnvelopeDto {
        pilot_workspace_id: "*".to_string(),
        seq: 0,
        kind: "device_keys_sync".to_string(),
        ciphertext_b64: None,
        nonce_b64: None,
        sender_device_id: None,
        control: Some(json!({
            "keys": [{
                "device_id": dto.id,
                "ed25519_pubkey_b64": dto.ed25519_pubkey_b64,
                "x25519_pubkey_b64": dto.x25519_pubkey_b64,
            }]
        })),
        ts: Utc::now(),
    };
    for hid in host_ids {
        state
            .memory
            .pilot_relay
            .send_to_runner(&hid, sync_env.clone());
    }

    Ok(Json(dto))
}

pub async fn share_pilot_card_to_channel(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<SharePilotCardRequest>,
) -> ApiResult<Json<MessageDto>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    crate::api::enforce_message_rate(&state, user_id, req.channel_id).await?;

    let ch_ws: Option<Uuid> = sqlx::query_scalar(
        "SELECT c.workspace_id
         FROM channels c
         JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
         WHERE c.id = $1",
    )
    .bind(req.channel_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?;
    if ch_ws != Some(workspace_id) {
        return Err(ApiError::NotChannelMember);
    }

    let row = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                0::bigint AS active_agent_count,
                0::bigint AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.id = $1 AND pw.workspace_id = $2 AND pw.archived_at IS NULL",
    )
    .bind(&req.pilot_workspace_id)
    .bind(workspace_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let pws = workspace_dto_from_row(&row);
    let card_kind = match req.card_kind.as_deref() {
        Some("diff" | "pr" | "approval") => req.card_kind.as_deref().unwrap().to_string(),
        _ => "summary".to_string(),
    };
    let clean_summary = scrub_secrets_for_channel_card(&format!(
        "{} · {} · +{} -{} · {}",
        pws.provider, pws.branch, pws.additions, pws.deletions, pws.host_name
    ));
    let card = PilotCardDto {
        redacted: false,
        pilot_workspace_id: Some(pws.id.clone()),
        project_name: pws.project_name.clone(),
        branch: Some(pws.branch.clone()),
        host_name: (!pws.host_name.is_empty()).then_some(pws.host_name.clone()),
        card_kind,
        status: pws.status.clone(),
        title: scrub_secrets_for_channel_card(&pws.title),
        badge: Some(pws.status.to_uppercase()),
        summary: clean_summary,
        provider: Some(pws.provider.clone()),
        pr_number: pws.pr_number,
        additions: Some(pws.additions),
        deletions: Some(pws.deletions),
        generated_at: Some(Utc::now()),
    };

    let note_text = req
        .note
        .as_deref()
        .map(|s| scrub_secrets_for_channel_card(&truncate_clean(s, 500)))
        .unwrap_or_default();
    let mut body = normalize_body_full_with_limits_and_card(&note_text, &[], None, true, 4000, 10)?;
    attach_pilot_card(&mut body, &card);

    let created = crate::messages::create_message_detailed(
        &state.db,
        req.channel_id,
        user_id,
        Uuid::new_v4(),
        body,
        None,
    )
    .await?;

    // WS projection automatically redacts `pilot_card` for external Guests (Zero-Peek).
    crate::api::broadcast_server_message(&state, &created).await;
    Ok(Json(created.message))
}

// ---------------------------------------------------------------------------
// Outbound Runner Heartbeat & Blind E2EE WebSocket Relay
// ---------------------------------------------------------------------------

pub async fn runner_heartbeat(
    State(state): St,
    headers: HeaderMap,
    Json(req): Json<PilotHostHeartbeatRequest>,
) -> ApiResult<Json<PilotHostHeartbeatResponse>> {
    let (host_id, _ws_id) = authenticate_runner_token(&state, &headers).await?;
    let harnesses_json = serde_json::to_value(&req.harnesses).unwrap_or_else(|_| json!([]));
    let runner_version = truncate_clean(&req.runner_version, 40);
    let os_name = req.os_name.as_deref().map(|s| truncate_clean(s, 40));
    let arch = req.arch.as_deref().map(|s| truncate_clean(s, 24));
    let transport_kind = req
        .transport_kind
        .as_deref()
        .filter(|s| matches!(*s, "uds_local" | "ws_relay"))
        .unwrap_or("ws_relay");
    let uds_path = req.uds_path.as_deref().map(|s| truncate_clean(s, 240));
    let runner_x25519 = req
        .runner_x25519_pubkey_b64
        .as_deref()
        .map(|s| truncate_clean(s, 128))
        .filter(|s| !s.is_empty());

    sqlx::query(
        "UPDATE pilot_hosts
         SET status = 'online',
             runner_version = CASE WHEN $2 <> '' THEN $2 ELSE runner_version END,
             os_name = COALESCE($3, os_name),
             arch = COALESCE($4, arch),
             transport_kind = $5,
             latency_ms = COALESCE($6, latency_ms),
             uds_path = COALESCE($7, uds_path),
             runner_x25519_pubkey_b64 = COALESCE($8, runner_x25519_pubkey_b64),
             active_workspaces = $9,
             harnesses_json = $10,
             last_seen_at = now(),
             updated_at = now()
         WHERE id = $1",
    )
    .bind(&host_id)
    .bind(&runner_version)
    .bind(&os_name)
    .bind(&arch)
    .bind(transport_kind)
    .bind(req.latency_ms)
    .bind(&uds_path)
    .bind(&runner_x25519)
    .bind(req.active_workspaces as i32)
    .bind(&harnesses_json)
    .execute(&state.db)
    .await?;

    Ok(Json(PilotHostHeartbeatResponse {
        ok: true,
        host_id,
        server_time: Utc::now(),
        next_interval_secs: 15,
    }))
}

pub async fn runner_ws_upgrade(
    State(state): St,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    let (host_id, ws_id) = authenticate_runner_token(&state, &headers).await?;
    Ok(ws.on_upgrade(move |socket| handle_runner_ws(state, host_id, ws_id, socket)))
}

async fn ingest_runner_envelope(state: &AppState, ws_id: Uuid, env: &PilotRelayEnvelopeDto) {
    let Some(ctrl) = env.control.as_ref() else {
        return;
    };
    let pws_id = &env.pilot_workspace_id;
    match env.kind.as_str() {
        "workspace_ready" => {
            if let Some(wt_path) = ctrl.get("worktree_path").and_then(|v| v.as_str()) {
                let real_branch = ctrl
                    .get("branch")
                    .and_then(|v| v.as_str())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let _ = sqlx::query(
                    "UPDATE pilot_workspaces
                     SET worktree_path = $2,
                         branch = COALESCE($4, branch),
                         updated_at = now()
                     WHERE id = $1 AND workspace_id = $3",
                )
                .bind(pws_id)
                .bind(wt_path)
                .bind(ws_id)
                .bind(real_branch)
                .execute(&state.db)
                .await;
            }
        }
        "assistant_delta" | "assistant_message" => {
            let content = ctrl
                .get("content")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .trim();
            if !content.is_empty() {
                let ev_id = generate_prefixed_id("pev", "asst");
                let agent_id = ctrl.get("agent_id").and_then(|v| v.as_str());
                let role_label = ctrl
                    .get("role_label")
                    .and_then(|v| v.as_str())
                    .unwrap_or("Agent");
                let _ = sqlx::query(
                    "INSERT INTO pilot_timeline_events
                     (id, pilot_workspace_id, workspace_id, agent_id, kind, role_label, content)
                     VALUES ($1, $2, $3, $4, 'assistant', $5, $6)",
                )
                .bind(&ev_id)
                .bind(pws_id)
                .bind(ws_id)
                .bind(agent_id)
                .bind(role_label)
                .bind(content)
                .execute(&state.db)
                .await;
            }
        }
        "tool_trace" => {
            let ev_id = generate_prefixed_id("pev", "tool");
            let agent_id = ctrl.get("agent_id").and_then(|v| v.as_str());
            let tool_name = ctrl.get("tool_name").and_then(|v| v.as_str());
            let tool_command = ctrl.get("tool_command").and_then(|v| v.as_str());
            let tool_status = ctrl.get("tool_status").and_then(|v| v.as_str());
            let tool_duration_ms = ctrl
                .get("tool_duration_ms")
                .and_then(|v| v.as_u64())
                .map(|n| n as i64);
            let _ = sqlx::query(
                "INSERT INTO pilot_timeline_events
                 (id, pilot_workspace_id, workspace_id, agent_id, kind, content, tool_name, tool_command, tool_status, tool_duration_ms)
                 VALUES ($1, $2, $3, $4, 'tool_trace', '', $5, $6, $7, $8)",
            )
            .bind(&ev_id)
            .bind(pws_id)
            .bind(ws_id)
            .bind(agent_id)
            .bind(tool_name)
            .bind(tool_command)
            .bind(tool_status)
            .bind(tool_duration_ms)
            .execute(&state.db)
            .await;
        }
        "permission_request" => {
            let perm_id = ctrl
                .get("id")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| generate_prefixed_id("pperm", "cmd"));
            let agent_id = ctrl.get("agent_id").and_then(|v| v.as_str());
            let tool_name = ctrl
                .get("tool_name")
                .and_then(|v| v.as_str())
                .unwrap_or("Shell");
            let cmd = ctrl
                .get("command_preview")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let cmd_sha = ctrl
                .get("command_sha256")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| sha256_hex(cmd));
            let cwd = ctrl.get("cwd").and_then(|v| v.as_str()).unwrap_or("");
            let nonce = ctrl
                .get("nonce")
                .and_then(|v| v.as_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| format!("nonce-{}", Uuid::new_v4().simple()));
            let expires_at = ctrl
                .get("expires_at")
                .and_then(|v| v.as_str())
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|d| d.with_timezone(&Utc))
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(10));

            let _ = sqlx::query(
                "INSERT INTO pilot_permissions
                 (id, pilot_workspace_id, workspace_id, agent_id, tool_name, command_preview,
                  command_sha256, cwd, risk_level, status, nonce, expires_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'high', 'pending', $9, $10)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(&perm_id)
            .bind(pws_id)
            .bind(ws_id)
            .bind(agent_id)
            .bind(tool_name)
            .bind(cmd)
            .bind(&cmd_sha)
            .bind(cwd)
            .bind(&nonce)
            .bind(expires_at)
            .execute(&state.db)
            .await;

            let _ = sqlx::query(
                "UPDATE pilot_workspaces SET status = 'needs_input', unread = TRUE, updated_at = now()
                 WHERE id = $1 AND workspace_id = $2",
            )
            .bind(pws_id)
            .bind(ws_id)
            .execute(&state.db)
            .await;

            // Paseo-style attention-aware push delivery: enqueue real APNs/FCM/WebPush alert via
            // `push_message_intents` -> `push_outbox` ONLY if creator is NOT actively focused.
            let creator_info: Option<(Uuid, String)> = sqlx::query_as(
                "SELECT created_by, title FROM pilot_workspaces WHERE id = $1 AND workspace_id = $2",
            )
            .bind(pws_id)
            .bind(ws_id)
            .fetch_optional(&state.db)
            .await
            .ok()
            .flatten();
            if let Some((uid, ws_title)) = creator_info
                && state.memory.pilot_relay.should_push_attention(pws_id, uid)
            {
                let scrubbed_cmd = scrub_secrets_for_channel_card(cmd);
                let alert_text = format!(
                    "Pilot approval needed ({ws_title}): {tool_name} — {}",
                    truncate_clean(&scrubbed_cmd, 120)
                );
                let target_ch: Option<Uuid> = sqlx::query_scalar(
                    "SELECT c.id FROM channels c
                     JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
                     WHERE c.workspace_id = $1 AND c.archived_at IS NULL
                     ORDER BY (c.kind = 'dm') DESC, c.is_default DESC, c.created_at ASC
                     LIMIT 1",
                )
                .bind(ws_id)
                .bind(uid)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();

                if let Some(ch_id) = target_ch
                    && let Ok(mut tx) = state.db.begin().await
                {
                    let body = json!({
                        "text": alert_text,
                        "sender_name": "OarChat Pilot",
                        "only_visible_to_user_id": uid.to_string(),
                        "pilot_card": PilotCardDto {
                            redacted: false,
                            pilot_workspace_id: Some(pws_id.to_string()),
                            project_name: None,
                            branch: None,
                            host_name: None,
                            card_kind: "approval".to_string(),
                            status: "needs_input".to_string(),
                            title: truncate_clean(&ws_title, 120),
                            badge: Some("needs_input".to_string()),
                            summary: truncate_clean(&scrubbed_cmd, 180),
                            provider: None,
                            additions: Some(0),
                            deletions: Some(0),
                            pr_number: None,
                            generated_at: Some(Utc::now()),
                        }
                    });
                    if body.is_object()
                        && let Ok(outcome) =
                            crate::messages::create_integration_message_detailed_in_tx(
                                &mut tx,
                                ch_id,
                                uid,
                                None,
                                Uuid::new_v4(),
                                body,
                                true,
                            )
                            .await
                        && tx.commit().await.is_ok()
                    {
                        let _ = crate::push::enqueue_message_pushes(state, &outcome.message).await;
                    }
                }
                state.push_wakeup.notify_one();
            }
        }
        "refs_snapshot" => {
            let resp: oarchat_protocol::PilotProjectRefsResponse =
                serde_json::from_value(ctrl.clone()).unwrap_or_else(|_| {
                    let branches: Vec<String> = ctrl
                        .get("branches")
                        .and_then(|v| serde_json::from_value(v.clone()).ok())
                        .unwrap_or_default();
                    oarchat_protocol::PilotProjectRefsResponse {
                        branches,
                        ..Default::default()
                    }
                });
            state.memory.pilot_relay.resolve_refs_waiters(pws_id, resp);
        }
        "worktrees_snapshot" => {
            if let Ok(resp) = serde_json::from_value::<
                oarchat_protocol::PilotProjectWorktreesResponse,
            >(ctrl.clone())
            {
                state
                    .memory
                    .pilot_relay
                    .resolve_worktrees_waiters(pws_id, resp);
            }
        }
        "status" => {
            if let Some(st) = ctrl.get("status").and_then(|v| v.as_str()) {
                let normalized = match st {
                    "working" | "needs_input" | "review" | "idle" | "done" => st,
                    _ => "idle",
                };
                let _ = sqlx::query(
                    "UPDATE pilot_workspaces SET status = $2, updated_at = now()
                     WHERE id = $1 AND workspace_id = $3",
                )
                .bind(pws_id)
                .bind(normalized)
                .bind(ws_id)
                .execute(&state.db)
                .await;
                if let Some(aid) = ctrl.get("agent_id").and_then(|v| v.as_str()) {
                    let worked = ctrl.get("worked_secs").and_then(|v| v.as_u64());
                    let _ = sqlx::query(
                        "UPDATE pilot_agents
                         SET status = $2,
                             worked_secs = COALESCE($3, worked_secs),
                             updated_at = now()
                         WHERE id = $1",
                    )
                    .bind(aid)
                    .bind(normalized)
                    .bind(worked.map(|s| s as i64))
                    .execute(&state.db)
                    .await;
                }
            }
        }
        "diff_counts" => {
            let adds = ctrl.get("additions").and_then(|v| v.as_u64()).unwrap_or(0) as i32;
            let dels = ctrl.get("deletions").and_then(|v| v.as_u64()).unwrap_or(0) as i32;
            let _ = sqlx::query(
                "UPDATE pilot_workspaces SET additions = $2, deletions = $3, updated_at = now()
                 WHERE id = $1 AND workspace_id = $4",
            )
            .bind(pws_id)
            .bind(adds)
            .bind(dels)
            .bind(ws_id)
            .execute(&state.db)
            .await;
        }
        "diff_snapshot" => {
            let adds = ctrl.get("additions").and_then(|v| v.as_u64()).unwrap_or(0) as i32;
            let dels = ctrl.get("deletions").and_then(|v| v.as_u64()).unwrap_or(0) as i32;
            let diff_files: Vec<PilotDiffFileDto> = ctrl
                .get("diff_files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let files: Vec<PilotFileEntryDto> = ctrl
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            state
                .memory
                .pilot_relay
                .update_diff_snapshot(pws_id, diff_files, files);
            let _ = sqlx::query(
                "UPDATE pilot_workspaces SET additions = $2, deletions = $3, updated_at = now()
                 WHERE id = $1 AND workspace_id = $4",
            )
            .bind(pws_id)
            .bind(adds)
            .bind(dels)
            .bind(ws_id)
            .execute(&state.db)
            .await;
        }
        "terminal_out" => {
            let stream = ctrl
                .get("stream")
                .and_then(|v| v.as_str())
                .unwrap_or("stdout")
                .to_string();
            let data = ctrl
                .get("data")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if !data.is_empty() {
                state.memory.pilot_relay.push_terminal_output(
                    pws_id,
                    PilotTerminalOutputDto {
                        stream,
                        data,
                        ts: env.ts,
                    },
                );
            }
        }
        _ => {}
    }
}

async fn handle_runner_ws(state: AppState, host_id: String, ws_id: Uuid, socket: WebSocket) {
    let mut rx = state.memory.pilot_relay.register_runner(&host_id);
    let _ = sqlx::query(
        "UPDATE pilot_hosts SET status = 'online', last_seen_at = now(), updated_at = now() WHERE id = $1",
    )
    .bind(&host_id)
    .execute(&state.db)
    .await;

    let (mut sink, mut stream) = socket.split();

    // Immediately sync all registered Ed25519 + X25519 device keys to this runner's PermissionGate
    let dev_keys: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT id, ed25519_pubkey_b64, x25519_pubkey_b64
         FROM pilot_device_keys
         WHERE workspace_id = $1 AND revoked_at IS NULL",
    )
    .bind(ws_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();
    if !dev_keys.is_empty() {
        let sync_env = PilotRelayEnvelopeDto {
            pilot_workspace_id: "*".to_string(),
            seq: 0,
            kind: "device_keys_sync".to_string(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: None,
            control: Some(json!({
                "keys": dev_keys.into_iter().map(|(id, pk, xpk)| json!({
                    "device_id": id,
                    "ed25519_pubkey_b64": pk,
                    "x25519_pubkey_b64": xpk,
                })).collect::<Vec<_>>()
            })),
            ts: Utc::now(),
        };
        if let Ok(text) = serde_json::to_string(&sync_env) {
            let _ = sink.send(WsMessage::Text(text.into())).await;
        }
    }

    loop {
        tokio::select! {
            outbound = rx.recv() => {
                match outbound {
                    Ok(env) => {
                        if let Ok(text) = serde_json::to_string(&env)
                            && sink.send(WsMessage::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            inbound = stream.next() => {
                match inbound {
                    Some(Ok(WsMessage::Text(text))) => {
                        if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&text) {
                            ingest_runner_envelope(&state, ws_id, &env).await;
                            if env.kind == "e2ee_frame" {
                                state.memory.pilot_relay.record_e2ee_frame(env.clone());
                            }
                            // Blind forward to any Desktop/Mobile clients watching this workspace.
                            state.memory.pilot_relay.broadcast_to_workspace_clients(env);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }

    drop(rx);
    state.memory.pilot_relay.unregister_runner(&host_id);
}

pub fn render_runner_install_script(server_base: &str) -> String {
    let clean_server = server_base.trim().trim_end_matches('/').replace('\'', "");
    format!(
        r#"#!/bin/sh
set -eu

DEFAULT_SERVER='{clean_server}'
SERVER="${{OARCHAT_SERVER:-$DEFAULT_SERVER}}"
TOKEN="${{OARCHAT_RUNNER_TOKEN:-}}"
HOST_NAME="${{OARCHAT_RUNNER_HOST_NAME:-$(hostname 2>/dev/null || echo oarchat-host)}}"
CONFIG_DIR="${{OARCHAT_RUNNER_CONFIG_DIR:-${{HOME:-/tmp}}/.oarchat}}"
TOKEN_FILE="$CONFIG_DIR/runner.token"
ENV_FILE="$CONFIG_DIR/runner.env"
UDS_PATH="$CONFIG_DIR/runner.sock"
WORKTREE_ROOT="${{OARCHAT_WORKTREE_ROOT:-$CONFIG_DIR/worktrees}}"
LOG_FILE="$CONFIG_DIR/runner.log"
PID_FILE="$CONFIG_DIR/runner.pid"

if [ -z "$TOKEN" ]; then
  echo "Usage: OARCHAT_RUNNER_TOKEN='ocp_live_...' curl -fsSL '$SERVER/v1/pilot/install.sh' | sh" >&2
  exit 1
fi

mkdir -p "$CONFIG_DIR" "$WORKTREE_ROOT"
umask 077
printf '%s\n' "$TOKEN" > "$TOKEN_FILE"
chmod 600 "$TOKEN_FILE"

RUNNER_BIN=""
for candidate in \
  "$(command -v oarchat-runner 2>/dev/null || true)" \
  "${{HOME:-/tmp}}/.cargo/bin/oarchat-runner" \
  "/opt/homebrew/bin/oarchat-runner" \
  "/usr/local/bin/oarchat-runner"; do
  if [ -n "$candidate" ] && [ -x "$candidate" ]; then
    RUNNER_BIN="$candidate"
    break
  fi
done

if [ -z "$RUNNER_BIN" ]; then
  echo "oarchat-runner binary not found; install via: cargo install --path crates/oarchat-runner" >&2
  exit 1
fi

# Preferred path: use built-in OS daemon manager (LaunchAgent on macOS / systemd --user on Linux / detached fallback)
if "$RUNNER_BIN" daemon install \
  --config-dir "$CONFIG_DIR" \
  --server "$SERVER" \
  --token-file "$TOKEN_FILE" \
  --host-name "$HOST_NAME" \
  --uds-path "$UDS_PATH" \
  --worktree-root "$WORKTREE_ROOT"; then
  echo ""
  "$RUNNER_BIN" daemon status || true
  exit 0
fi

# Fallback POSIX service registration if running an older binary without `daemon install`
cat > "$ENV_FILE" <<ENVEOF
OARCHAT_SERVER='$SERVER'
OARCHAT_RUNNER_TOKEN_FILE='$TOKEN_FILE'
OARCHAT_RUNNER_HOST_NAME='$HOST_NAME'
OARCHAT_RUNNER_UDS='$UDS_PATH'
OARCHAT_WORKTREE_ROOT='$WORKTREE_ROOT'
OARCHAT_RUNNER_CONFIG_DIR='$CONFIG_DIR'
ENVEOF
chmod 600 "$ENV_FILE"

OS="$(uname -s 2>/dev/null | tr '[:upper:]' '[:lower:]')"
if [ "$OS" = "darwin" ] && command -v launchctl >/dev/null 2>&1; then
  PLIST="$HOME/Library/LaunchAgents/com.oarchat.pilot-runner.plist"
  mkdir -p "$HOME/Library/LaunchAgents"
  cat > "$PLIST" <<PLISTEOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.oarchat.pilot-runner</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-lc</string>
    <string>set -a; . '$ENV_FILE'; set +a; exec '$RUNNER_BIN' --config-dir '$CONFIG_DIR'</string>
  </array>
  <key>KeepAlive</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>StandardOutPath</key>
  <string>$LOG_FILE</string>
  <key>StandardErrorPath</key>
  <string>$LOG_FILE</string>
</dict>
</plist>
PLISTEOF
  launchctl unload "$PLIST" >/dev/null 2>&1 || true
  launchctl load -w "$PLIST"
  echo "Installed macOS LaunchAgent at $PLIST"
elif [ "$OS" = "linux" ] && command -v systemctl >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
  UNIT="$HOME/.config/systemd/user/oarchat-runner.service"
  mkdir -p "$HOME/.config/systemd/user"
  cat > "$UNIT" <<UNITEOF
[Unit]
Description=OarChat Pilot Multi-Harness Runner Daemon
After=network-online.target

[Service]
Type=simple
EnvironmentFile=$ENV_FILE
ExecStart=$RUNNER_BIN --config-dir $CONFIG_DIR
Restart=always
RestartSec=3

[Install]
WantedBy=default.target
UNITEOF
  systemctl --user daemon-reload
  systemctl --user enable --now oarchat-runner.service
  echo "Installed Linux systemd --user service at $UNIT"
else
  nohup "$RUNNER_BIN" --server "$SERVER" --token-file "$TOKEN_FILE" --host-name "$HOST_NAME" --uds-path "$UDS_PATH" --config-dir "$CONFIG_DIR" >> "$LOG_FILE" 2>&1 </dev/null &
  echo "$!" > "$PID_FILE"
  echo "Started detached oarchat-runner daemon (PID $(cat "$PID_FILE")), logs: $LOG_FILE"
fi
"#
    )
}

pub async fn get_runner_install_script(State(state): St) -> Response {
    let base = state.public_api_base_url.trim_end_matches('/');
    let base = if base.is_empty() {
        state.app_base_url.trim_end_matches('/')
    } else {
        base
    };
    let script = render_runner_install_script(base);
    (
        StatusCode::OK,
        [(header::CONTENT_TYPE, "text/x-shellscript; charset=utf-8")],
        script,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pilot_runner_install_script_passes_posix_sh_syntax() {
        let script = render_runner_install_script("https://chat.example.com/");
        assert!(script.contains("DEFAULT_SERVER='https://chat.example.com'"));
        assert!(script.contains("daemon install"));
        assert!(script.contains("LaunchAgents/com.oarchat.pilot-runner.plist"));
        assert!(script.contains(".config/systemd/user/oarchat-runner.service"));
        assert!(script.contains("--token-file"));
        assert!(script.contains("chmod 600"));

        let status = std::process::Command::new("sh")
            .arg("-n")
            .stdin(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut child| {
                use std::io::Write;
                if let Some(mut stdin) = child.stdin.take() {
                    stdin.write_all(script.as_bytes())?;
                }
                child.wait()
            })
            .expect("run sh -n on pilot install.sh");
        assert!(status.success(), "pilot install.sh must pass sh -n");
    }
}

pub async fn client_ws_upgrade(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    mut headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> ApiResult<Response> {
    // Support browser WebSocket `Sec-WebSocket-Protocol: oarchat.v2, oarchat-bearer.<jwt>`
    // identically to `/v1/ws` so `wasm32` clients never pass tokens in URL query strings.
    let mut negotiated_subproto = false;
    if !headers.contains_key(axum::http::header::AUTHORIZATION)
        && let Some(raw_proto) = headers
            .get(axum::http::header::SEC_WEBSOCKET_PROTOCOL)
            .and_then(|v| v.to_str().ok())
            .map(ToString::to_string)
    {
        for part in raw_proto.split(',').map(str::trim) {
            if part == "oarchat.v2" {
                negotiated_subproto = true;
            } else if let Some(tok) = part.strip_prefix("oarchat-bearer.")
                && !tok.is_empty()
                && let Ok(hv) = axum::http::HeaderValue::from_str(&format!("Bearer {tok}"))
            {
                headers.insert(axum::http::header::AUTHORIZATION, hv);
            }
        }
    }

    let info: Option<(Uuid, Option<String>)> = sqlx::query_as(
        "SELECT workspace_id, host_id FROM pilot_workspaces WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id)) = info else {
        return Err(ApiError::NotFound);
    };
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    let ws = if negotiated_subproto {
        ws.protocols(["oarchat.v2"])
    } else {
        ws
    };
    Ok(ws.on_upgrade(move |socket| handle_client_ws(state, pilot_ws_id, host_id, user_id, socket)))
}

async fn handle_client_ws(
    state: AppState,
    pilot_ws_id: String,
    host_id: Option<String>,
    user_id: Uuid,
    socket: WebSocket,
) {
    let client_id = format!("ws-{}", Uuid::new_v4().simple());
    state
        .memory
        .pilot_relay
        .set_client_focus(&pilot_ws_id, user_id, &client_id, true);
    let mut rx = state.memory.pilot_relay.subscribe_workspace(&pilot_ws_id);
    let (mut sink, mut stream) = socket.split();

    // Replay cached opaque E2EE frames on connect so workspace switches/reloads retain encrypted stream
    for cached in state.memory.pilot_relay.replay_e2ee_frames(&pilot_ws_id) {
        if let Ok(text) = serde_json::to_string(&cached)
            && sink.send(WsMessage::Text(text.into())).await.is_err()
        {
            state
                .memory
                .pilot_relay
                .set_client_focus(&pilot_ws_id, user_id, &client_id, false);
            return;
        }
    }

    // Request fresh encrypted diff snapshot immediately when a client connects
    if let Some(ref hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id.clone(),
                seq: 0,
                kind: "diff_request".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: None,
                ts: Utc::now(),
            },
        );
    }

    loop {
        tokio::select! {
            ev = rx.recv() => {
                match ev {
                    Ok(env) => {
                        if let Ok(text) = serde_json::to_string(&env)
                            && sink.send(WsMessage::Text(text.into())).await.is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => {
                        if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&text)
                            && let Some(safe_env) =
                                crate::pilot::relay::sanitize_client_ws_envelope(&pilot_ws_id, env)
                            && let Some(ref hid) = host_id
                        {
                            state.memory.pilot_relay.send_to_runner(hid, safe_env);
                        }
                    }
                    Some(Ok(WsMessage::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                }
            }
        }
    }

    state
        .memory
        .pilot_relay
        .set_client_focus(&pilot_ws_id, user_id, &client_id, false);
}

/// Fetches real Git branches (with SHA, remote/local grouping & worktree occupancy)
/// and open Pull Requests from the project's connected runner (`refs_request`), merged
/// with known workspace PRs.
pub async fn get_pilot_project_refs(
    State(state): St,
    Path(project_id): Path<String>,
    Query(query): Query<PilotProjectWorktreesQuery>,
    headers: HeaderMap,
) -> ApiResult<Json<oarchat_protocol::PilotProjectRefsResponse>> {
    let proj: Option<(Uuid, Option<String>, String, String)> = sqlx::query_as(
        "SELECT workspace_id, host_id, repo_path, default_branch
         FROM pilot_projects
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, proj_host_id, repo_path, default_branch)) = proj else {
        return Err(ApiError::NotFound);
    };
    let _ = require_workspace_non_guest(&state, &headers, ws_id).await?;

    let target_host_id: Option<String> = query
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(proj_host_id);
    let connected_host_id: Option<String> = match target_host_id {
        Some(hid) if state.memory.pilot_relay.is_runner_connected(&hid) => Some(hid),
        _ => {
            let candidates: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM pilot_hosts
                 WHERE workspace_id = $1 AND deleted_at IS NULL
                 ORDER BY is_local_auto DESC, created_at ASC",
            )
            .bind(ws_id)
            .fetch_all(&state.db)
            .await
            .unwrap_or_default();
            candidates
                .into_iter()
                .find(|hid| state.memory.pilot_relay.is_runner_connected(hid))
        }
    };

    let mut resp = oarchat_protocol::PilotProjectRefsResponse {
        default_branch: if default_branch.trim().is_empty() {
            "main".to_string()
        } else {
            default_branch.clone()
        },
        ..Default::default()
    };

    if let Some(ref hid) = connected_host_id {
        let req_key = format!("refs:{project_id}:{}", Uuid::new_v4().simple());
        let waiter = state.memory.pilot_relay.register_refs_waiter(&req_key);
        state.memory.pilot_relay.send_to_runner(
            hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: req_key,
                seq: 0,
                kind: "refs_request".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({
                    "repo_path": repo_path,
                    "default_branch": default_branch,
                })),
                ts: Utc::now(),
            },
        );
        if let Ok(Ok(live)) =
            tokio::time::timeout(std::time::Duration::from_millis(2600), waiter).await
        {
            resp = live;
        }
    }

    if resp.default_branch.trim().is_empty() {
        resp.default_branch = if default_branch.trim().is_empty() {
            "main".to_string()
        } else {
            default_branch.clone()
        };
    }
    if resp.branches.is_empty() && !resp.default_branch.is_empty() {
        resp.branches.push(resp.default_branch.clone());
    }

    let ws_rows: Vec<(String, Option<i32>, String)> = sqlx::query_as(
        "SELECT branch, pr_number, title
         FROM pilot_workspaces
         WHERE project_id = $1 AND archived_at IS NULL
         ORDER BY updated_at DESC
         LIMIT 50",
    )
    .bind(&project_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    for (br, pr_num, title) in ws_rows {
        if !br.is_empty() && !resp.branches.iter().any(|x| x == &br) {
            resp.branches.push(br.clone());
        }
        if let Some(n) = pr_num.filter(|&v| v > 0)
            && !resp.prs.iter().any(|p| p.number == n as u32)
        {
            resp.prs.push(oarchat_protocol::PilotPrRefDto {
                number: n as u32,
                branch: br,
                title,
                base_branch: resp.default_branch.clone(),
                author: String::new(),
                is_draft: false,
                updated_at: String::new(),
            });
        }
    }

    Ok(Json(resp))
}

#[derive(serde::Deserialize)]
pub struct PilotProjectWorktreesQuery {
    #[serde(default)]
    pub host_id: Option<String>,
}

/// Lists real Git worktrees for a Pilot project by querying the target connected `oarchat-runner`
/// (`git worktree list --porcelain` + concurrent dirty counts), then enriches each entry with the
/// count of active non-archived Pilot workspaces sharing that path.
pub async fn get_pilot_project_worktrees(
    State(state): St,
    Path(project_id): Path<String>,
    Query(query): Query<PilotProjectWorktreesQuery>,
    headers: HeaderMap,
) -> ApiResult<Json<oarchat_protocol::PilotProjectWorktreesResponse>> {
    let proj: Option<(Uuid, Option<String>, String, String)> = sqlx::query_as(
        "SELECT workspace_id, host_id, repo_path, default_branch
         FROM pilot_projects
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&project_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, proj_host_id, repo_path, default_branch)) = proj else {
        return Err(ApiError::NotFound);
    };
    let _ = require_workspace_non_guest(&state, &headers, ws_id).await?;

    // Resolve target host: explicit `?host_id=` -> project's host_id -> any connected workspace host
    let target_host_id: Option<String> = query
        .host_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or(proj_host_id);
    let connected_host_id: Option<String> = match target_host_id {
        Some(hid) if state.memory.pilot_relay.is_runner_connected(&hid) => Some(hid),
        _ => {
            let candidates: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM pilot_hosts
                 WHERE workspace_id = $1 AND deleted_at IS NULL
                 ORDER BY is_local_auto DESC, created_at ASC",
            )
            .bind(ws_id)
            .fetch_all(&state.db)
            .await
            .unwrap_or_default();
            candidates
                .into_iter()
                .find(|hid| state.memory.pilot_relay.is_runner_connected(hid))
        }
    };

    let mut resp: Option<oarchat_protocol::PilotProjectWorktreesResponse> = None;
    if let Some(ref hid) = connected_host_id {
        let req_key = format!("wt:{project_id}:{}", Uuid::new_v4().simple());
        let waiter = state.memory.pilot_relay.register_worktrees_waiter(&req_key);
        state.memory.pilot_relay.send_to_runner(
            hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: req_key,
                seq: 0,
                kind: "worktrees_request".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({ "repo_path": repo_path })),
                ts: Utc::now(),
            },
        );
        if let Ok(Ok(live)) =
            tokio::time::timeout(std::time::Duration::from_millis(2400), waiter).await
        {
            resp = Some(live);
        }
    }

    // Load active non-archived workspaces to annotate `active_workspaces` sharing count
    // (and provide graceful fallback rows when the target runner is temporarily offline).
    let active_rows: Vec<(String, String, Option<String>)> = sqlx::query_as(
        "SELECT worktree_path, branch, project_id
         FROM pilot_workspaces
         WHERE workspace_id = $1 AND archived_at IS NULL AND worktree_path <> ''",
    )
    .bind(ws_id)
    .fetch_all(&state.db)
    .await
    .unwrap_or_default();

    let mut final_resp = resp.unwrap_or_else(|| {
        let mut fallback_entries = Vec::new();
        fallback_entries.push(oarchat_protocol::PilotWorktreeEntryDto {
            path: repo_path.clone(),
            display_path: repo_path.clone(),
            branch: if default_branch.is_empty() {
                "main".to_string()
            } else {
                default_branch.clone()
            },
            head_sha: String::new(),
            is_main: true,
            source: "main".to_string(),
            is_dirty: false,
            dirty_count: 0,
            locked: false,
            prunable: false,
            active_workspaces: 0,
        });
        for (wt_path, br, pid) in &active_rows {
            if pid.as_deref() == Some(project_id.as_str())
                && wt_path != &repo_path
                && !fallback_entries.iter().any(|e| &e.path == wt_path)
            {
                fallback_entries.push(oarchat_protocol::PilotWorktreeEntryDto {
                    path: wt_path.clone(),
                    display_path: wt_path.clone(),
                    branch: br.clone(),
                    head_sha: String::new(),
                    is_main: false,
                    source: "managed".to_string(),
                    is_dirty: false,
                    dirty_count: 0,
                    locked: false,
                    prunable: false,
                    active_workspaces: 0,
                });
            }
        }
        oarchat_protocol::PilotProjectWorktreesResponse {
            is_git_repo: true,
            repo_path: repo_path.clone(),
            worktrees: fallback_entries,
        }
    });

    for ent in &mut final_resp.worktrees {
        let count = active_rows
            .iter()
            .filter(|(p, _, _)| {
                p == &ent.path
                    || (!ent.display_path.is_empty() && p == &ent.display_path)
                    || p.trim_end_matches('/') == ent.path.trim_end_matches('/')
            })
            .count() as u32;
        ent.active_workspaces = count;
    }

    Ok(Json(final_resp))
}

/// Dispatches a PR merge action for a Pilot workspace (`gh pr merge` on runner) and marks
/// the workspace PR status as merged.
pub async fn merge_pilot_workspace_pr(
    State(state): St,
    Path(pilot_ws_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<PilotWorkspaceDto>> {
    let info: Option<(Uuid, Option<String>, String, Option<i32>)> = sqlx::query_as(
        "SELECT workspace_id, host_id, branch, pr_number
         FROM pilot_workspaces
         WHERE id = $1 AND archived_at IS NULL",
    )
    .bind(&pilot_ws_id)
    .fetch_optional(&state.db)
    .await?;
    let Some((ws_id, host_id, branch, pr_number)) = info else {
        return Err(ApiError::NotFound);
    };
    let (user_id, _) = require_workspace_non_guest(&state, &headers, ws_id).await?;
    enforce_pilot_write_rate(&state, ws_id, user_id).await?;

    if let Some(ref hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pilot_ws_id.clone(),
                seq: 0,
                kind: "merge_pr".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({
                    "branch": branch,
                    "pr_number": pr_number,
                })),
                ts: Utc::now(),
            },
        );
    }

    sqlx::query(
        "UPDATE pilot_workspaces
         SET pr_status = 'merged', status = 'done', updated_at = now()
         WHERE id = $1 AND workspace_id = $2",
    )
    .bind(&pilot_ws_id)
    .bind(ws_id)
    .execute(&state.db)
    .await?;

    let row = sqlx::query(
        "SELECT pw.*,
                p.name AS project_name,
                COALESCE(h.name, '') AS host_name,
                (SELECT COUNT(*) FROM pilot_agents a
                 WHERE a.pilot_workspace_id = pw.id AND a.status = 'working') AS active_agent_count,
                (SELECT COUNT(*) FROM pilot_permissions perm
                 WHERE perm.pilot_workspace_id = pw.id AND perm.status = 'pending') AS pending_permission_count
         FROM pilot_workspaces pw
         LEFT JOIN pilot_projects p ON p.id = pw.project_id
         LEFT JOIN pilot_hosts h ON h.id = pw.host_id
         WHERE pw.id = $1 AND pw.workspace_id = $2",
    )
    .bind(&pilot_ws_id)
    .bind(ws_id)
    .fetch_one(&state.db)
    .await?;
    Ok(Json(workspace_dto_from_row(&row)))
}

/// Dispatches a `/pilot <prompt>` slash command (from a live channel message or recurring
/// `schedules.rs` trigger) into an active or newly created Pilot workspace for the user.
pub async fn dispatch_pilot_slash_prompt(
    state: &AppState,
    workspace_id: Uuid,
    user_id: Uuid,
    raw_prompt: &str,
) -> Option<String> {
    let prompt = raw_prompt.trim();
    if prompt.is_empty() {
        return None;
    }
    let role: Option<String> = sqlx::query_scalar(
        "SELECT role FROM memberships WHERE workspace_id = $1 AND user_id = $2 AND deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();
    if matches!(role.as_deref(), None | Some("guest")) {
        return None;
    }

    // Prefer the most recently updated non-archived Pilot workspace in this OarChat workspace
    let target: Option<(String, Option<String>)> = sqlx::query_as(
        "SELECT id, host_id FROM pilot_workspaces
         WHERE workspace_id = $1 AND archived_at IS NULL
         ORDER BY updated_at DESC
         LIMIT 1",
    )
    .bind(workspace_id)
    .fetch_optional(&state.db)
    .await
    .ok()
    .flatten();

    let (pws_id, host_id) = target?;
    let ev_id = generate_prefixed_id("pev", "slash");
    let _ = sqlx::query(
        "INSERT INTO pilot_timeline_events
         (id, pilot_workspace_id, workspace_id, kind, role_label, content)
         VALUES ($1, $2, $3, 'user', 'Slash /pilot', $4)",
    )
    .bind(&ev_id)
    .bind(&pws_id)
    .bind(workspace_id)
    .bind(prompt)
    .execute(&state.db)
    .await;

    let _ = sqlx::query(
        "UPDATE pilot_workspaces SET status = 'working', updated_at = now() WHERE id = $1",
    )
    .bind(&pws_id)
    .execute(&state.db)
    .await;

    if let Some(ref hid) = host_id {
        state.memory.pilot_relay.send_to_runner(
            hid,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pws_id.clone(),
                seq: 0,
                kind: "prompt".to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some(user_id.to_string()),
                control: Some(json!({ "prompt": prompt })),
                ts: Utc::now(),
            },
        );
    }
    Some(pws_id)
}
