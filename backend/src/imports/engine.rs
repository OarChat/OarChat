//! Workspace multi-platform import execution engine:
//! zero-write dry-run previews, async streaming ingestion, SSRF-safe Slack remote
//! attachment fetching, 24-hour batch-precision rollback, and CLI dual-track support.

use anyhow::{Context, Result, ensure};
use chrono::{Duration as ChronoDuration, Utc};
use oarchat_protocol::imports::{
    ImportChannelOverride, ImportChannelPreviewDto, ImportJobDto, ImportMemberOverride,
    ImportMemberPreviewDto, ImportPreviewResponse, ImportReportResponse, ImportSkippedItemDto,
    ImportTeamPreviewDto, PreviewImportRequest, StartImportRequest, WorkspaceImportsResponse,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use uuid::Uuid;

use crate::audit;
use crate::db;
use crate::dynamic_config::PlansDomainConfig;
use crate::error::{ApiError, ApiResult};
use crate::files::{self, FileStorageLocation};
use crate::state::AppState;
use crate::storage::Storage;

use super::parsers::{
    MAX_REMOTE_ATTACHMENT_URL_BYTES, NormalizedArchive, NormalizedChannel, NormalizedMessage,
    ParseOptions, is_forbidden_ip, parse_source_archive, validate_remote_attachment_url,
};

pub const MAX_UPLOAD_ARCHIVE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_SINGLE_IMPORT_FILE_BYTES: i64 = 100 * 1024 * 1024;
pub const MAX_TOTAL_REMOTE_IMPORT_BYTES: i64 = 256 * 1024 * 1024;
pub const MAX_REMOTE_IMPORT_FILES: usize = 500;
pub const MAX_REMOTE_FETCH_TOTAL_SECS: u64 = 180;
pub const MAX_ACTIVE_PREVIEWED_IMPORTS_PER_WORKSPACE: i64 = 4;
pub const MAX_STAGED_IMPORT_BYTES_PER_USER: i64 = 512 * 1024 * 1024;
pub const ROLLBACK_WINDOW_HOURS: i64 = 24;
pub const STAGED_PREVIEW_TTL_HOURS: i64 = 4;

#[derive(Debug, Clone)]
pub struct ImportQuotaPolicy {
    pub plans: PlansDomainConfig,
    pub global_max_file_bytes: i64,
    pub extra_storage_pack_gb: i64,
    pub blocked_extensions: Vec<String>,
    pub memory_budget: Option<Arc<crate::state::SpoolBudget>>,
}

impl ImportQuotaPolicy {
    pub fn from_state(state: &AppState) -> Self {
        let snap = state.runtime.load();
        let gmax =
            (snap.storage.max_file_size_mb.max(1) * 1024 * 1024).min(MAX_SINGLE_IMPORT_FILE_BYTES);
        Self {
            plans: snap.plans.clone(),
            global_max_file_bytes: gmax,
            extra_storage_pack_gb: snap.billing.extra_storage_pack_gb,
            blocked_extensions: snap.storage.blocked_extensions.clone(),
            memory_budget: Some(state.import_memory_budget.clone()),
        }
    }
}

fn bad_req(code: &'static str, msg: impl Into<String>) -> ApiError {
    ApiError::bad_request(code, msg)
}

/// Fixed per-archive online limits (record counts / retained IR size) are permanent: retrying the
/// same archive can never succeed, so surface a non-retryable 400 (same `import_archive_too_large`
/// code as the upload size cap) instead of the transient 503 memory-budget error.
fn online_limit_err(detail: impl std::fmt::Display) -> ApiError {
    bad_req(
        "import_archive_too_large",
        format!("归档规模超出在线导入上限，请改用 oarchat-server CLI 导入（{detail}）"),
    )
}

pub fn staged_import_object_key(job_id: Uuid) -> String {
    format!("impstg-{}", job_id.simple())
}

fn imported_file_object_key(job_id: Uuid, file_id: Uuid) -> String {
    format!(
        "impf-{}-{}",
        &job_id.simple().to_string()[..12],
        file_id.simple()
    )
}

fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn is_valid_source(s: &str) -> bool {
    matches!(
        s,
        "slack" | "mattermost" | "zulip" | "rocketchat" | "discord" | "oarchat"
    )
}

pub async fn require_import_upload_permission(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_source: &str,
) -> ApiResult<(String, String)> {
    let source = raw_source.trim().to_ascii_lowercase();
    if !is_valid_source(&source) {
        return Err(bad_req(
            "invalid_import_source",
            "不支持的导入来源，仅支持 slack、mattermost、zulip、rocketchat、discord 或 oarchat",
        ));
    }
    let role = require_import_permission(pool, workspace_id, actor_id, &source).await?;
    crate::billing::ensure_workspace_writable(pool, workspace_id).await?;
    Ok((source, role))
}

async fn require_import_permission(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
    source: &str,
) -> ApiResult<String> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT m.role
         FROM memberships m
         JOIN workspaces w ON w.id = m.workspace_id
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND m.user_id = $2
           AND m.deactivated_at IS NULL
           AND w.suspended_at IS NULL
           AND u.deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_optional(pool)
    .await?;
    let role = role.ok_or(ApiError::Forbidden)?;
    if source == "oarchat" {
        if role != "owner" {
            return Err(ApiError::Forbidden);
        }
    } else if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::Forbidden);
    }
    Ok(role)
}

async fn require_import_permission_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    actor_id: Uuid,
    source: &str,
    include_direct_messages: bool,
) -> ApiResult<String> {
    let role: Option<String> = sqlx::query_scalar(
        "SELECT m.role
         FROM memberships m
         JOIN workspaces w ON w.id = m.workspace_id
         JOIN users u ON u.id = m.user_id
         WHERE m.workspace_id = $1
           AND m.user_id = $2
           AND m.deactivated_at IS NULL
           AND w.suspended_at IS NULL
           AND u.deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .bind(actor_id)
    .fetch_optional(&mut **tx)
    .await?;
    let role = role.ok_or(ApiError::Forbidden)?;
    if source == "oarchat" || include_direct_messages {
        if role != "owner" {
            return Err(ApiError::Forbidden);
        }
    } else if !matches!(role.as_str(), "owner" | "admin") {
        return Err(ApiError::Forbidden);
    }
    Ok(role)
}

fn job_includes_dms(options_json: &Value) -> bool {
    options_json
        .get("include_direct_messages")
        .and_then(Value::as_bool)
        .unwrap_or(false)
}

fn preview_has_dms(preview_json: Option<&Value>) -> bool {
    let Some(pv) = preview_json else {
        return false;
    };
    if pv
        .get("has_direct_messages")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return true;
    }
    pv.get("channels")
        .and_then(Value::as_array)
        .is_some_and(|chs| {
            chs.iter()
                .any(|c| c.get("kind").and_then(Value::as_str) == Some("direct"))
        })
}

// ============================================================================
// Database Row Mapping & Queries
// ============================================================================

const SQL_SELECT_IMPORT_JOB: &str = "SELECT j.id, j.workspace_id, j.requested_by, COALESCE(u.display_name, 'Member') AS requester_name, j.source, j.file_name, j.file_size_bytes, j.status, j.progress_pct, j.stage, j.progress_detail, j.total_channels, j.imported_channels, j.merged_channels, j.total_users, j.matched_users, j.placeholder_users, j.total_messages, j.imported_messages, j.imported_threads, j.total_files, j.imported_files, j.skipped_files, j.warnings, j.error_message, j.rollback_expires_at, j.created_at, j.completed_at, j.rolled_back_at FROM data_import_jobs j LEFT JOIN users u ON u.id = j.requested_by";

fn row_to_import_job(r: &sqlx::postgres::PgRow) -> ImportJobDto {
    let status: String = r.get("status");
    let rollback_expires_at: Option<chrono::DateTime<Utc>> = r.get("rollback_expires_at");
    let can_rollback =
        status == "completed" && rollback_expires_at.is_some_and(|exp| exp > Utc::now());
    let warnings_val: Value = r.get("warnings");
    let warnings: Vec<String> = serde_json::from_value(warnings_val).unwrap_or_default();
    ImportJobDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        requested_by: r.get("requested_by"),
        requester_name: r.get("requester_name"),
        source: r.get("source"),
        file_name: r.get("file_name"),
        file_size_bytes: r.get("file_size_bytes"),
        status,
        progress_pct: r.get("progress_pct"),
        stage: r.get("stage"),
        progress_detail: r.get("progress_detail"),
        total_channels: r.get("total_channels"),
        imported_channels: r.get("imported_channels"),
        merged_channels: r.get("merged_channels"),
        total_users: r.get("total_users"),
        matched_users: r.get("matched_users"),
        placeholder_users: r.get("placeholder_users"),
        total_messages: r.get("total_messages"),
        imported_messages: r.get("imported_messages"),
        imported_threads: r.get("imported_threads"),
        total_files: r.get("total_files"),
        imported_files: r.get("imported_files"),
        skipped_files: r.get("skipped_files"),
        warnings,
        error_message: r.get("error_message"),
        can_rollback,
        rollback_expires_at,
        created_at: r.get("created_at"),
        completed_at: r.get("completed_at"),
        rolled_back_at: r.get("rolled_back_at"),
    }
}

pub async fn get_import_job_raw(pool: &PgPool, job_id: Uuid) -> ApiResult<Option<ImportJobDto>> {
    let sql = format!("{SQL_SELECT_IMPORT_JOB} WHERE j.id = $1");
    let row = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(job_id)
        .fetch_optional(pool)
        .await?;
    Ok(row.as_ref().map(row_to_import_job))
}

async fn authorize_import_job(
    pool: &PgPool,
    job_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<(
    ImportJobDto,
    Option<String>,
    FileStorageLocation,
    String,
    Value,
)> {
    let row = sqlx::query(
        "SELECT j.id, j.workspace_id, j.requested_by, COALESCE(u.display_name, 'Member') AS requester_name, j.source, j.file_name, j.file_size_bytes, j.status, j.progress_pct, j.stage, j.progress_detail, j.total_channels, j.imported_channels, j.merged_channels, j.total_users, j.matched_users, j.placeholder_users, j.total_messages, j.imported_messages, j.imported_threads, j.total_files, j.imported_files, j.skipped_files, j.warnings, j.error_message, j.rollback_expires_at, j.created_at, j.completed_at, j.rolled_back_at, j.object_key, j.storage_backend, j.storage_endpoint, j.storage_bucket, j.options_json, j.preview_json FROM data_import_jobs j LEFT JOIN users u ON u.id = j.requested_by WHERE j.id = $1",
    )
    .bind(job_id)
    .fetch_optional(pool)
    .await?
    .ok_or(ApiError::NotFound)?;

    let job = row_to_import_job(&row);
    let role = require_import_permission(pool, job.workspace_id, actor_id, &job.source).await?;
    let okey: Option<String> = row.get("object_key");
    let loc = FileStorageLocation {
        backend: row.get("storage_backend"),
        endpoint: row.get("storage_endpoint"),
        bucket: row.get("storage_bucket"),
    };
    let opts: Value = row
        .get::<Option<Value>, _>("options_json")
        .unwrap_or_else(|| json!({}));
    let preview_json: Option<Value> = row.get("preview_json");
    // F-7bad8f7478: require owner role whenever DM import is enabled, or when inspecting/acting
    // on another manager's DM-bearing archive (protects owner-only DM metadata & history).
    if job_includes_dms(&opts) && role != "owner" {
        return Err(ApiError::Forbidden);
    }
    if preview_has_dms(preview_json.as_ref()) && role != "owner" && job.requested_by != actor_id {
        return Err(ApiError::Forbidden);
    }
    Ok((job, okey, loc, role, opts))
}

pub async fn list_workspace_imports(
    pool: &PgPool,
    workspace_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<WorkspaceImportsResponse> {
    let role = db::workspace_role(pool, workspace_id, actor_id)
        .await?
        .ok_or(ApiError::Forbidden)?;
    let is_owner = role == "owner";
    let is_admin = matches!(role.as_str(), "owner" | "admin");
    if !is_admin {
        return Ok(WorkspaceImportsResponse {
            jobs: Vec::new(),
            can_import_external: false,
            can_import_oarchat: false,
        });
    }
    let rows = if is_owner {
        let sql = format!(
            "{SQL_SELECT_IMPORT_JOB} WHERE j.workspace_id = $1 AND j.status != 'staging' ORDER BY j.created_at DESC LIMIT 30"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(workspace_id)
            .fetch_all(pool)
            .await?
    } else {
        // F-7bad8f7478: non-owner admins do not see owner-only OarChat migrations, DM-enabled
        // imports, or other managers' DM-bearing preview archives.
        let sql = format!(
            "{SQL_SELECT_IMPORT_JOB}
             WHERE j.workspace_id = $1
               AND j.status != 'staging'
               AND j.source <> 'oarchat'
               AND (j.options_json -> 'include_direct_messages') IS DISTINCT FROM 'true'::jsonb
               AND (
                   j.requested_by = $2
                   OR (j.preview_json -> 'has_direct_messages') IS DISTINCT FROM 'true'::jsonb
               )
             ORDER BY j.created_at DESC LIMIT 30"
        );
        sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(workspace_id)
            .bind(actor_id)
            .fetch_all(pool)
            .await?
    };
    Ok(WorkspaceImportsResponse {
        jobs: rows.iter().map(row_to_import_job).collect(),
        can_import_external: is_admin,
        can_import_oarchat: is_owner,
    })
}

pub async fn get_authorized_import_job(
    pool: &PgPool,
    job_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<ImportJobDto> {
    let (job, _, _, _, _) = authorize_import_job(pool, job_id, actor_id).await?;
    Ok(job)
}

pub async fn get_import_report(
    pool: &PgPool,
    job_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<ImportReportResponse> {
    let (job, _, _, _, _) = authorize_import_job(pool, job_id, actor_id).await?;
    let rep_val: Option<Value> =
        sqlx::query_scalar("SELECT report_json FROM data_import_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_optional(pool)
            .await?
            .flatten();
    if let Some(v) = rep_val {
        if let Ok(mut rep) = serde_json::from_value::<ImportReportResponse>(v.clone()) {
            rep.job = job;
            return Ok(rep);
        }
        let created_channel_ids: Vec<Uuid> = v
            .get("created_channel_ids")
            .cloned()
            .and_then(|x| serde_json::from_value(x).ok())
            .unwrap_or_default();
        let merged_channel_ids: Vec<Uuid> = v
            .get("merged_channel_ids")
            .cloned()
            .and_then(|x| serde_json::from_value(x).ok())
            .unwrap_or_default();
        let warnings: Vec<String> = v
            .get("warnings")
            .cloned()
            .and_then(|x| serde_json::from_value(x).ok())
            .unwrap_or_else(|| job.warnings.clone());
        let skipped_items: Vec<ImportSkippedItemDto> = v
            .get("skipped_items")
            .cloned()
            .and_then(|x| serde_json::from_value(x).ok())
            .unwrap_or_default();
        return Ok(ImportReportResponse {
            job,
            batch_id: job_id,
            created_channel_ids,
            merged_channel_ids,
            warnings,
            skipped_items,
        });
    }
    Ok(ImportReportResponse {
        batch_id: job.id,
        warnings: job.warnings.clone(),
        created_channel_ids: Vec::new(),
        merged_channel_ids: Vec::new(),
        skipped_items: Vec::new(),
        job,
    })
}

// ============================================================================
// Dry-Run Preview Builder (STRICTLY ZERO WRITES TO WORKSPACE TABLES)
// ============================================================================

fn estimate_preview_dto_bytes(archive: &NormalizedArchive) -> u64 {
    let ch_bytes: u64 = archive
        .channels
        .iter()
        .map(|c| {
            224u64
                .saturating_add(c.source_id.len() as u64)
                .saturating_add(c.name.len() as u64)
                .saturating_add(c.kind.len() as u64)
                .saturating_add(c.category_name.as_deref().map_or(0, str::len) as u64)
        })
        .sum();
    let mem_bytes: u64 = archive
        .users
        .iter()
        .map(|u| {
            224u64
                .saturating_add(u.source_id.len() as u64)
                .saturating_add(u.username.len() as u64)
                .saturating_add(u.display_name.len() as u64)
                .saturating_add(u.email.as_deref().map_or(0, str::len) as u64)
        })
        .sum();
    let team_bytes: u64 = archive
        .teams
        .iter()
        .map(|t| {
            96u64
                .saturating_add(t.name.len() as u64)
                .saturating_add(t.display_name.len() as u64)
        })
        .sum();
    let warn_bytes: u64 = archive
        .warnings
        .iter()
        .map(|w| 48u64.saturating_add(w.len() as u64))
        .sum();
    ch_bytes
        .saturating_add(mem_bytes)
        .saturating_add(team_bytes)
        .saturating_add(warn_bytes)
        .saturating_add(4096)
}

async fn build_dry_run_preview(
    pool: &PgPool,
    workspace_id: Uuid,
    job: ImportJobDto,
    archive: &NormalizedArchive,
    team_filter: Option<String>,
    zulip_topic_mode: Option<String>,
    quota: Option<&ImportQuotaPolicy>,
) -> ApiResult<(
    ImportPreviewResponse,
    Option<crate::state::SpoolReservation>,
)> {
    // X-86e3548259: reserve preview DTO footprint in `import_memory_budget` BEFORE cloning
    // channel/user/team/warning metadata out of the parsed archive.
    let dto_est_bytes = estimate_preview_dto_bytes(archive);
    let preview_mem_guard = if let Some(budget) = quota.and_then(|q| q.memory_budget.as_ref()) {
        let g = budget.try_reserve(dto_est_bytes).ok_or_else(|| {
            ApiError::service_unavailable(
                "import_memory_budget_exceeded",
                "当前服务器导入预检内存预算已满，请稍后重试或改用 CLI 导入",
                10,
            )
        })?;
        Some(g)
    } else {
        None
    };
    // Load existing non-DM channels in target workspace with kind for visibility-safe conflict detection (#05).
    let existing_ch_rows = sqlx::query(
        "SELECT id, name, kind FROM channels WHERE workspace_id = $1 AND kind != 'direct'",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    let mut existing_ch_by_lower: HashMap<String, (Uuid, String, String)> = HashMap::new();
    for r in existing_ch_rows {
        let id: Uuid = r.get("id");
        let name: String = r.get("name");
        let kind: String = r.get("kind");
        existing_ch_by_lower.insert(name.to_ascii_lowercase(), (id, name, kind));
    }

    // Scope member matching STRICTLY to active members of target workspace (#14 — zero cross-workspace PII leak!).
    let existing_u_rows = sqlx::query(
        "SELECT u.id, lower(u.email) AS email_l, u.display_name
         FROM users u
         JOIN memberships m ON m.user_id = u.id
         WHERE m.workspace_id = $1 AND u.deactivated_at IS NULL AND m.deactivated_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    let mut existing_u_by_email: HashMap<String, (Uuid, String)> = HashMap::new();
    for r in existing_u_rows {
        let id: Uuid = r.get("id");
        let em: String = r.get("email_l");
        let dn: String = r.get("display_name");
        existing_u_by_email.insert(em, (id, dn));
    }

    let mut msg_count_by_ch: HashMap<&str, i64> = HashMap::new();
    let mut file_count_by_ch: HashMap<&str, i64> = HashMap::new();
    let mut thread_count: i64 = 0;
    for m in &archive.messages {
        *msg_count_by_ch
            .entry(m.channel_source_id.as_str())
            .or_insert(0) += 1;
        *file_count_by_ch
            .entry(m.channel_source_id.as_str())
            .or_insert(0) += m.attachments.len() as i64;
        if m.parent_source_id.is_some() {
            thread_count += 1;
        }
    }

    let mut warnings = archive.warnings.clone();
    let mut has_direct_messages = false;
    let mut channels = Vec::with_capacity(archive.channels.len());
    for c in &archive.channels {
        if c.kind == "direct" {
            has_direct_messages = true;
        }
        if c.kind != "public" && c.member_source_ids.is_empty() {
            warnings.push(format!(
                "Private/DM channel `{}` has no mapped participants in archive and will be skipped to protect access boundaries.",
                c.name
            ));
        }
        let conflict = if c.kind == "direct" {
            None
        } else {
            existing_ch_by_lower
                .get(&c.name.to_ascii_lowercase())
                .cloned()
        };
        // Only verified public, non-archived channels are default-selected;
        // private, direct, and unverified-visibility channels (e.g. Discord guild channels
        // lacking VIEW_CHANNEL permission overwrites) default to skipped until explicitly reviewed.
        let default_selected = !c.archived && c.kind == "public" && c.visibility_verified;
        let default_action = if !default_selected {
            "skip"
        } else if let Some((_, _, ref existing_kind)) = conflict {
            // Never default to merge when visibility differs (#05).
            if existing_kind == &c.kind {
                "merge"
            } else {
                "prefix"
            }
        } else {
            "create"
        };
        channels.push(ImportChannelPreviewDto {
            source_id: c.source_id.clone(),
            name: c.name.clone(),
            kind: c.kind.clone(),
            category: c.category_name.clone(),
            message_count: msg_count_by_ch
                .get(c.source_id.as_str())
                .copied()
                .unwrap_or(0),
            file_count: file_count_by_ch
                .get(c.source_id.as_str())
                .copied()
                .unwrap_or(0),
            archived: c.archived,
            conflict_channel_id: conflict.as_ref().map(|x| x.0),
            conflict_channel_name: conflict.as_ref().map(|x| x.1.clone()),
            default_selected,
            default_action: default_action.into(),
        });
    }

    let mut members = Vec::with_capacity(archive.users.len());
    let mut new_placeholder_count = 0i64;
    for u in &archive.users {
        let matched = u
            .email
            .as_deref()
            .and_then(|em| existing_u_by_email.get(&em.trim().to_ascii_lowercase()))
            .cloned();
        let default_action = if matched.is_some() {
            "match"
        } else if u.deactivated || !u.is_member {
            "departed"
        } else {
            new_placeholder_count += 1;
            "placeholder"
        };
        members.push(ImportMemberPreviewDto {
            source_id: u.source_id.clone(),
            username: u.username.clone(),
            display_name: u.display_name.clone(),
            email: u.email.clone(),
            deactivated: u.deactivated,
            matched_user_id: matched.as_ref().map(|x| x.0),
            matched_display_name: matched.as_ref().map(|x| x.1.clone()),
            default_action: default_action.into(),
        });
    }

    let mut teams = Vec::new();
    for t in &archive.teams {
        let t_chs: Vec<&NormalizedChannel> = archive
            .channels
            .iter()
            .filter(|c| c.team_name.as_deref() == Some(t.name.as_str()))
            .collect();
        let t_msgs: i64 = t_chs
            .iter()
            .map(|c| {
                msg_count_by_ch
                    .get(c.source_id.as_str())
                    .copied()
                    .unwrap_or(0)
            })
            .sum();
        let t_files: i64 = t_chs
            .iter()
            .map(|c| {
                file_count_by_ch
                    .get(c.source_id.as_str())
                    .copied()
                    .unwrap_or(0)
            })
            .sum();
        teams.push(ImportTeamPreviewDto {
            name: t.name.clone(),
            display_name: t.display_name.clone(),
            channel_count: t_chs.len() as i64,
            message_count: t_msgs,
            file_count: t_files,
        });
    }

    let estimated_attachment_bytes: i64 = archive.files.iter().map(|f| f.size.max(0)).sum();

    // Surface seat & storage quota headroom warnings cleanly in Dry-Run preview (#15).
    if let Some(qp) = quota {
        let q_row = sqlx::query(
            "SELECT plan_tier, lifecycle_status, seat_limit, storage_quota_bytes, extra_storage_packs FROM workspace_quotas WHERE workspace_id = $1",
        )
        .bind(workspace_id)
        .fetch_optional(pool)
        .await?;
        let (tier_name, lifecycle_status, seat_ov, storage_ov, extra_packs) = match q_row {
            Some(r) => (
                r.get::<String, _>("plan_tier"),
                r.get::<String, _>("lifecycle_status"),
                r.get::<Option<i32>, _>("seat_limit"),
                r.get::<Option<i64>, _>("storage_quota_bytes"),
                r.get::<i32, _>("extra_storage_packs").max(0),
            ),
            None => ("free".to_string(), "active".to_string(), None, None, 0),
        };
        let eff = crate::billing::effective_workspace_quota_limits(
            &tier_name,
            &lifecycle_status,
            &qp.plans,
            seat_ov,
            storage_ov,
            None,
            None,
            extra_packs,
            qp.extra_storage_pack_gb,
            i64::MAX,
        );
        if let Some(max_seats) = eff.seat_limit {
            let active_members: i64 = sqlx::query_scalar(
                "SELECT count(*)::bigint FROM memberships WHERE workspace_id = $1 AND deactivated_at IS NULL",
            )
            .bind(workspace_id)
            .fetch_one(pool)
            .await?;
            if active_members + new_placeholder_count > i64::from(max_seats) {
                warnings.push(format!(
                    "Workspace seat limit ({max_seats}) would be exceeded by {new_placeholder_count} new placeholder members; overflow accounts will be imported as archived authors."
                ));
            }
        }
        let storage_limit = eff.storage_quota_bytes;
        let used_bytes: i64 = sqlx::query_scalar(
            "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND uploaded_at IS NOT NULL GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND uploaded_at IS NOT NULL) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments WHERE workspace_id = $1))::bigint",
        )
        .bind(workspace_id)
        .fetch_one(pool)
        .await?;
        if used_bytes.saturating_add(estimated_attachment_bytes) > storage_limit {
            warnings.push(
                "Estimated imported attachments exceed remaining workspace storage quota; files beyond quota will be skipped."
                    .to_string(),
            );
        }
    }

    Ok((
        ImportPreviewResponse {
            job,
            teams,
            channels,
            members,
            total_messages: archive.messages.len() as i64,
            total_threads: thread_count,
            total_files: archive.files.len() as i64,
            estimated_attachment_bytes,
            has_direct_messages,
            encrypted: archive.encrypted,
            team_filter,
            zulip_topic_mode,
            warnings,
        },
        preview_mem_guard,
    ))
}

async fn check_staging_quota_inner(
    conn: &mut sqlx::PgConnection,
    qp: &ImportQuotaPolicy,
    workspace_id: Uuid,
    actor_id: Uuid,
    incoming_bytes: i64,
    check_preview_count: bool,
) -> ApiResult<()> {
    let incoming = incoming_bytes.max(0);
    if check_preview_count {
        let active_previews: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM data_import_jobs WHERE workspace_id = $1 AND status IN ('staging', 'previewed')",
        )
        .bind(workspace_id)
        .fetch_one(&mut *conn)
        .await?;
        if active_previews >= MAX_ACTIVE_PREVIEWED_IMPORTS_PER_WORKSPACE {
            return Err(ApiError::conflict(
                "import_too_many_previews",
                "当前工作区待确认的预检归档过多，请先取消或执行已有预检任务",
            ));
        }
    }
    let q_row = sqlx::query(
        "SELECT plan_tier, lifecycle_status, storage_quota_bytes, extra_storage_packs FROM workspace_quotas WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *conn)
    .await?;
    let (tier_name, lifecycle_status, storage_ov, extra_packs) = match q_row {
        Some(r) => (
            r.get::<String, _>("plan_tier"),
            r.get::<String, _>("lifecycle_status"),
            r.get::<Option<i64>, _>("storage_quota_bytes"),
            r.get::<i32, _>("extra_storage_packs").max(0),
        ),
        None => ("free".to_string(), "active".to_string(), None, 0),
    };
    let ws_storage_limit = crate::billing::effective_workspace_quota_limits(
        &tier_name,
        &lifecycle_status,
        &qp.plans,
        None,
        storage_ov,
        None,
        None,
        extra_packs,
        qp.extra_storage_pack_gb,
        i64::MAX,
    )
    .storage_quota_bytes;
    let committed_bytes: i64 = sqlx::query_scalar(
        "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND uploaded_at IS NOT NULL GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND uploaded_at IS NOT NULL) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments WHERE workspace_id = $1))::bigint",
    )
    .bind(workspace_id)
    .fetch_one(&mut *conn)
    .await?;
    let ws_staged_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(file_size_bytes), 0)::bigint FROM data_import_jobs WHERE workspace_id = $1 AND object_key IS NOT NULL AND status IN ('staging', 'previewed', 'queued', 'running')",
    )
    .bind(workspace_id)
    .fetch_one(&mut *conn)
    .await?;
    // Allow a small 1 MiB staging floor so workspaces with tight file quotas can still
    // preview tiny message-only exports (over-quota attachments are skipped on execution),
    // while blocking multi-megabyte staging abuse beyond the workspace's storage quota.
    const MIN_MESSAGE_ONLY_IMPORT_STAGING_BYTES: i64 = 1024 * 1024;
    let effective_ws_limit = ws_storage_limit.max(MIN_MESSAGE_ONLY_IMPORT_STAGING_BYTES);
    if committed_bytes
        .saturating_add(ws_staged_bytes)
        .saturating_add(incoming)
        > effective_ws_limit
    {
        return Err(bad_req(
            "import_storage_quota_exceeded",
            "工作区剩余存储配额不足，无法暂存该导入预检归档，请清理旧文件/待确认预检任务或升级套餐",
        ));
    }

    let user_staged_bytes: i64 = sqlx::query_scalar(
        "SELECT COALESCE(SUM(file_size_bytes), 0)::bigint FROM data_import_jobs WHERE requested_by = $1 AND object_key IS NOT NULL AND status IN ('staging', 'previewed', 'queued', 'running')",
    )
    .bind(actor_id)
    .fetch_one(&mut *conn)
    .await?;
    if user_staged_bytes.saturating_add(incoming) > MAX_STAGED_IMPORT_BYTES_PER_USER {
        return Err(bad_req(
            "import_user_staging_quota_exceeded",
            "当前账号跨工作区待确认导入预检总容量已达 512 MB 上限，请先取消或完成已有预检任务",
        ));
    }
    Ok(())
}

/// Fast pre-stream check enforcing active preview count, workspace storage quota, and
/// per-user global staging cap before reading request body bytes off the network.
pub async fn ensure_import_staging_quota(
    state: &AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    incoming_bytes: i64,
) -> ApiResult<()> {
    let qp = ImportQuotaPolicy::from_state(state);
    let mut conn = state.db.acquire().await?;
    check_staging_quota_inner(&mut conn, &qp, workspace_id, actor_id, incoming_bytes, true).await
}

struct StagingSlotGuard {
    pool: PgPool,
    storage: Arc<dyn Storage>,
    job_id: Uuid,
    staged_key: String,
    armed: bool,
}

impl StagingSlotGuard {
    fn disarm(&mut self) {
        self.armed = false;
    }

    async fn release_now(mut self) {
        self.armed = false;
        let _ = sqlx::query("DELETE FROM data_import_jobs WHERE id = $1 AND status = 'staging'")
            .bind(self.job_id)
            .execute(&self.pool)
            .await;
        let _ = self.storage.delete(&self.staged_key).await;
    }
}

impl Drop for StagingSlotGuard {
    fn drop(&mut self) {
        if self.armed {
            let pool = self.pool.clone();
            let storage = self.storage.clone();
            let job_id = self.job_id;
            let key = self.staged_key.clone();
            tokio::spawn(async move {
                let _ = sqlx::query(
                    "DELETE FROM data_import_jobs WHERE id = $1 AND status = 'staging'",
                )
                .bind(job_id)
                .execute(&pool)
                .await;
                let _ = storage.delete(&key).await;
            });
        }
    }
}

/// Atomically verifies preview count, workspace storage quota, and per-user global staging
/// quota under hierarchical PostgreSQL advisory locks (Level 1: actor_id, Level 2: workspace_id)
/// and inserts a durable `'staging'` reservation row BEFORE parsing or writing to object storage.
#[allow(clippy::too_many_arguments)]
async fn reserve_import_staging_slot(
    state: &AppState,
    storage: Arc<dyn Storage>,
    workspace_id: Uuid,
    actor_id: Uuid,
    source: &str,
    safe_fname: &str,
    incoming_bytes: i64,
    loc: &FileStorageLocation,
) -> ApiResult<(Uuid, String, StagingSlotGuard)> {
    let qp = ImportQuotaPolicy::from_state(state);
    let mut tx = state.db.begin().await?;
    // Strictly ordered lock acquisition (user -> workspace) eliminates deadlock cycles
    // while serializing concurrent & multi-node reservations for the same user or workspace.
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('oarchat_import_stage_user'), hashtext($1::text))",
    )
    .bind(actor_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "SELECT pg_advisory_xact_lock(hashtext('oarchat_import_stage_ws'), hashtext($1::text))",
    )
    .bind(workspace_id)
    .execute(&mut *tx)
    .await?;

    let incoming = incoming_bytes.max(0);
    check_staging_quota_inner(&mut tx, &qp, workspace_id, actor_id, incoming, true).await?;

    let job_id = Uuid::new_v4();
    let staged_key = staged_import_object_key(job_id);
    sqlx::query(
        "INSERT INTO data_import_jobs (
            id, workspace_id, requested_by, source, file_name, file_size_bytes,
            object_key, storage_backend, storage_endpoint, storage_bucket,
            status, progress_pct, stage, progress_detail
        ) VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9, $10,
            'staging', 0, 'uploading', 'staging'
        )",
    )
    .bind(job_id)
    .bind(workspace_id)
    .bind(actor_id)
    .bind(source)
    .bind(safe_fname)
    .bind(incoming)
    .bind(&staged_key)
    .bind(&loc.backend)
    .bind(&loc.endpoint)
    .bind(&loc.bucket)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let guard = StagingSlotGuard {
        pool: state.db.clone(),
        storage,
        job_id,
        staged_key: staged_key.clone(),
        armed: true,
    };
    Ok((job_id, staged_key, guard))
}

#[allow(clippy::too_many_arguments)]
pub async fn upload_and_preview_import(
    state: AppState,
    workspace_id: Uuid,
    actor_id: Uuid,
    raw_source: &str,
    file_name: &str,
    raw_bytes: std::sync::Arc<Vec<u8>>,
    opts: ParseOptions,
    ip: Option<String>,
) -> ApiResult<ImportPreviewResponse> {
    let source = raw_source.trim().to_ascii_lowercase();
    if !is_valid_source(&source) {
        return Err(bad_req(
            "invalid_import_source",
            "不支持的导入来源，仅支持 slack、mattermost、zulip、rocketchat、discord 或 oarchat",
        ));
    }
    require_import_permission(&state.db, workspace_id, actor_id, &source).await?;
    if raw_bytes.is_empty() {
        return Err(bad_req("import_archive_empty", "上传的归档文件为空"));
    }
    if raw_bytes.len() > MAX_UPLOAD_ARCHIVE_BYTES {
        return Err(bad_req(
            "import_archive_too_large",
            "在线导入单包及解压上限为 128 MB（单文件 32 MB），更大归档请使用 oarchat-server CLI 导入",
        ));
    }

    let safe_fname: String = file_name
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(180)
        .collect();
    let safe_fname = if safe_fname.is_empty() {
        format!("{source}-import.zip")
    } else {
        safe_fname
    };
    let loc = state.active_storage_location();
    let storage = state.resolve_storage_for_location(&loc).await?;

    // Atomically reserve preview slot & storage quota in PostgreSQL BEFORE parsing or writing
    // bytes to object storage so concurrent & multi-node uploads can never overshoot quotas.
    let (job_id, staged_key, mut slot_guard) = reserve_import_staging_slot(
        &state,
        storage.clone(),
        workspace_id,
        actor_id,
        &source,
        &safe_fname,
        raw_bytes.len() as i64,
        &loc,
    )
    .await?;

    let team_filter_c = opts.team_filter.clone();
    let zulip_mode_c = opts.zulip_topic_mode.clone();
    let mut parse_opts = opts;
    if parse_opts.limits.memory_budget.is_none() {
        parse_opts.limits =
            super::parsers::ArchiveReadLimits::online(state.import_memory_budget.clone());
    }
    if parse_opts
        .passphrase
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty())
    {
        parse_opts.allow_encrypted_preview_without_passphrase = false;
    }
    let src_clone = source.clone();
    // Share the single Arc<Vec<u8>> buffer with blocking parser without cloning the archive in memory.
    let bytes_for_parse = std::sync::Arc::clone(&raw_bytes);
    let archive = match tokio::task::spawn_blocking(move || {
        parse_source_archive(&src_clone, &bytes_for_parse, &parse_opts)
    })
    .await
    {
        Ok(Ok(a)) => a,
        Ok(Err(e)) => {
            slot_guard.release_now().await;
            let msg = e.to_string();
            return Err(if super::parsers::is_online_limit_err_msg(&msg) {
                online_limit_err(msg)
            } else if msg.contains("import_memory_budget_exceeded") {
                ApiError::service_unavailable(
                    "import_memory_budget_exceeded",
                    "归档解压后内存占用超出服务器解析预算上限，请稍后重试或改用 CLI 导入",
                    10,
                )
            } else if msg.contains("archive_bomb_detected") {
                bad_req("import_archive_bomb", msg)
            } else if msg.contains("path traversal") {
                bad_req("import_path_traversal", msg)
            } else if msg.contains("passphrase") || msg.contains("decryption") {
                bad_req("import_bad_passphrase", msg)
            } else {
                bad_req("import_archive_invalid", msg)
            });
        }
        Err(e) => {
            slot_guard.release_now().await;
            return Err(ApiError::Internal(e.into()));
        }
    };

    if let Err(err) = storage.put(&staged_key, &raw_bytes).await {
        slot_guard.release_now().await;
        return Err(err.into());
    }
    drop(raw_bytes);

    let init_opts = json!({
        "team_filter": team_filter_c,
        "zulip_topic_mode": zulip_mode_c,
    });

    if let Err(err) = sqlx::query(
        "UPDATE data_import_jobs
         SET options_json = $2,
             total_channels = $3,
             total_users = $4,
             total_messages = $5,
             total_files = $6,
             warnings = $7
         WHERE id = $1 AND status = 'staging'",
    )
    .bind(job_id)
    .bind(init_opts)
    .bind(archive.channels.len() as i64)
    .bind(archive.users.len() as i64)
    .bind(archive.messages.len() as i64)
    .bind(archive.files.len() as i64)
    .bind(json!(archive.warnings))
    .execute(&state.db)
    .await
    {
        slot_guard.release_now().await;
        return Err(err.into());
    }

    let mut job = match get_import_job_raw(&state.db, job_id).await {
        Ok(Some(j)) => j,
        Ok(None) => {
            slot_guard.release_now().await;
            return Err(ApiError::NotFound);
        }
        Err(err) => {
            slot_guard.release_now().await;
            return Err(err);
        }
    };
    job.status = "previewed".to_string();
    job.stage = "parsing".to_string();
    job.progress_detail = Some("previewed".to_string());
    let quota = ImportQuotaPolicy::from_state(&state);
    let (preview, preview_dto_guard) = match build_dry_run_preview(
        &state.db,
        workspace_id,
        job,
        &archive,
        team_filter_c,
        zulip_mode_c,
        Some(&quota),
    )
    .await
    {
        Ok(p) => p,
        Err(err) => {
            slot_guard.release_now().await;
            return Err(err);
        }
    };
    // Release parsed `NormalizedArchive` and its SpoolBudget guards BEFORE serializing preview JSON
    // and reserve the serialized JSON payload explicitly (X-86e3548259).
    drop(archive);
    let est_json_bytes = preview_dto_guard
        .as_ref()
        .map_or(4096, |g| g.reserved_bytes())
        .saturating_mul(2)
        .max(4096);
    let mut json_mem_guard = match state.import_memory_budget.try_reserve(est_json_bytes) {
        Some(g) => g,
        None => {
            slot_guard.release_now().await;
            return Err(ApiError::service_unavailable(
                "import_memory_budget_exceeded",
                "当前服务器导入预检内存预算已满，请稍后重试或改用 CLI 导入",
                10,
            ));
        }
    };
    let preview_json_str = serde_json::to_string(&preview).unwrap_or_else(|_| "{}".into());
    let warnings_json_str =
        serde_json::to_string(&preview.warnings).unwrap_or_else(|_| "[]".into());
    let actual_json_bytes = (preview_json_str.len() + warnings_json_str.len()) as u64;
    if actual_json_bytes > est_json_bytes
        && !json_mem_guard.try_grow(actual_json_bytes - est_json_bytes)
    {
        drop(preview_json_str);
        drop(warnings_json_str);
        drop(json_mem_guard);
        slot_guard.release_now().await;
        return Err(ApiError::service_unavailable(
            "import_memory_budget_exceeded",
            "当前服务器导入预检内存预算已满，请稍后重试或改用 CLI 导入",
            10,
        ));
    }
    match sqlx::query(
        "UPDATE data_import_jobs
         SET status = 'previewed',
             stage = 'parsing',
             progress_detail = 'previewed',
             preview_json = $2::jsonb,
             warnings = $3::jsonb
         WHERE id = $1 AND status = 'staging'",
    )
    .bind(job_id)
    .bind(&preview_json_str)
    .bind(&warnings_json_str)
    .execute(&state.db)
    .await
    {
        Ok(res) if res.rows_affected() == 1 => {
            slot_guard.disarm();
        }
        Ok(_) => {
            drop(preview_json_str);
            drop(warnings_json_str);
            drop(json_mem_guard);
            slot_guard.release_now().await;
            return Err(ApiError::conflict(
                "import_staging_expired",
                "导入预检暂存槽位已失效，请重新上传",
            ));
        }
        Err(err) => {
            drop(preview_json_str);
            drop(warnings_json_str);
            drop(json_mem_guard);
            slot_guard.release_now().await;
            return Err(err.into());
        }
    }
    drop(preview_json_str);
    drop(warnings_json_str);
    drop(json_mem_guard);
    drop(preview_dto_guard);

    audit::log(
        &state.db,
        Some(workspace_id),
        Some(actor_id),
        "workspace.import.previewed",
        "import_job",
        job_id.to_string(),
        json!({
            "source": source,
            "file_name": safe_fname,
            "channels": preview.channels.len(),
            "members": preview.members.len(),
            "messages": preview.total_messages,
            "files": preview.total_files,
        }),
        ip,
    )
    .await;

    Ok(preview)
}

pub async fn repreview_import(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    req: PreviewImportRequest,
) -> ApiResult<ImportPreviewResponse> {
    let (mut job, okey, loc, _, saved_opts) =
        authorize_import_job(&state.db, job_id, actor_id).await?;
    if job.status != "previewed" {
        return Err(ApiError::conflict(
            "import_already_started",
            "该导入任务已开始执行或已结束，无法重新预检",
        ));
    }
    let _parse_permit = state
        .import_parse_semaphore
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            ApiError::service_unavailable(
                "import_server_busy",
                "当前服务器正在解析其他大型导入归档，请稍后重试",
                5,
            )
        })?;
    let key = okey.ok_or(ApiError::NotFound)?;
    let storage = state.resolve_storage_for_location(&loc).await?;
    let expected_sz = storage
        .head_object(&key)
        .await
        .ok()
        .flatten()
        .map(|h| h.size)
        .unwrap_or_else(|| job.file_size_bytes.max(1) as u64);
    let mem_guard = state
        .import_memory_budget
        .try_reserve(expected_sz.max(1))
        .ok_or_else(|| {
            ApiError::service_unavailable(
                "import_memory_budget_exceeded",
                "当前服务器导入解析内存预算已满，请稍后重试或改用 CLI 导入",
                10,
            )
        })?;
    let raw_bytes = storage.get(&key).await.map_err(|_| ApiError::NotFound)?;
    let src = job.source.clone();
    let team_filter_c = req.team_filter.clone();
    // Preserve previously saved zulip_topic_mode when repreview omits it (e.g., resuming/unlocking preview).
    let effective_zulip_mode = req.zulip_topic_mode.or_else(|| {
        saved_opts
            .get("zulip_topic_mode")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    });
    let zulip_mode_c = effective_zulip_mode.clone();
    let has_pass = req
        .passphrase
        .as_deref()
        .is_some_and(|p| !p.trim().is_empty());
    let parse_opts = ParseOptions {
        team_filter: req.team_filter,
        zulip_topic_mode: effective_zulip_mode,
        passphrase: req.passphrase,
        allow_encrypted_preview_without_passphrase: !has_pass,
        limits: super::parsers::ArchiveReadLimits::online(state.import_memory_budget.clone()),
    };
    let archive =
        tokio::task::spawn_blocking(move || parse_source_archive(&src, &raw_bytes, &parse_opts))
            .await
            .map_err(|e| ApiError::Internal(e.into()))?
            .map_err(|e| {
                let msg = e.to_string();
                if super::parsers::is_online_limit_err_msg(&msg) {
                    online_limit_err(msg)
                } else if msg.contains("import_memory_budget_exceeded") {
                    ApiError::service_unavailable(
                        "import_memory_budget_exceeded",
                        "归档解压后内存占用超出服务器解析预算上限，请稍后重试或改用 CLI 导入",
                        10,
                    )
                } else if msg.contains("passphrase") || msg.contains("decryption") {
                    bad_req("import_bad_passphrase", msg)
                } else {
                    bad_req("import_archive_invalid", msg)
                }
            })?;

    let total_channels = archive.channels.len() as i64;
    let total_users = archive.users.len() as i64;
    let total_messages = archive.messages.len() as i64;
    let total_files = archive.files.len() as i64;
    job.total_channels = total_channels;
    job.total_users = total_users;
    job.total_messages = total_messages;
    job.total_files = total_files;
    job.warnings = archive.warnings.clone();

    let preview_opts = json!({
        "team_filter": team_filter_c,
        "zulip_topic_mode": zulip_mode_c,
    });
    let workspace_id = job.workspace_id;
    let quota = ImportQuotaPolicy::from_state(state);
    let (preview, preview_dto_guard) = build_dry_run_preview(
        &state.db,
        workspace_id,
        job,
        &archive,
        team_filter_c,
        zulip_mode_c,
        Some(&quota),
    )
    .await?;
    drop(archive);
    drop(mem_guard);
    let est_json_bytes = preview_dto_guard
        .as_ref()
        .map_or(4096, |g| g.reserved_bytes())
        .saturating_mul(2)
        .max(4096);
    let mut json_mem_guard = state
        .import_memory_budget
        .try_reserve(est_json_bytes)
        .ok_or_else(|| {
            ApiError::service_unavailable(
                "import_memory_budget_exceeded",
                "当前服务器导入预检内存预算已满，请稍后重试或改用 CLI 导入",
                10,
            )
        })?;
    let preview_json_str = serde_json::to_string(&preview).unwrap_or_else(|_| "{}".into());
    let warnings_json_str =
        serde_json::to_string(&preview.warnings).unwrap_or_else(|_| "[]".into());
    let actual_json_bytes = (preview_json_str.len() + warnings_json_str.len()) as u64;
    if actual_json_bytes > est_json_bytes
        && !json_mem_guard.try_grow(actual_json_bytes - est_json_bytes)
    {
        return Err(ApiError::service_unavailable(
            "import_memory_budget_exceeded",
            "当前服务器导入预检内存预算已满，请稍后重试或改用 CLI 导入",
            10,
        ));
    }
    let upd = sqlx::query(
        "UPDATE data_import_jobs
         SET total_channels = $2,
             total_users = $3,
             total_messages = $4,
             total_files = $5,
             options_json = $6,
             preview_json = $7::jsonb,
             warnings = $8::jsonb
         WHERE id = $1 AND status = 'previewed'",
    )
    .bind(job_id)
    .bind(total_channels)
    .bind(total_users)
    .bind(total_messages)
    .bind(total_files)
    .bind(&preview_opts)
    .bind(&preview_json_str)
    .bind(&warnings_json_str)
    .execute(&state.db)
    .await?;
    drop(preview_json_str);
    drop(warnings_json_str);
    drop(json_mem_guard);
    drop(preview_dto_guard);
    if upd.rows_affected() == 0 {
        return Err(ApiError::conflict(
            "import_already_started",
            "该导入任务已开始执行或已结束，无法重新预检",
        ));
    }
    Ok(preview)
}

// ============================================================================
// Start & Async Streaming Execution
// ============================================================================

pub async fn start_import_job(
    state: AppState,
    job_id: Uuid,
    actor_id: Uuid,
    mut req: StartImportRequest,
    ip: Option<String>,
) -> ApiResult<ImportJobDto> {
    let (job, okey, loc, role, saved_opts) =
        authorize_import_job(&state.db, job_id, actor_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, job.workspace_id).await?;
    // Enforce Owner-only restriction for DM imports on backend (#07).
    if req.include_direct_messages && role != "owner" {
        return Err(ApiError::Forbidden);
    }
    // Bind omitted team_filter / zulip_topic_mode to last confirmed preview options (#11).
    if req.team_filter.is_none()
        && let Some(tf) = saved_opts
            .get("team_filter")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        req.team_filter = Some(tf.to_string());
    }
    if req.zulip_topic_mode.is_none()
        && let Some(zm) = saved_opts
            .get("zulip_topic_mode")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
    {
        req.zulip_topic_mode = Some(zm.to_string());
    }

    let key = okey.ok_or(ApiError::NotFound)?;

    // Never persist secret slack_token or passphrase in options_json!
    let sanitized_opts = json!({
        "team_filter": req.team_filter,
        "zulip_topic_mode": req.zulip_topic_mode,
        "include_direct_messages": req.include_direct_messages,
        "preserve_threads_reactions_pins": req.preserve_threads_reactions_pins,
        "silent_import": req.silent_import,
        "channel_overrides_count": req.channel_overrides.len(),
        "member_overrides_count": req.member_overrides.len(),
    });

    // Serialize per-workspace concurrency check and atomically claim job (#16) without blocking FK children.
    let mut tx = state.db.begin().await?;
    let ws_suspended: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR NO KEY UPDATE")
            .bind(job.workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_suspended.is_some() {
        return Err(ApiError::Forbidden);
    }
    // X-0419acb4f7 & X-28c82daa66: re-verify workspace writable and actor role + DM/OarChat
    // owner restriction under workspace lock immediately before claiming the job.
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, job.workspace_id).await?;
    let locked_role = require_import_permission_in_tx(
        &mut tx,
        job.workspace_id,
        actor_id,
        &job.source,
        req.include_direct_messages,
    )
    .await?;
    if locked_role != "owner" && job.requested_by != actor_id {
        let locked_preview: Option<Value> =
            sqlx::query_scalar("SELECT preview_json FROM data_import_jobs WHERE id = $1")
                .bind(job_id)
                .fetch_optional(&mut *tx)
                .await?
                .flatten();
        if preview_has_dms(locked_preview.as_ref()) {
            return Err(ApiError::Forbidden);
        }
    }
    let active: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM data_import_jobs WHERE workspace_id = $1 AND status IN ('queued', 'running')",
    )
    .bind(job.workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if active >= 2 {
        return Err(ApiError::conflict(
            "import_in_progress",
            "当前工作区已有正在执行的导入任务，请稍候再试",
        ));
    }
    let claimed: Option<Uuid> = sqlx::query_scalar(
        "UPDATE data_import_jobs SET status = 'queued', progress_pct = 5, stage = 'parsing', progress_detail = 'queued', options_json = $2 WHERE id = $1 AND status = 'previewed' RETURNING id",
    )
    .bind(job_id)
    .bind(sanitized_opts)
    .fetch_optional(&mut *tx)
    .await?;
    if claimed.is_none() {
        return Err(ApiError::conflict(
            "import_already_started",
            "该导入任务已经开始执行或已结束",
        ));
    }
    tx.commit().await?;

    audit::log(
        &state.db,
        Some(job.workspace_id),
        Some(actor_id),
        "workspace.import.started",
        "import_job",
        job_id.to_string(),
        json!({
            "source": job.source,
            "file_name": job.file_name,
            "include_direct_messages": req.include_direct_messages,
        }),
        ip.clone(),
    )
    .await;

    let out = get_import_job_raw(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let runner_state = state.clone();
    tokio::spawn(async move {
        if let Err(err) = run_staged_import_job(
            runner_state.clone(),
            job_id,
            job.workspace_id,
            actor_id,
            job.source,
            key,
            job.file_size_bytes,
            loc,
            req,
            ip,
        )
        .await
        {
            tracing::warn!(?err, %job_id, "workspace import job failed");
            let msg: String = err.to_string().chars().take(400).collect();
            let _ = sqlx::query(
                "UPDATE data_import_jobs SET status = 'failed', stage = 'failed', error_message = $2, completed_at = now() WHERE id = $1 AND status IN ('queued', 'running')",
            )
            .bind(job_id)
            .bind(msg)
            .execute(&runner_state.db)
            .await;
        }
    });
    Ok(out)
}

async fn is_import_canceled(pool: &PgPool, job_id: Uuid) -> Result<bool> {
    let st: Option<String> =
        sqlx::query_scalar("SELECT status FROM data_import_jobs WHERE id = $1")
            .bind(job_id)
            .fetch_optional(pool)
            .await?;
    Ok(st.as_deref() == Some("canceled"))
}

async fn update_import_stage<'e, E>(
    executor: E,
    job_id: Uuid,
    pct: i32,
    stage: &str,
    detail: &str,
) -> Result<()>
where
    E: sqlx::Executor<'e, Database = sqlx::Postgres>,
{
    sqlx::query(
        "UPDATE data_import_jobs SET status = 'running', started_at = COALESCE(started_at, now()), progress_pct = $2, stage = $3, progress_detail = $4 WHERE id = $1 AND status IN ('queued', 'running')",
    )
    .bind(job_id)
    .bind(pct.clamp(0, 99))
    .bind(stage)
    .bind(detail)
    .execute(executor)
    .await?;
    Ok(())
}

/// Strictly allowlist Slack's own HTTPS file-serving domains before sending a Slack Bot Token (#02).
pub(crate) fn is_allowed_slack_token_host(url: &reqwest::Url) -> bool {
    if url.scheme() != "https" || !matches!(url.port(), None | Some(443)) {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    h == "files.slack.com" || h == "files-origin.slack.com" || h.ends_with(".slack-edge.com")
}

/// Strictly allowlist platform CDN hosts permitted for remote attachment prefetch (#6).
pub(crate) fn is_allowed_remote_attachment_host(source: &str, url: &reqwest::Url) -> bool {
    if url.scheme() != "https" || !matches!(url.port(), None | Some(443)) {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    let h = host.trim_end_matches('.').to_ascii_lowercase();
    match source {
        "slack" => is_allowed_slack_token_host(url),
        "discord" => h == "cdn.discordapp.com" || h == "media.discordapp.net",
        _ => false,
    }
}

/// Build a hardened HTTP client pinned strictly to pre-validated public socket addresses
/// with system proxy disabled and redirects disabled (prevents DNS rebinding & proxy SSRF).
pub(crate) fn build_pinned_attachment_client(
    host: &str,
    addrs: &[std::net::SocketAddr],
) -> Result<reqwest::Client> {
    let bare_host = host.trim_matches(['[', ']']);
    ensure!(
        !addrs.is_empty(),
        "DNS returned no validated IP addresses for `{bare_host}`"
    );
    for sa in addrs {
        ensure!(
            !is_forbidden_ip(sa.ip()),
            "SSRF policy blocked resolved private IP `{}` for `{bare_host}`",
            sa.ip()
        );
    }
    Ok(reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .no_proxy()
        .connect_timeout(std::time::Duration::from_secs(10))
        .timeout(std::time::Duration::from_secs(20))
        .resolve_to_addrs(bare_host, addrs)
        .build()?)
}

async fn fetch_remote_attachment_ssrf_safe(
    source: &str,
    raw_url: &str,
    slack_token: Option<&str>,
    max_file_bytes: i64,
    remaining_budget: &mut i64,
    memory_budget: Option<&Arc<crate::state::SpoolBudget>>,
) -> Result<(Vec<u8>, Option<crate::state::SpoolReservation>)> {
    const MAX_REDIRECT_HOPS: usize = 5;
    let effective_limit = max_file_bytes.min(*remaining_budget).max(0);
    ensure!(
        effective_limit > 0,
        "remote attachment batch byte budget exceeded"
    );

    let mut cur_url = validate_remote_attachment_url(raw_url)?;
    let mut final_resp = None;
    for hop in 0..=MAX_REDIRECT_HOPS {
        ensure!(
            is_allowed_remote_attachment_host(source, &cur_url),
            "SSRF policy blocks remote attachment host `{}` for source `{source}`",
            cur_url.host_str().unwrap_or("")
        );
        let host = cur_url.host_str().context("missing host")?;
        let bare_host = host.trim_matches(['[', ']']);
        let port = 443u16;
        let resolved = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::net::lookup_host((bare_host, port)),
        )
        .await
        .with_context(|| format!("DNS resolution timed out for `{bare_host}`"))?
        .with_context(|| format!("DNS resolution failed for `{bare_host}`"))?;
        let addrs: Vec<std::net::SocketAddr> = resolved.collect();
        ensure!(
            !addrs.is_empty(),
            "DNS returned no IP addresses for `{bare_host}`"
        );

        // Pin connection to validated public socket addresses & disable system proxies (no DNS rebinding).
        let client = build_pinned_attachment_client(bare_host, &addrs)?;
        let mut req = client.get(cur_url.clone());
        // Attach Slack Bot Token ONLY for Slack source AND allowlisted Slack file domains (#02).
        if source == "slack"
            && is_allowed_slack_token_host(&cur_url)
            && let Some(tok) = slack_token.map(str::trim).filter(|s| !s.is_empty())
        {
            req = req.bearer_auth(tok);
        }
        let resp = req.send().await?;
        if resp.status().is_redirection() {
            ensure!(
                hop < MAX_REDIRECT_HOPS,
                "remote attachment exceeded maximum redirect hops ({MAX_REDIRECT_HOPS})"
            );
            let loc = resp
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .context("remote attachment redirect missing Location header")?;
            ensure!(
                loc.len() <= MAX_REMOTE_ATTACHMENT_URL_BYTES,
                "remote attachment redirect Location exceeds maximum allowed length"
            );
            let next_url = cur_url
                .join(loc)
                .map_err(|_| anyhow::anyhow!("invalid redirect Location"))?;
            cur_url = validate_remote_attachment_url(next_url.as_str())?;
            continue;
        }
        ensure!(
            resp.status().is_success(),
            "remote attachment returned HTTP {}",
            resp.status()
        );
        final_resp = Some(resp);
        break;
    }

    let mut resp = final_resp.context("remote attachment redirect loop terminated unexpectedly")?;
    let mut mem_guard = match memory_budget {
        Some(b) => Some(
            b.try_reserve(0)
                .ok_or_else(|| anyhow::anyhow!("import_memory_budget_exceeded"))?,
        ),
        None => None,
    };
    let effective_limit_usize = usize::try_from(effective_limit).unwrap_or(usize::MAX);
    let mut reserved_bytes: usize = 0;
    let mut out = Vec::new();
    if let Some(cl) = resp.content_length() {
        ensure!(
            cl as i64 <= effective_limit,
            "remote attachment exceeds allowed byte limit"
        );
        let cl_usize = usize::try_from(cl).context("remote attachment size overflow")?;
        if cl_usize > 0 {
            if let Some(ref mut g) = mem_guard {
                ensure!(g.try_grow(cl), "import_memory_budget_exceeded");
            }
            reserved_bytes = cl_usize;
            out.try_reserve_exact(cl_usize)
                .map_err(|_| anyhow::anyhow!("import_memory_budget_exceeded"))?;
            let actual_cap = out.capacity();
            if actual_cap > reserved_bytes {
                let delta = (actual_cap - reserved_bytes) as u64;
                if let Some(ref mut g) = mem_guard {
                    ensure!(g.try_grow(delta), "import_memory_budget_exceeded");
                }
                reserved_bytes = actual_cap;
            }
        }
    }
    // Stream chunks with strict cumulative limit AND reserve BOTH `out.capacity()` and any
    // transient `old_cap + new_cap` reallocation peak in `import_memory_budget` BEFORE growing
    // `out`, so `Vec` capacity slack and realloc copies never bypass the shared budget (F-250b752d8b).
    while let Some(chunk) = resp.chunk().await? {
        *remaining_budget = (*remaining_budget).saturating_sub(chunk.len() as i64);
        let next_len = out
            .len()
            .checked_add(chunk.len())
            .context("remote attachment size overflow")?;
        ensure!(
            next_len as i64 <= effective_limit,
            "remote attachment exceeded allowed byte limit while streaming"
        );
        if next_len > out.capacity() {
            let old_cap = out.capacity();
            let target_cap = if old_cap == 0 {
                next_len.max(64 * 1024).min(effective_limit_usize)
            } else {
                old_cap
                    .saturating_add(old_cap / 2)
                    .max(next_len)
                    .min(effective_limit_usize)
            };
            let peak_bytes = old_cap.saturating_add(target_cap);
            if peak_bytes > reserved_bytes {
                let delta = (peak_bytes - reserved_bytes) as u64;
                if let Some(ref mut g) = mem_guard {
                    ensure!(g.try_grow(delta), "import_memory_budget_exceeded");
                }
                reserved_bytes = peak_bytes;
            }
            out.try_reserve_exact(target_cap.saturating_sub(out.len()))
                .map_err(|_| anyhow::anyhow!("import_memory_budget_exceeded"))?;
            let actual_cap = out.capacity();
            if actual_cap > reserved_bytes {
                let delta = (actual_cap - reserved_bytes) as u64;
                if let Some(ref mut g) = mem_guard {
                    ensure!(g.try_grow(delta), "import_memory_budget_exceeded");
                }
                reserved_bytes = actual_cap;
            } else if actual_cap < reserved_bytes {
                if let Some(ref mut g) = mem_guard {
                    g.shrink_to(actual_cap as u64);
                }
                reserved_bytes = actual_cap;
            }
        }
        out.extend_from_slice(&chunk);
    }
    // Keep `mem_guard` matched to actual allocated `out.capacity()` (not `out.len()`) until
    // the buffer is dropped so retained capacity slack remains charged to the shared budget.
    if let Some(ref mut g) = mem_guard {
        let cap_u64 = out.capacity() as u64;
        if cap_u64 < g.reserved_bytes() {
            g.shrink_to(cap_u64);
        }
    }
    Ok((out, mem_guard))
}

#[allow(clippy::too_many_arguments)]
async fn run_staged_import_job(
    state: AppState,
    job_id: Uuid,
    workspace_id: Uuid,
    actor_id: Uuid,
    source: String,
    staged_key: String,
    staged_size_bytes: i64,
    staged_loc: FileStorageLocation,
    req: StartImportRequest,
    ip: Option<String>,
) -> Result<()> {
    update_import_stage(&state.db, job_id, 10, "parsing", "parsing_archive").await?;
    let staged_storage = state.resolve_storage_for_location(&staged_loc).await?;
    let archive = {
        // Hold the global parse permit ONLY for the parse phase (released at the end of this
        // block). Execution must not hold it: upload/repreview `try_acquire` the same semaphore
        // and would otherwise be starved server-wide by long-running imports. Memory stays
        // bounded after parsing because `NormalizedArchive` keeps its own `SpoolBudget`
        // reservations alive and remote prefetches reserve per-file budget.
        let _parse_permit = state
            .import_parse_semaphore
            .clone()
            .acquire_owned()
            .await
            .context("import parse semaphore closed")?;
        let head = staged_storage
            .head_object(&staged_key)
            .await
            .context("failed to stat staged import archive")?
            .context("staged import archive missing")?;
        let expected_sz = head.size.max(staged_size_bytes.max(1) as u64).max(1);
        let mut mem_guard = None;
        for attempt in 0..10 {
            if let Some(g) = state.import_memory_budget.try_reserve(expected_sz) {
                mem_guard = Some(g);
                break;
            }
            if is_import_canceled(&state.db, job_id).await? {
                return Ok(());
            }
            if attempt < 9 {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
        }
        let _mem_guard = mem_guard.context("import memory budget exhausted; retry later")?;
        let raw_bytes = staged_storage
            .get(&staged_key)
            .await
            .context("staged import archive missing")?;
        ensure!(
            (raw_bytes.len() as u64) <= expected_sz.saturating_add(4096),
            "staged import archive size exceeded reserved memory budget"
        );
        let src_c = source.clone();
        let parse_opts = ParseOptions {
            team_filter: req.team_filter.clone(),
            zulip_topic_mode: req.zulip_topic_mode.clone(),
            passphrase: req.passphrase.clone(),
            allow_encrypted_preview_without_passphrase: false,
            limits: super::parsers::ArchiveReadLimits::online(state.import_memory_budget.clone()),
        };
        tokio::task::spawn_blocking(move || parse_source_archive(&src_c, &raw_bytes, &parse_opts))
            .await??
    };

    let active_loc = state.active_storage_location();
    let active_storage = state.resolve_storage_for_location(&active_loc).await?;
    let quota = ImportQuotaPolicy::from_state(&state);
    let stats = execute_normalized_import(
        &state.db,
        active_storage.as_ref(),
        Some(&active_loc),
        job_id,
        workspace_id,
        actor_id,
        &archive,
        &req,
        Some(&quota),
        true,
    )
    .await?;

    // Only clear staged object_key once storage deletion actually succeeds (#19).
    if staged_storage.delete(&staged_key).await.is_ok() {
        let _ = sqlx::query("UPDATE data_import_jobs SET object_key = NULL WHERE id = $1")
            .bind(job_id)
            .execute(&state.db)
            .await;
    }

    if is_import_canceled(&state.db, job_id).await? {
        return Ok(());
    }

    audit::log(
        &state.db,
        Some(workspace_id),
        Some(actor_id),
        "workspace.import.completed",
        "import_job",
        job_id.to_string(),
        json!({
            "source": source,
            "imported_channels": stats.imported_channels,
            "merged_channels": stats.merged_channels,
            "imported_messages": stats.imported_messages,
            "imported_files": stats.imported_files,
            "skipped_files": stats.skipped_files,
        }),
        ip,
    )
    .await;

    Ok(())
}

#[derive(Debug, Clone, Default)]
pub struct ImportExecutionStats {
    pub total_channels: i64,
    pub imported_channels: i64,
    pub merged_channels: i64,
    pub total_users: i64,
    pub matched_users: i64,
    pub placeholder_users: i64,
    pub total_messages: i64,
    pub imported_messages: i64,
    pub imported_threads: i64,
    pub total_files: i64,
    pub imported_files: i64,
    pub skipped_files: i64,
    pub created_channel_ids: Vec<Uuid>,
    pub merged_channel_ids: Vec<Uuid>,
    pub warnings: Vec<String>,
    pub skipped_items: Vec<ImportSkippedItemDto>,
}

fn deterministic_id(workspace_id: Uuid, source: &str, kind: &str, key: &str) -> Uuid {
    let mut h = Sha256::new();
    h.update(workspace_id.as_bytes());
    h.update(b":oarchat-import:");
    h.update(source.as_bytes());
    h.update(b":");
    h.update(kind.as_bytes());
    h.update(b":");
    h.update(key.as_bytes());
    let digest = h.finalize();
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x50;
    b[8] = (b[8] & 0x3f) | 0x80;
    Uuid::from_bytes(b)
}

fn estimate_json_value_bytes_engine(v: &Value) -> u64 {
    match v {
        Value::Null | Value::Bool(_) | Value::Number(_) => 48,
        Value::String(s) => 72u64.saturating_add(s.len() as u64),
        Value::Array(xs) => xs.iter().fold(72u64, |acc, x| {
            acc.saturating_add(estimate_json_value_bytes_engine(x))
        }),
        Value::Object(m) => m.iter().fold(112u64, |acc, (k, val)| {
            acc.saturating_add(112)
                .saturating_add(k.len() as u64)
                .saturating_add(estimate_json_value_bytes_engine(val))
        }),
    }
}

fn estimate_setup_maps_bytes(archive: &NormalizedArchive) -> u64 {
    // Borrowed-key HashMap table overhead + cloned mime strings (X-60e585ee87).
    let users_map = (archive.users.len() as u64).saturating_mul(128);
    let chs_map = (archive.channels.len() as u64).saturating_mul(128);
    let cats_map = (archive.categories.len() as u64).saturating_mul(96);
    let files_map = (archive.files.len() as u64).saturating_mul(224);
    users_map
        .saturating_add(chs_map)
        .saturating_add(cats_map)
        .saturating_add(files_map)
}

fn estimate_message_clone_bytes(
    m: &NormalizedMessage,
    file_id_map: &HashMap<&str, (Uuid, Cow<'_, str>, String, i64)>,
    preserve_rxs: bool,
) -> u64 {
    let extra_bytes: u64 = m.extra_body.as_ref().map_or(0, |map| {
        map.iter().fold(96u64, |acc, (k, v)| {
            acc.saturating_add(112)
                .saturating_add(k.len() as u64)
                .saturating_add(estimate_json_value_bytes_engine(v))
        })
    });
    let att_bytes: u64 = m
        .attachments
        .iter()
        .filter_map(|a| file_id_map.get(a.file_source_id.as_str()))
        .map(|(_, name, mime, _)| {
            256u64
                .saturating_add(name.len() as u64)
                .saturating_add(mime.len() as u64)
        })
        .sum();
    let mention_bytes = (m.mention_source_user_ids.len() as u64).saturating_mul(48);
    let rx_bytes: u64 = if preserve_rxs {
        m.reactions
            .iter()
            .map(|r| 80u64.saturating_add(r.emoji.len() as u64))
            .sum()
    } else {
        0
    };
    let raw = 384u64
        .saturating_add(m.text.len() as u64)
        .saturating_add(extra_bytes)
        .saturating_add(att_bytes)
        .saturating_add(mention_bytes)
        .saturating_add(rx_bytes);
    // Cover both `ins_bodies` Values and SQLx JSONB serialization buffer.
    raw.saturating_mul(2)
}

enum BudgetReserveOutcome {
    Reserved(Option<crate::state::SpoolReservation>),
    Canceled,
}

async fn reserve_import_budget_with_retry(
    pool: &PgPool,
    job_id: Uuid,
    budget: Option<&Arc<crate::state::SpoolBudget>>,
    bytes: u64,
) -> Result<BudgetReserveOutcome> {
    let Some(b) = budget else {
        return Ok(BudgetReserveOutcome::Reserved(None));
    };
    if bytes == 0 {
        return Ok(BudgetReserveOutcome::Reserved(None));
    }
    for attempt in 0..10 {
        if let Some(g) = b.try_reserve(bytes) {
            return Ok(BudgetReserveOutcome::Reserved(Some(g)));
        }
        if is_import_canceled(pool, job_id).await? {
            return Ok(BudgetReserveOutcome::Canceled);
        }
        if attempt < 9 {
            tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        }
    }
    anyhow::bail!("import_memory_budget_exceeded: execution memory budget exhausted")
}

/// Computes remaining workspace storage quota and effective per-file size limit under
/// serialized workspace locking BEFORE fetching remote attachments or writing blobs (F-6a81e210d9).
async fn compute_remaining_workspace_storage_budget(
    pool: &PgPool,
    workspace_id: Uuid,
    qp: &ImportQuotaPolicy,
) -> Result<(i64, i64)> {
    let mut tx = pool.begin().await?;
    files::lock_workspace_for_storage_quota_tx(&mut tx, workspace_id)
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    let q_row = sqlx::query(
        "SELECT plan_tier, storage_quota_bytes, max_upload_bytes, extra_storage_packs, lifecycle_status
         FROM workspace_quotas WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?;
    let eff = match q_row {
        Some(r) => crate::billing::effective_workspace_quota_limits(
            &r.get::<String, _>("plan_tier"),
            &r.get::<String, _>("lifecycle_status"),
            &qp.plans,
            None,
            r.get::<Option<i64>, _>("storage_quota_bytes"),
            r.get::<Option<i64>, _>("max_upload_bytes"),
            None,
            r.get::<i32, _>("extra_storage_packs").max(0),
            qp.extra_storage_pack_gb,
            qp.global_max_file_bytes,
        ),
        None => crate::billing::effective_workspace_quota_limits(
            "free",
            "active",
            &qp.plans,
            None,
            None,
            None,
            None,
            0,
            qp.extra_storage_pack_gb,
            qp.global_max_file_bytes,
        ),
    };
    let used: i64 = sqlx::query_scalar(
        "SELECT ((SELECT COALESCE(SUM(obj_size), 0)::bigint FROM (SELECT MAX(size) AS obj_size FROM files WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now() OR (upload_started_at IS NOT NULL AND upload_started_at > now() - interval '15 minutes')) GROUP BY object_key, COALESCE(storage_backend, ''), COALESCE(storage_endpoint, ''), COALESCE(storage_bucket, '')) dedup_files) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM notebook_blobs WHERE workspace_id = $1 AND (uploaded_at IS NOT NULL OR presign_expires_at > now())) + (SELECT COALESCE(SUM(content_size_bytes), 0)::bigint FROM notebook_notes WHERE workspace_id = $1) + (SELECT COALESCE(SUM(size_bytes), 0)::bigint FROM support_attachments WHERE workspace_id = $1))::bigint",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    let remaining = eff.storage_quota_bytes.saturating_sub(used).max(0);
    let max_file = eff.max_upload_bytes.min(qp.global_max_file_bytes);
    Ok((remaining, max_file))
}

const IMPORT_CLEANUP_INTENT_TTL_SECS: u64 = 1800;
const IMPORT_CLEANUP_HEARTBEAT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(300);

/// Heartbeats pending write-ahead `deleted_storage_objects` cleanup leases for an in-flight
/// import so long attachment uploads never expire into `flush_deleted_storage_objects` before
/// Phase A commits. Only extends intents that still have >5 minutes of lease headroom so rows
/// already claimed by the background flusher are never resurrected.
async fn extend_import_cleanup_intents(pool: &PgPool, intent_ids: &[Uuid]) -> Result<()> {
    if intent_ids.is_empty() {
        return Ok(());
    }
    for chunk in intent_ids.chunks(500) {
        sqlx::query(
            "UPDATE deleted_storage_objects
             SET not_before = clock_timestamp() + interval '30 minutes'
             WHERE id = ANY($1)
               AND completed_at IS NULL
               AND not_before > clock_timestamp() + interval '5 minutes'",
        )
        .bind(chunk)
        .execute(pool)
        .await?;
    }
    Ok(())
}

async fn cleanup_uploaded_import_keys(
    pool: &PgPool,
    storage: &dyn Storage,
    keys: Vec<(String, Option<Uuid>)>,
) {
    for (k, intent_id) in keys {
        if storage.delete(&k).await.is_ok() {
            if let Some(iid) = intent_id {
                let _ = sqlx::query(
                    "DELETE FROM deleted_storage_objects WHERE id = $1 AND completed_at IS NULL",
                )
                .bind(iid)
                .execute(pool)
                .await;
            }
        } else if let Some(iid) = intent_id {
            let _ = sqlx::query(
                "UPDATE deleted_storage_objects SET not_before = now() WHERE id = $1 AND completed_at IS NULL",
            )
            .bind(iid)
            .execute(pool)
            .await;
        }
    }
}

/// Cleans up newly uploaded import blobs after Phase A already committed and rollback ran:
/// skips any key still referenced by a surviving `files` row (e.g. referenced by a live
/// post-import message or avatar), and marks matching pending `deleted_storage_objects` rows
/// completed once deleted from storage.
async fn cleanup_post_commit_import_keys(
    pool: &PgPool,
    storage: &dyn Storage,
    keys: Vec<(String, Option<Uuid>)>,
) {
    if keys.is_empty() {
        return;
    }
    let key_names: Vec<String> = keys.iter().map(|(k, _)| k.clone()).collect();
    let live_keys: HashSet<String> = match sqlx::query_scalar::<_, String>(
        "SELECT object_key FROM files WHERE object_key = ANY($1)",
    )
    .bind(&key_names)
    .fetch_all(pool)
    .await
    {
        Ok(rows) => rows.into_iter().collect(),
        Err(_) => return,
    };
    for (k, _) in keys {
        if live_keys.contains(&k) {
            continue;
        }
        let thumb_k = files::thumbnail_object_key(&k);
        if storage.delete(&k).await.is_ok() && storage.delete(&thumb_k).await.is_ok() {
            let _ = sqlx::query(
                "UPDATE deleted_storage_objects SET completed_at = now() WHERE object_key = $1 AND completed_at IS NULL",
            )
            .bind(&k)
            .execute(pool)
            .await;
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub async fn execute_normalized_import(
    pool: &PgPool,
    storage: &dyn Storage,
    storage_loc: Option<&FileStorageLocation>,
    job_id: Uuid,
    workspace_id: Uuid,
    actor_id: Uuid,
    archive: &NormalizedArchive,
    req: &StartImportRequest,
    quota: Option<&ImportQuotaPolicy>,
    finalize_job_in_tx: bool,
) -> Result<ImportExecutionStats> {
    let enforce_actor_auth = quota.is_some();
    if enforce_actor_auth {
        let role = require_import_permission(pool, workspace_id, actor_id, &archive.source)
            .await
            .map_err(|_| anyhow::anyhow!("import actor lost required workspace access"))?;
        ensure!(
            !req.include_direct_messages || role == "owner",
            "import actor lost owner role required for DM import"
        );
    }

    let mut stats = ImportExecutionStats {
        total_channels: archive.channels.len() as i64,
        total_users: archive.users.len() as i64,
        total_messages: archive.messages.len() as i64,
        total_files: archive.files.len() as i64,
        warnings: archive.warnings.clone(),
        ..Default::default()
    };

    let ch_overrides: HashMap<&str, &ImportChannelOverride> = req
        .channel_overrides
        .iter()
        .map(|o| (o.source_id.as_str(), o))
        .collect();
    let mem_overrides: HashMap<&str, &ImportMemberOverride> = req
        .member_overrides
        .iter()
        .map(|o| (o.source_id.as_str(), o))
        .collect();

    // Include stable source_instance_id in deterministic ID scope so independent source
    // instances (e.g. two Zulip realms) with overlapping local IDs never silently collide.
    let source_scope = if archive.source_instance_id.trim().is_empty() {
        archive.source.clone()
    } else {
        format!("{}:{}", archive.source, archive.source_instance_id.trim())
    };

    // Determine which channels are selected so we only fetch attachments referenced by selected channels.
    // Enforce consistent private, DM, and unverified-visibility protection across preview, HTTP, and CLI.
    let mut selected_channel_ids: HashSet<&str> = HashSet::new();
    for c in &archive.channels {
        if let Some(ov) = ch_overrides.get(c.source_id.as_str()) {
            if ov.selected && ov.action != "skip" {
                if c.kind == "direct" && !req.include_direct_messages {
                    continue;
                }
                selected_channel_ids.insert(c.source_id.as_str());
            }
        } else {
            let allow = !c.archived
                && ((c.kind == "public" && c.visibility_verified)
                    || (c.kind == "direct" && req.include_direct_messages));
            if allow {
                selected_channel_ids.insert(c.source_id.as_str());
            }
        }
    }

    let mut needed_file_ids: HashSet<&str> = HashSet::new();
    for m in &archive.messages {
        if selected_channel_ids.contains(m.channel_source_id.as_str()) {
            for a in &m.attachments {
                needed_file_ids.insert(a.file_source_id.as_str());
            }
        }
    }

    // 1. Pre-check workspace storage quota, then stream-fetch (if remote), hash, record a
    // write-ahead `deleted_storage_objects` crash-cleanup intent, and upload ONE attachment
    // at a time OUTSIDE the DB transaction (F-250b752d8b, F-6a81e210d9, #02, #6, #7, #21).
    let _ = update_import_stage(pool, job_id, 15, "syncing_files", "fetching_remote_files").await;
    let candidate_fids: Vec<Uuid> = archive
        .files
        .iter()
        .filter(|f| needed_file_ids.contains(f.source_id.as_str()))
        .map(|f| deterministic_id(workspace_id, &source_scope, "file", &f.source_id))
        .collect();
    let pre_existing_fids: HashSet<Uuid> = if candidate_fids.is_empty() {
        HashSet::new()
    } else {
        sqlx::query_scalar("SELECT id FROM files WHERE id = ANY($1)")
            .bind(&candidate_fids)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect()
    };

    let (mut remaining_ws_storage, max_file_bytes) = if let Some(qp) = quota {
        compute_remaining_workspace_storage_budget(pool, workspace_id, qp).await?
    } else {
        (i64::MAX, MAX_SINGLE_IMPORT_FILE_BYTES)
    };
    let mut remaining_remote_budget = MAX_TOTAL_REMOTE_IMPORT_BYTES;
    let mut remote_fetched_count = 0usize;
    let remote_deadline =
        tokio::time::Instant::now() + std::time::Duration::from_secs(MAX_REMOTE_FETCH_TOTAL_SECS);
    let cleanup_loc = storage_loc.cloned().unwrap_or(FileStorageLocation {
        backend: None,
        endpoint: None,
        bucket: None,
    });

    let mut uploaded_new_keys: Vec<(String, Option<Uuid>)> = Vec::new();
    let mut pending_intent_ids: Vec<Uuid> = Vec::new();
    let mut last_intent_heartbeat = tokio::time::Instant::now();
    let mut staged_file_uploads: HashMap<&str, (Uuid, String, String, i64, Option<Uuid>)> =
        HashMap::new();
    let mut pre_skipped_files: HashMap<&str, String> = HashMap::new();
    for f in &archive.files {
        let f_sid = f.source_id.as_str();
        if !needed_file_ids.contains(f_sid)
            || staged_file_uploads.contains_key(f_sid)
            || pre_skipped_files.contains_key(f_sid)
        {
            continue;
        }
        match is_import_canceled(pool, job_id).await {
            Ok(true) => {
                cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                return Ok(stats);
            }
            Ok(false) => {}
            Err(err) => {
                cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                return Err(err);
            }
        }
        if !pending_intent_ids.is_empty()
            && last_intent_heartbeat.elapsed() >= IMPORT_CLEANUP_HEARTBEAT_INTERVAL
        {
            if let Err(err) = extend_import_cleanup_intents(pool, &pending_intent_ids).await {
                cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                return Err(err);
            }
            last_intent_heartbeat = tokio::time::Instant::now();
        }
        let new_fid = deterministic_id(workspace_id, &source_scope, "file", f_sid);
        if pre_existing_fids.contains(&new_fid) {
            continue;
        }

        // Enforce remaining workspace storage quota BEFORE remote fetch and BEFORE storage.put (F-6a81e210d9).
        if quota.is_some() && remaining_ws_storage <= 0 {
            pre_skipped_files.insert(f_sid, "storage_quota_exceeded".into());
            continue;
        }

        #[derive(Clone)]
        enum StagedImportBlob {
            Shared(Arc<[u8]>),
            // Zero-copy wrapper over fetched `Vec<u8>` (avoids `Arc::<[u8]>::from(vec)` buffer
            // duplication AND enables zero-copy `Storage::put_bytes` on S3, F-250b752d8b).
            Owned(axum::body::Bytes),
        }
        impl StagedImportBlob {
            fn as_slice(&self) -> &[u8] {
                match self {
                    Self::Shared(b) => b.as_ref(),
                    Self::Owned(b) => b.as_ref(),
                }
            }
            fn len(&self) -> usize {
                self.as_slice().len()
            }
        }

        let (blob, remote_mem_guard): (StagedImportBlob, Option<crate::state::SpoolReservation>) =
            if let Some(ref b) = f.bytes {
                let b_sz = b.len() as i64;
                if b_sz > max_file_bytes {
                    pre_skipped_files.insert(f_sid, "exceeds_max_file_size".into());
                    continue;
                }
                if quota.is_some() && b_sz > remaining_ws_storage {
                    pre_skipped_files.insert(f_sid, "storage_quota_exceeded".into());
                    continue;
                }
                (StagedImportBlob::Shared(Arc::clone(b)), None)
            } else if let Some(ref url) = f.remote_url {
                if quota.is_some() && f.size > remaining_ws_storage {
                    pre_skipped_files.insert(f_sid, "storage_quota_exceeded".into());
                    continue;
                }
                if remote_fetched_count >= MAX_REMOTE_IMPORT_FILES {
                    pre_skipped_files
                        .insert(f_sid, "remote_attachment_count_limit_exceeded".into());
                    continue;
                }
                if tokio::time::Instant::now() >= remote_deadline {
                    pre_skipped_files
                        .insert(f_sid, "remote_attachment_time_budget_exceeded".into());
                    continue;
                }
                remote_fetched_count += 1;
                let fetch_cap = if quota.is_some() {
                    max_file_bytes.min(remaining_ws_storage)
                } else {
                    max_file_bytes
                };
                match fetch_remote_attachment_ssrf_safe(
                    &archive.source,
                    url,
                    req.slack_token.as_deref(),
                    fetch_cap,
                    &mut remaining_remote_budget,
                    quota.and_then(|q| q.memory_budget.as_ref()),
                )
                .await
                {
                    Ok((bytes, guard)) => (
                        StagedImportBlob::Owned(axum::body::Bytes::from(bytes)),
                        guard,
                    ),
                    Err(e) => {
                        pre_skipped_files.insert(f_sid, e.to_string());
                        continue;
                    }
                }
            } else {
                pre_skipped_files.insert(f_sid, "missing_attachment_binary".into());
                continue;
            };

        let blob_sz = blob.len() as i64;
        if let Some(qp) = quota
            && let Err(e) = files::validate_file_with_policy(
                &f.name,
                &f.mime,
                blob_sz,
                qp.global_max_file_bytes,
                &qp.blocked_extensions,
            )
        {
            drop(blob);
            drop(remote_mem_guard);
            pre_skipped_files.insert(f_sid, format!("file_policy_blocked: {e}"));
            continue;
        }
        if quota.is_some() && blob_sz > remaining_ws_storage {
            drop(blob);
            drop(remote_mem_guard);
            pre_skipped_files.insert(f_sid, "storage_quota_exceeded".into());
            continue;
        }

        let okey = imported_file_object_key(job_id, new_fid);
        let blob_for_hash = blob.clone();
        let checksum =
            match tokio::task::spawn_blocking(move || sha256_hex(blob_for_hash.as_slice())).await {
                Ok(c) => c,
                Err(e) => {
                    drop(blob);
                    drop(remote_mem_guard);
                    cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                    return Err(e.into());
                }
            };

        // Write-ahead crash-safety intent row BEFORE writing the object blob (F-6a81e210d9).
        let intent_id = match files::enqueue_storage_object_cleanup(
            pool,
            new_fid,
            &okey,
            &cleanup_loc,
            std::time::Duration::from_secs(IMPORT_CLEANUP_INTENT_TTL_SECS),
        )
        .await
        {
            Ok(iid) => Some(iid),
            Err(e) => {
                drop(blob);
                drop(remote_mem_guard);
                cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                return Err(anyhow::anyhow!("{e}"));
            }
        };

        let put_res = match blob {
            StagedImportBlob::Owned(b) => storage.put_bytes(&okey, b).await,
            StagedImportBlob::Shared(b) => storage.put(&okey, &b).await,
        };
        // Drop fetched blob (moved into `put_bytes` / dropped above) and its `import_memory_budget`
        // guard IMMEDIATELY after upload (F-250b752d8b).
        drop(remote_mem_guard);
        if let Err(e) = put_res {
            uploaded_new_keys.push((okey, intent_id));
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(e);
        }
        if quota.is_some() {
            remaining_ws_storage = remaining_ws_storage.saturating_sub(blob_sz);
        }
        if let Some(iid) = intent_id {
            pending_intent_ids.push(iid);
        }
        uploaded_new_keys.push((okey.clone(), intent_id));
        staged_file_uploads.insert(f_sid, (new_fid, okey, checksum, blob_sz, intent_id));
    }

    // 2. Map & provision users strictly within target workspace (#1, #7, #14, #15, #16).
    // Compute Argon2 placeholder password hash off Tokio async worker threads via semaphore.
    let _ = update_import_stage(pool, job_id, 25, "mapping_users", "mapping_users").await;
    let placeholder_hash = match crate::auth::hash_password_limited(&format!(
        "import-locked-{}",
        Uuid::new_v4()
    ))
    .await
    {
        Ok(h) => h,
        Err(e) => {
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(anyhow::anyhow!("{e}"));
        }
    };

    // Reserve lookup-map table & setup metadata bytes in `import_memory_budget` (X-60e585ee87).
    let setup_mem_guard = match reserve_import_budget_with_retry(
        pool,
        job_id,
        quota.and_then(|q| q.memory_budget.as_ref()),
        estimate_setup_maps_bytes(archive),
    )
    .await
    {
        Ok(BudgetReserveOutcome::Reserved(g)) => g,
        Ok(BudgetReserveOutcome::Canceled) => {
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Ok(stats);
        }
        Err(err) => {
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(err);
        }
    };

    // Refresh all pending write-ahead cleanup leases immediately before starting Phase A.
    if let Err(err) = extend_import_cleanup_intents(pool, &pending_intent_ids).await {
        cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
        return Err(err);
    }

    let mut unused_uploaded_keys: Vec<(String, Option<Uuid>)> = Vec::new();
    let mut tx = match pool.begin().await {
        Ok(tx) => tx,
        Err(e) => {
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(e.into());
        }
    };

    struct ImportSetupState<'a> {
        user_id_map: HashMap<&'a str, Uuid>,
        ch_id_map: HashMap<&'a str, Uuid>,
        file_id_map: HashMap<&'a str, (Uuid, Cow<'a, str>, String, i64)>,
    }

    // Phase A (short setup transaction): provision users/memberships, categories,
    // channels, and file metadata, then commit before chunked message batches so
    // neither `channels FOR UPDATE` row locks nor a single long-lived XID are held
    // across up to 200,000 imported messages (which would block live chat and freeze
    // PostgreSQL `pg_snapshot_xmin` for cross-tenant SIEM streaming).
    let setup_outcome: Result<Option<ImportSetupState<'_>>> = async {
        // Canonical lock order (`workspaces -> data_import_jobs`): lock target workspace row
        // with FOR NO KEY UPDATE BEFORE locking `data_import_jobs` FOR SHARE so concurrent
        // `start_import_job` / workspace offboarding transactions never AB-BA deadlock.
        let ws_suspended: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
            "SELECT suspended_at FROM workspaces WHERE id = $1 FOR NO KEY UPDATE",
        )
        .bind(workspace_id)
        .fetch_one(&mut *tx)
        .await?;
        if finalize_job_in_tx {
            let cur_status: Option<String> =
                sqlx::query_scalar("SELECT status FROM data_import_jobs WHERE id = $1 FOR SHARE")
                    .bind(job_id)
                    .fetch_optional(&mut *tx)
                    .await?;
            if !matches!(cur_status.as_deref(), Some("queued" | "running")) {
                return Ok(None);
            }
        }
        // Verify workspace is neither suspended nor read_only_frozen, and actor still
        // holds the required role (X-0419acb4f7, X-28c82daa66, #7).
        ensure!(ws_suspended.is_none(), "workspace is suspended");
        crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?;
        if enforce_actor_auth {
            require_import_permission_in_tx(
                &mut tx,
                workspace_id,
                actor_id,
                &archive.source,
                req.include_direct_messages,
            )
            .await
            .map_err(|_| anyhow::anyhow!("import actor lost required workspace access"))?;
        }

        // Scope user auto-matching & explicit target_user_id strictly to TARGET WORKSPACE members (#14)!
        let ws_existing_users = sqlx::query(
            "SELECT u.id, lower(u.email) AS email_l
             FROM users u
             JOIN memberships m ON m.user_id = u.id
             WHERE m.workspace_id = $1 AND u.deactivated_at IS NULL AND m.deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await?;
        let mut ws_email_to_uid: HashMap<String, Uuid> = HashMap::new();
        let mut ws_member_uid_set: HashSet<Uuid> = HashSet::new();
        for r in ws_existing_users {
            let id: Uuid = r.get("id");
            let em: String = r.get("email_l");
            ws_email_to_uid.insert(em, id);
            ws_member_uid_set.insert(id);
        }

        let mut user_id_map: HashMap<&str, Uuid> = HashMap::with_capacity(archive.users.len());
        for u in &archive.users {
            let ov = mem_overrides.get(u.source_id.as_str()).copied();
            let ov_action = ov.map(|o| o.action.as_str());
            // Honor explicit `placeholder` / `departed` override BEFORE attempting UUID/email matching (#16)!
            let allow_match = matches!(ov_action, None | Some("match"));
            let uid = if allow_match
                && let Some(target_id) = ov.and_then(|o| o.target_user_id)
                && ws_member_uid_set.contains(&target_id)
            {
                stats.matched_users += 1;
                target_id
            } else if allow_match
                && let Ok(parsed_id) = Uuid::parse_str(&u.source_id)
                && ws_member_uid_set.contains(&parsed_id)
            {
                stats.matched_users += 1;
                parsed_id
            } else if allow_match
                && let Some(ref em) = u.email
                && let Some(&existing_id) = ws_email_to_uid.get(&em.trim().to_ascii_lowercase())
            {
                stats.matched_users += 1;
                existing_id
            } else {
                let action = ov_action.unwrap_or(if u.deactivated || !u.is_member {
                    "departed"
                } else {
                    "placeholder"
                });
                let new_uid = deterministic_id(workspace_id, &source_scope, "user", &u.source_id);
                // Always isolate newly created placeholder/departed users behind a workspace-scoped
                // synthetic address; NEVER squat on unverified real external emails in global `users` (#1)!
                let email = format!(
                    "imported-{}-{}-{}@import.oarchat.local",
                    archive.source,
                    &workspace_id.simple().to_string()[..8],
                    &new_uid.simple().to_string()[..12]
                );

                let mut is_departed = action == "departed" || u.deactivated;
                // Enforce workspace seat quota before creating an active membership (#15).
                if !is_departed
                    && u.is_member
                    && let Some(qp) = quota
                    && db::enforce_workspace_seat_quota_in_tx(&mut tx, workspace_id, &qp.plans)
                        .await
                        .is_err()
                {
                    is_departed = true;
                    stats.skipped_items.push(ImportSkippedItemDto {
                        kind: "member".into(),
                        name: u.display_name.clone(),
                        reason: "seat_limit_exceeded_archived".into(),
                    });
                    stats.warnings.push(format!(
                        "Member `{}` imported as archived author because workspace seat limit was reached.",
                        u.display_name
                    ));
                }
                let deact_at = is_departed.then(Utc::now);

                let res = sqlx::query(
                    "INSERT INTO users (id, email, display_name, password_hash, title, deactivated_at)
                     VALUES ($1, $2, $3, $4, $5, $6)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(new_uid)
                .bind(&email)
                .bind(&u.display_name)
                .bind(&placeholder_hash)
                .bind(&u.title)
                .bind(deact_at)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    record_batch_item(&mut tx, job_id, "user", Some(new_uid), None).await?;
                    stats.placeholder_users += 1;
                }

                if !is_departed && u.is_member {
                    // External/imported archives must NEVER elevate workspace privileges above `member`.
                    // Source admin/owner roles are treated as migration metadata only; workspace Owners
                    // grant admin privileges through the normal authorization flow.
                    if matches!(u.role.as_str(), "owner" | "admin") {
                        stats.warnings.push(format!(
                            "Imported user `{}` as `member` (source `{}` role is not automatically elevated).",
                            u.display_name, u.role
                        ));
                    }
                    let mres = sqlx::query(
                        "INSERT INTO memberships (workspace_id, user_id, role) VALUES ($1, $2, 'member') ON CONFLICT (workspace_id, user_id) DO NOTHING",
                    )
                    .bind(workspace_id)
                    .bind(new_uid)
                    .execute(&mut *tx)
                    .await?;
                    if mres.rows_affected() > 0 {
                        record_batch_item(
                            &mut tx,
                            job_id,
                            "membership",
                            Some(new_uid),
                            Some(&workspace_id.to_string()),
                        )
                        .await?;
                        ws_member_uid_set.insert(new_uid);
                    }
                }
                new_uid
            };

            user_id_map.insert(u.source_id.as_str(), uid);
            if !u.username.is_empty() {
                user_id_map.entry(u.username.as_str()).or_insert(uid);
            }
        }

        // 3. Create Categories (e.g., Discord guild categories)
        // Must execute on `&mut *tx` (never a separate `pool` connection) because `tx`
        // holds `FOR SHARE` on `data_import_jobs(id = job_id)` until Phase A commits.
        update_import_stage(
            &mut *tx,
            job_id,
            35,
            "creating_channels",
            "creating_channels",
        )
        .await?;
        let mut category_id_by_name: HashMap<&str, Uuid> =
            HashMap::with_capacity(archive.categories.len());
        for (idx, cat) in archive.categories.iter().enumerate() {
            let existing_cat: Option<Uuid> = sqlx::query_scalar(
                "SELECT id FROM channel_categories WHERE user_id = $1 AND workspace_id = $2 AND name = $3",
            )
            .bind(actor_id)
            .bind(workspace_id)
            .bind(&cat.name)
            .fetch_optional(&mut *tx)
            .await?;
            let cid = if let Some(id) = existing_cat {
                id
            } else {
                let id = deterministic_id(
                    workspace_id,
                    &source_scope,
                    "cat",
                    &format!("{actor_id}:{}", cat.name),
                );
                let res = sqlx::query(
                    "INSERT INTO channel_categories (id, user_id, workspace_id, name, kind, sort_order)
                     VALUES ($1, $2, $3, $4, 'custom', $5)
                     ON CONFLICT (user_id, workspace_id, name) DO NOTHING",
                )
                .bind(id)
                .bind(actor_id)
                .bind(workspace_id)
                .bind(&cat.name)
                .bind(100 + idx as i32)
                .execute(&mut *tx)
                .await?;
                if res.rows_affected() > 0 {
                    record_batch_item(&mut tx, job_id, "category", Some(id), None).await?;
                }
                id
            };
            category_id_by_name.insert(cat.name.as_str(), cid);
        }

        // 4. Create / Merge Channels with strict visibility matching, workspace-scoped IDs,
        // participant validation, and full UNIQUE(workspace_id, name) + UNIQUE(workspace_id, dm_key) safety (H3).
        let existing_ch_rows =
            sqlx::query("SELECT id, name, kind, dm_key FROM channels WHERE workspace_id = $1")
                .bind(workspace_id)
                .fetch_all(&mut *tx)
                .await?;
        let mut all_ch_names_lower: HashSet<String> = HashSet::new();
        let mut ch_by_lower: HashMap<String, (Uuid, String)> = HashMap::new();
        let mut dm_by_key: HashMap<String, Uuid> = HashMap::new();
        for r in existing_ch_rows {
            let id: Uuid = r.get("id");
            let name: String = r.get("name");
            let kind: String = r.get("kind");
            let dmk: Option<String> = r.get("dm_key");
            let lower = name.to_ascii_lowercase();
            all_ch_names_lower.insert(lower.clone());
            if kind == "direct" {
                if let Some(k) = dmk {
                    dm_by_key.insert(k, id);
                }
            } else {
                ch_by_lower.insert(lower, (id, kind));
            }
        }

        let ws_active_members: Vec<Uuid> = sqlx::query_scalar(
            "SELECT m.user_id
             FROM memberships m
             JOIN users u ON u.id = m.user_id
             WHERE m.workspace_id = $1
               AND m.role <> 'guest'
               AND m.deactivated_at IS NULL
               AND u.deactivated_at IS NULL",
        )
        .bind(workspace_id)
        .fetch_all(&mut *tx)
        .await?;
        let ws_active_member_set: HashSet<Uuid> = ws_active_members.iter().copied().collect();

        let mut ch_id_map: HashMap<&str, Uuid> = HashMap::with_capacity(archive.channels.len());
        let mut newly_created_channels: HashSet<Uuid> = HashSet::new();
        let mut batch_added_ch_members: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
        for c in &archive.channels {
            if !selected_channel_ids.contains(c.source_id.as_str()) {
                stats.skipped_items.push(ImportSkippedItemDto {
                    kind: "channel".into(),
                    name: c.name.clone(),
                    reason: if c.kind == "direct" && !req.include_direct_messages {
                        "zero_peek_dm_excluded".into()
                    } else {
                        "unselected".into()
                    },
                });
                continue;
            }

            let kind_db = match c.kind.as_str() {
                "private" => "private",
                "direct" => "direct",
                _ => "public",
            };
            // Resolve explicit mapped participants; NEVER fallback-add actor_id to private/DM channels with 0 participants (#17)!
            let mut resolved_participants: Vec<Uuid> = Vec::new();
            for msrc in &c.member_source_ids {
                if let Some(&uid) = user_id_map.get(msrc.as_str())
                    && !resolved_participants.contains(&uid)
                {
                    resolved_participants.push(uid);
                }
            }
            if kind_db != "public" && resolved_participants.is_empty() {
                stats.skipped_items.push(ImportSkippedItemDto {
                    kind: "channel".into(),
                    name: c.name.clone(),
                    reason: "no_mapped_participants".into(),
                });
                stats.warnings.push(format!(
                    "Skipped restricted channel `{}` because no participants could be mapped from the archive.",
                    c.name
                ));
                continue;
            }

            let ov = ch_overrides.get(c.source_id.as_str()).copied();
            let existing_conflict = if kind_db == "direct" {
                None
            } else {
                ch_by_lower.get(&c.name.to_ascii_lowercase()).cloned()
            };
            let mut action = ov.map(|o| o.action.as_str()).unwrap_or(
                if let Some((_, ref ex_kind)) = existing_conflict {
                    if ex_kind == kind_db {
                        "merge"
                    } else {
                        "prefix"
                    }
                } else {
                    "create"
                },
            );
            if action == "skip" {
                stats.skipped_items.push(ImportSkippedItemDto {
                    kind: "channel".into(),
                    name: c.name.clone(),
                    reason: "skipped_by_user".into(),
                });
                continue;
            }

            // Refuse visibility-mismatched merges AND private merges whose participant sets differ!
            // Merging two private channels with different member sets would leak target history to source
            // members and imported history to existing target members.
            if action == "merge"
                && let Some((target_cid, ref target_kind)) = existing_conflict
            {
                if target_kind == kind_db {
                    let can_merge = if kind_db == "private" {
                        let target_members: HashSet<Uuid> = sqlx::query_scalar(
                            "SELECT user_id FROM channel_members WHERE channel_id = $1",
                        )
                        .bind(target_cid)
                        .fetch_all(&mut *tx)
                        .await?
                        .into_iter()
                        .collect();
                        let source_members: HashSet<Uuid> =
                            resolved_participants.iter().copied().collect();
                        !target_members.is_empty() && target_members == source_members
                    } else {
                        true
                    };
                    if can_merge {
                        ch_id_map.insert(c.source_id.as_str(), target_cid);
                        stats.merged_channels += 1;
                        stats.merged_channel_ids.push(target_cid);
                        for &uid in &resolved_participants {
                            let cm_res = sqlx::query(
                                "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                            )
                            .bind(target_cid)
                            .bind(uid)
                            .execute(&mut *tx)
                            .await?;
                            if cm_res.rows_affected() > 0 {
                                record_batch_item(
                                    &mut tx,
                                    job_id,
                                    "channel_member",
                                    Some(target_cid),
                                    Some(&uid.to_string()),
                                )
                                .await?;
                                batch_added_ch_members
                                    .entry(target_cid)
                                    .or_default()
                                    .push(uid);
                            }
                        }
                        continue;
                    } else {
                        stats.warnings.push(format!(
                            "Private channel `{}` participants do not exactly match existing target private channel; created separate prefixed private channel to protect history boundaries.",
                            c.name
                        ));
                        action = "prefix";
                    }
                } else {
                    stats.warnings.push(format!(
                        "Channel `{}` visibility ({kind_db}) does not match existing target ({target_kind}); created prefixed channel instead of merging.",
                        c.name
                    ));
                    action = "prefix";
                }
            }

            // For direct channels, compute canonical sorted participant `dm_key` matching native OarChat
            // (`<uid1>:<uid2>` or `self:<uid>` for 1-person self-DMs) and reuse any existing DM (H3, #30).
            let canonical_dm_key = if kind_db == "direct" {
                let mut sorted_uids: Vec<String> =
                    resolved_participants.iter().map(Uuid::to_string).collect();
                sorted_uids.sort();
                sorted_uids.dedup();
                if sorted_uids.len() >= 2 {
                    Some(sorted_uids.join(":"))
                } else if sorted_uids.len() == 1 {
                    Some(format!("self:{}", sorted_uids[0]))
                } else {
                    None
                }
            } else {
                None
            };
            if let Some(ref dmk) = canonical_dm_key
                && let Some(&existing_dm_cid) = dm_by_key.get(dmk)
            {
                ch_id_map.insert(c.source_id.as_str(), existing_dm_cid);
                stats.merged_channels += 1;
                stats.merged_channel_ids.push(existing_dm_cid);
                for &uid in &resolved_participants {
                    let cm_res = sqlx::query(
                        "INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
                    )
                    .bind(existing_dm_cid)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
                    if cm_res.rows_affected() > 0 {
                        record_batch_item(
                            &mut tx,
                            job_id,
                            "channel_member",
                            Some(existing_dm_cid),
                            Some(&uid.to_string()),
                        )
                        .await?;
                        batch_added_ch_members
                            .entry(existing_dm_cid)
                            .or_default()
                            .push(uid);
                    }
                }
                continue;
            }

            // Create new channel with target-workspace-scoped deterministic UUID (#01 — NEVER reuse raw foreign archive UUID!).
            // Deduplicate `final_name` against ALL existing channels (including `direct`) to satisfy UNIQUE(workspace_id, name) (H3).
            let base_name = if action == "prefix" {
                let pfx = ov
                    .and_then(|o| o.prefix.as_deref())
                    .map(|s| s.trim().trim_end_matches('-'))
                    .filter(|s| !s.is_empty())
                    .unwrap_or(&archive.source);
                format!("{pfx}-{}", c.name)
            } else {
                c.name.clone()
            };
            let mut final_name = base_name.clone();
            let mut suffix = 2u32;
            while all_ch_names_lower.contains(&final_name.to_ascii_lowercase()) {
                final_name = format!("{base_name}-{suffix}");
                suffix += 1;
            }

            let new_cid = deterministic_id(
                workspace_id,
                &source_scope,
                "ch",
                &format!("{}:{final_name}", c.source_id),
            );
            let creator_uid = c
                .creator_source_id
                .as_deref()
                .and_then(|s| user_id_map.get(s).copied())
                .unwrap_or(actor_id);
            let dm_key = if kind_db == "direct" {
                let candidate = canonical_dm_key
                    .or_else(|| {
                        c.dm_key
                            .clone()
                            .map(|k| format!("{}:{k}", &workspace_id.simple().to_string()[..8]))
                    })
                    .unwrap_or_else(|| format!("imp:{}:{new_cid}", archive.source));
                if dm_by_key.contains_key(&candidate) {
                    Some(format!(
                        "{candidate}:{}",
                        &new_cid.simple().to_string()[..8]
                    ))
                } else {
                    Some(candidate)
                }
            } else {
                None
            };

            let cres = sqlx::query(
                "INSERT INTO channels (id, workspace_id, name, topic, kind, dm_key, created_by, created_at)
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
                 ON CONFLICT (id) DO NOTHING",
            )
            .bind(new_cid)
            .bind(workspace_id)
            .bind(&final_name)
            .bind(&c.topic)
            .bind(kind_db)
            .bind(&dm_key)
            .bind(creator_uid)
            .bind(c.created_at)
            .execute(&mut *tx)
            .await?;
            if cres.rows_affected() > 0 {
                record_batch_item(&mut tx, job_id, "channel", Some(new_cid), None).await?;
                stats.imported_channels += 1;
                stats.created_channel_ids.push(new_cid);
                newly_created_channels.insert(new_cid);
            } else {
                // Re-verify channel belongs strictly to target workspace before reusing (#01)!
                let owner_ws: Option<Uuid> =
                    sqlx::query_scalar("SELECT workspace_id FROM channels WHERE id = $1")
                        .bind(new_cid)
                        .fetch_optional(&mut *tx)
                        .await?;
                ensure!(
                    owner_ws == Some(workspace_id),
                    "refusing cross-workspace channel ID collision on `{new_cid}`"
                );
            }
            let final_lower = final_name.to_ascii_lowercase();
            all_ch_names_lower.insert(final_lower.clone());
            if kind_db == "direct" {
                if let Some(ref k) = dm_key {
                    dm_by_key.insert(k.clone(), new_cid);
                }
            } else {
                ch_by_lower.insert(final_lower, (new_cid, kind_db.to_string()));
            }
            ch_id_map.insert(c.source_id.as_str(), new_cid);

            // Link Discord / source category
            if let Some(ref cat_name) = c.category_name
                && let Some(&cat_id) = category_id_by_name.get(cat_name.as_str())
            {
                sqlx::query(
                    "INSERT INTO channel_category_items (category_id, channel_id, sort_order) VALUES ($1, $2, 0) ON CONFLICT DO NOTHING",
                )
                .bind(cat_id)
                .bind(new_cid)
                .execute(&mut *tx)
                .await?;
            }

            // Populate channel_members strictly (Zero-Peek for DMs/private; NEVER insert an inactive/removed actor_id!)
            for &uid in &resolved_participants {
                sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                    .bind(new_cid)
                    .bind(uid)
                    .execute(&mut *tx)
                    .await?;
            }
            if kind_db == "public" {
                for &uid in &ws_active_members {
                    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                        .bind(new_cid)
                        .bind(uid)
                        .execute(&mut *tx)
                        .await?;
                }
                if ws_active_member_set.contains(&actor_id) {
                    sqlx::query("INSERT INTO channel_members (channel_id, user_id) VALUES ($1, $2) ON CONFLICT DO NOTHING")
                        .bind(new_cid)
                        .bind(actor_id)
                        .execute(&mut *tx)
                        .await?;
                }
            }
        }

        // 5. Commit metadata for pre-uploaded attachments with in-tx quota enforcement (#7, #10, #15)
        update_import_stage(&mut *tx, job_id, 55, "syncing_files", "syncing_files").await?;
        let mut file_id_map: HashMap<&str, (Uuid, Cow<'_, str>, String, i64)> =
            HashMap::with_capacity(archive.files.len());
        let mut seen_tx_file_ids: HashSet<&str> = HashSet::new();
        for f in &archive.files {
            let f_sid = f.source_id.as_str();
            if !needed_file_ids.contains(f_sid) || !seen_tx_file_ids.insert(f_sid) {
                continue;
            }
            let new_fid = deterministic_id(workspace_id, &source_scope, "file", f_sid);
            let existing_file: Option<(Uuid, String, String, i64)> =
                sqlx::query_as("SELECT workspace_id, name, mime, size FROM files WHERE id = $1")
                    .bind(new_fid)
                    .fetch_optional(&mut *tx)
                    .await?;
            if let Some((ex_ws, ex_name, ex_mime, ex_size)) = existing_file {
                ensure!(
                    ex_ws == workspace_id,
                    "refusing cross-workspace file ID collision on `{new_fid}`"
                );
                if let Some((_, okey, _, _, intent_id)) = staged_file_uploads.remove(f_sid) {
                    unused_uploaded_keys.push((okey, intent_id));
                }
                file_id_map.insert(f_sid, (new_fid, Cow::Owned(ex_name), ex_mime, ex_size));
                continue;
            }
            if let Some(reason) = pre_skipped_files.get(f_sid) {
                stats.skipped_files += 1;
                stats.skipped_items.push(ImportSkippedItemDto {
                    kind: "file".into(),
                    name: f.name.clone(),
                    reason: reason.clone(),
                });
                continue;
            }
            let Some((_, okey, checksum, blob_sz, intent_id)) = staged_file_uploads.remove(f_sid)
            else {
                continue;
            };
            if let Some(qp) = quota
                && let Err(e) = files::enforce_quotas_tx(
                    &mut tx,
                    workspace_id,
                    blob_sz,
                    &qp.plans,
                    qp.global_max_file_bytes,
                    qp.extra_storage_pack_gb,
                )
                .await
            {
                // X-0419acb4f7: NEVER swallow frozen/suspended/DB errors as a per-file skip!
                if matches!(e, ApiError::BadRequest { .. } | ApiError::PayloadTooLarge) {
                    stats.skipped_files += 1;
                    stats.skipped_items.push(ImportSkippedItemDto {
                        kind: "file".into(),
                        name: f.name.clone(),
                        reason: format!("storage_quota_exceeded: {e}"),
                    });
                    unused_uploaded_keys.push((okey, intent_id));
                    continue;
                }
                return Err(anyhow::anyhow!("{e}"));
            }

            let uploader = f
                .uploader_source_id
                .as_deref()
                .and_then(|s| user_id_map.get(s).copied())
                .unwrap_or(actor_id);
            let normalized_mime = files::normalize_mime(&f.mime, &f.name)
                .unwrap_or_else(|_| files::infer_mime_from_filename(&f.name).to_string());

            let fres = sqlx::query(
                "INSERT INTO files (
                    id, workspace_id, uploader_id, object_key, name, mime, size, checksum,
                    storage_backend, storage_endpoint, storage_bucket, created_at, uploaded_at,
                    is_integration_upload
                ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now(), TRUE)
                ON CONFLICT (id) DO NOTHING",
            )
            .bind(new_fid)
            .bind(workspace_id)
            .bind(uploader)
            .bind(&okey)
            .bind(&f.name)
            .bind(&normalized_mime)
            .bind(blob_sz)
            .bind(&checksum)
            .bind(storage_loc.and_then(|l| l.backend.as_deref()))
            .bind(storage_loc.and_then(|l| l.endpoint.as_deref()))
            .bind(storage_loc.and_then(|l| l.bucket.as_deref()))
            .bind(f.created_at)
            .execute(&mut *tx)
            .await?;
            if fres.rows_affected() > 0 {
                record_batch_item(&mut tx, job_id, "file", Some(new_fid), Some(&okey)).await?;
                if let Some(iid) = intent_id {
                    let cancel_res = sqlx::query(
                        "DELETE FROM deleted_storage_objects
                         WHERE id = $1
                           AND completed_at IS NULL
                           AND not_before > GREATEST(now(), clock_timestamp()) + interval '5 minutes'",
                    )
                    .bind(iid)
                    .execute(&mut *tx)
                    .await?;
                    ensure!(
                        cancel_res.rows_affected() == 1,
                        "uploaded import attachment cleanup lease expired before commit (file_id={new_fid})"
                    );
                }
                stats.imported_files += 1;
            } else {
                unused_uploaded_keys.push((okey, intent_id));
            }
            file_id_map.insert(
                f_sid,
                (
                    new_fid,
                    Cow::Borrowed(f.name.as_str()),
                    normalized_mime,
                    blob_sz,
                ),
            );
        }
        for (_, (_, okey, _, _, intent_id)) in staged_file_uploads.drain() {
            unused_uploaded_keys.push((okey, intent_id));
        }

        // For silent imports into merged channels, initialize newly added members'
        // `last_read_seq` to the channel's pre-import `last_seq` inside setup so each
        // subsequent chunk advances them alongside caught-up members without swallowing
        // any live messages interleaved between chunks.
        if req.silent_import {
            for (cid, added_uids) in &batch_added_ch_members {
                if !added_uids.is_empty() {
                    sqlx::query(
                        "UPDATE channel_members
                         SET last_read_seq = GREATEST(
                             last_read_seq,
                             COALESCE((SELECT last_seq FROM channels WHERE id = $1), 0)
                         )
                         WHERE channel_id = $1 AND user_id = ANY($2)",
                    )
                    .bind(cid)
                    .bind(added_uids)
                    .execute(&mut *tx)
                    .await?;
                }
            }
        }

        let _ = newly_created_channels;

        Ok(Some(ImportSetupState {
            user_id_map,
            ch_id_map,
            file_id_map,
        }))
    }
    .await;

    let ImportSetupState {
        user_id_map,
        ch_id_map,
        file_id_map,
    } = match setup_outcome {
        Ok(Some(setup_data)) => {
            if let Err(err) = tx.commit().await {
                cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
                return Err(err.into());
            }
            // Delete any skipped/duplicate pre-uploaded objects immediately after Phase A commits.
            if !unused_uploaded_keys.is_empty() {
                let unused_set: HashSet<&str> = unused_uploaded_keys
                    .iter()
                    .map(|(k, _)| k.as_str())
                    .collect();
                uploaded_new_keys.retain(|(k, _)| !unused_set.contains(k.as_str()));
                cleanup_uploaded_import_keys(pool, storage, unused_uploaded_keys).await;
            }
            setup_data
        }
        Ok(None) => {
            let _ = tx.rollback().await;
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Ok(stats);
        }
        Err(err) => {
            let _ = tx.rollback().await;
            cleanup_uploaded_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(err);
        }
    };

    // Phase B (chunked short transactions): write messages chronologically (parents before
    // replies) in budget-bounded transactions so each `channels FOR UPDATE` lock and write XID is
    // held only for a few milliseconds, allowing live chat writes and cross-tenant SIEM
    // `pg_snapshot_xmin` to advance continuously (#6).
    let _ = update_import_stage(pool, job_id, 75, "writing_messages", "writing_messages").await;

    // Reserve `msg_lookup`, `msgs_sorted`, and borrowed-key `msg_thread_root` table overhead
    // in `import_memory_budget` BEFORE allocating or sorting them (X-61ff9b1188).
    let index_table_bytes = (archive.messages.len() as u64).saturating_mul(96);
    let phase_b_index_guard = match reserve_import_budget_with_retry(
        pool,
        job_id,
        quota.and_then(|q| q.memory_budget.as_ref()),
        index_table_bytes,
    )
    .await
    {
        Ok(BudgetReserveOutcome::Reserved(g)) => g,
        Ok(BudgetReserveOutcome::Canceled) => {
            if let Ok(mut rb_tx) = pool.begin().await {
                let _ = sqlx::query("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
                    .bind(workspace_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = sqlx::query("SELECT id FROM data_import_jobs WHERE id = $1 FOR UPDATE")
                    .bind(job_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = rollback_batch_entities_tx(&mut rb_tx, job_id).await;
                let _ = rb_tx.commit().await;
            }
            cleanup_post_commit_import_keys(pool, storage, uploaded_new_keys).await;
            return Ok(stats);
        }
        Err(err) => {
            if let Ok(mut rb_tx) = pool.begin().await {
                let _ = sqlx::query("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
                    .bind(workspace_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = sqlx::query("SELECT id FROM data_import_jobs WHERE id = $1 FOR UPDATE")
                    .bind(job_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = rollback_batch_entities_tx(&mut rb_tx, job_id).await;
                let _ = rb_tx.commit().await;
            }
            cleanup_post_commit_import_keys(pool, storage, uploaded_new_keys).await;
            return Err(err);
        }
    };

    // Order message REFERENCES chronologically with ancestor-before-descendant guarantee (#29, F-0f1f058e78):
    // sorting `Vec<&NormalizedMessage>` avoids cloning `archive.messages` outside the import budget!
    let msg_lookup: HashMap<&str, (Option<&str>, chrono::DateTime<Utc>)> = archive
        .messages
        .iter()
        .map(|m| {
            (
                m.source_id.as_str(),
                (m.parent_source_id.as_deref(), m.created_at),
            )
        })
        .collect();
    let chain_meta =
        |src_id: &str, own_ts: chrono::DateTime<Utc>| -> (chrono::DateTime<Utc>, usize) {
            let mut depth = 0usize;
            let mut root_ts = own_ts;
            let mut cur = src_id;
            let mut visited = HashSet::new();
            while let Some(&(Some(p), _)) = msg_lookup.get(cur) {
                if !visited.insert(cur) || depth >= 64 {
                    break;
                }
                depth += 1;
                if let Some(&(_, pts)) = msg_lookup.get(p) {
                    root_ts = pts;
                }
                cur = p;
            }
            (root_ts, depth)
        };
    let mut msgs_sorted: Vec<&NormalizedMessage> = archive.messages.iter().collect();
    msgs_sorted.sort_by_key(|m| {
        let (root_ts, depth) = chain_meta(&m.source_id, m.created_at);
        (
            m.created_at.max(root_ts),
            m.parent_source_id.is_some(),
            depth,
            m.created_at,
        )
    });
    drop(msg_lookup);

    // Map borrowed source_id -> (channel_id, top_level_root_message_id) for 1-level flat thread flattening (M2, X-61ff9b1188).
    let mut msg_thread_root: HashMap<&str, (Uuid, Uuid)> =
        HashMap::with_capacity(msgs_sorted.len().min(65_536));
    const MSG_BATCH_SIZE: usize = 1000;
    const MAX_CHUNK_CLONE_BYTES: u64 = 16 * 1024 * 1024;
    const MAX_MENTION_ALL_PER_CHUNK: usize = 50;
    let total_msgs = msgs_sorted.len();

    let post_setup_outcome: Result<bool> = async {
        let mut cursor = 0usize;
        let mut chunk_idx = 0usize;
        while cursor < msgs_sorted.len() {
            if chunk_idx > 0 && is_import_canceled(pool, job_id).await? {
                return Ok(false);
            }

            // Build a sub-chunk bounded by message count (<= 1,000), estimated cloned
            // JSONB/attachment/reaction payload bytes (<= 16 MiB), AND `mention_all` fanout
            // count (<= 50) so `channels FOR UPDATE` lock duration and SQL work stay bounded (X-71a3bed94a).
            let mut end = cursor;
            let mut chunk_est_bytes = 0u64;
            let mut chunk_mention_all_count = 0usize;
            while end < msgs_sorted.len() && (end - cursor) < MSG_BATCH_SIZE {
                let m = msgs_sorted[end];
                let in_selected_ch = ch_id_map.contains_key(m.channel_source_id.as_str());
                let m_bytes = if in_selected_ch {
                    estimate_message_clone_bytes(
                        m,
                        &file_id_map,
                        req.preserve_threads_reactions_pins,
                    )
                } else {
                    0
                };
                let adds_mention_all = usize::from(in_selected_ch && m.mention_all);
                if end > cursor
                    && (chunk_est_bytes.saturating_add(m_bytes) > MAX_CHUNK_CLONE_BYTES
                        || chunk_mention_all_count.saturating_add(adds_mention_all)
                            > MAX_MENTION_ALL_PER_CHUNK)
                {
                    break;
                }
                chunk_est_bytes = chunk_est_bytes.saturating_add(m_bytes);
                chunk_mention_all_count = chunk_mention_all_count.saturating_add(adds_mention_all);
                end += 1;
            }
            let chunk = &msgs_sorted[cursor..end];
            cursor = end;
            chunk_idx += 1;

            let mut chunk_cids: Vec<Uuid> = chunk
                .iter()
                .filter_map(|m| ch_id_map.get(m.channel_source_id.as_str()).copied())
                .collect();
            if chunk_cids.is_empty() {
                continue;
            }
            chunk_cids.sort();
            chunk_cids.dedup();

            // Reserve estimated chunk clone footprint in `import_memory_budget` BEFORE constructing
            // `ins_bodies`, `react_emojis`, etc., and release immediately after chunk commit (X-71a3bed94a).
            let chunk_mem_guard = match reserve_import_budget_with_retry(
                pool,
                job_id,
                quota.and_then(|q| q.memory_budget.as_ref()),
                chunk_est_bytes,
            )
            .await?
            {
                BudgetReserveOutcome::Reserved(g) => g,
                BudgetReserveOutcome::Canceled => return Ok(false),
            };

            let mut chunk_tx = pool.begin().await?;
            // Canonical lock order across import/cancel/rollback/chat is strictly:
            // `workspaces -> data_import_jobs -> channel_members -> channels`.
            // Taking `FOR KEY SHARE` on `workspaces` BEFORE `data_import_jobs` serializes
            // cleanly against `workspaces FOR UPDATE` offboarding/channel-delete transactions
            // while remaining compatible with concurrent live messaging (`FOR KEY SHARE`).
            let ws_suspended: Option<chrono::DateTime<Utc>> = sqlx::query_scalar(
                "SELECT suspended_at FROM workspaces WHERE id = $1 FOR KEY SHARE",
            )
            .bind(workspace_id)
            .fetch_one(&mut *chunk_tx)
            .await?;
            if finalize_job_in_tx {
                let cur_status: Option<String> = sqlx::query_scalar(
                    "SELECT status FROM data_import_jobs WHERE id = $1 FOR SHARE",
                )
                .bind(job_id)
                .fetch_optional(&mut *chunk_tx)
                .await?;
                if !matches!(cur_status.as_deref(), Some("queued" | "running")) {
                    let _ = chunk_tx.rollback().await;
                    return Ok(false);
                }
            }
            ensure!(ws_suspended.is_none(), "workspace is suspended");
            // X-0419acb4f7 & X-28c82daa66: re-verify workspace writable and actor authorization
            // inside every message chunk transaction.
            crate::billing::ensure_workspace_writable_in_tx(&mut chunk_tx, workspace_id)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if enforce_actor_auth {
                require_import_permission_in_tx(
                    &mut chunk_tx,
                    workspace_id,
                    actor_id,
                    &archive.source,
                    req.include_direct_messages,
                )
                .await
                .map_err(|_| anyhow::anyhow!("import actor lost required workspace access"))?;
            }

            // Pre-lock existing `channel_members` rows in deterministic order BEFORE locking
            // `channels FOR UPDATE` when `silent_import` will advance `last_read_seq`, matching
            // the canonical `channel_members -> channels` lock hierarchy in `db.rs`/`messages.rs`.
            let mut silent_locked_by_ch: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
            if req.silent_import {
                let locked_cm: Vec<(Uuid, Uuid)> = sqlx::query_as(
                    "SELECT channel_id, user_id FROM channel_members
                     WHERE channel_id = ANY($1)
                     ORDER BY channel_id ASC, user_id ASC
                     FOR NO KEY UPDATE",
                )
                .bind(&chunk_cids)
                .fetch_all(&mut *chunk_tx)
                .await?;
                for (cid, uid) in locked_cm {
                    silent_locked_by_ch.entry(cid).or_default().push(uid);
                }
            }

            // Lock ONLY the channels touched by this sub-chunk for the ~10ms batch.
            let locked_rows: Vec<(Uuid, i64)> = sqlx::query_as(
                "SELECT id, last_seq FROM channels WHERE id = ANY($1) ORDER BY id FOR UPDATE",
            )
            .bind(&chunk_cids)
            .fetch_all(&mut *chunk_tx)
            .await?;
            let max_msg_rows: Vec<(Uuid, i64)> = sqlx::query_as(
                "SELECT channel_id, COALESCE(MAX(seq), 0) FROM messages WHERE channel_id = ANY($1) GROUP BY channel_id",
            )
            .bind(&chunk_cids)
            .fetch_all(&mut *chunk_tx)
            .await?;
            let max_msg_map: HashMap<Uuid, i64> = max_msg_rows.into_iter().collect();
            let mut chunk_seq_by_ch: HashMap<Uuid, i64> = HashMap::with_capacity(locked_rows.len());
            let mut chunk_pre_seq_by_ch: HashMap<Uuid, i64> =
                HashMap::with_capacity(locked_rows.len());
            for (cid, ch_seq) in locked_rows {
                let base = ch_seq.max(max_msg_map.get(&cid).copied().unwrap_or(0));
                chunk_seq_by_ch.insert(cid, base);
                chunk_pre_seq_by_ch.insert(cid, base);
            }

            // Prefetch idempotency check for the entire batch in one SQL round-trip.
            let chunk_mids: Vec<Uuid> = chunk
                .iter()
                .filter(|m| ch_id_map.contains_key(m.channel_source_id.as_str()))
                .map(|m| deterministic_id(workspace_id, &source_scope, "msg", &m.source_id))
                .collect();
            let existing_map: HashMap<Uuid, (Uuid, Option<Uuid>)> = if chunk_mids.is_empty() {
                HashMap::new()
            } else {
                let rows: Vec<(Uuid, Uuid, Option<Uuid>)> = sqlx::query_as(
                    "SELECT id, channel_id, parent_id FROM messages WHERE id = ANY($1)",
                )
                .bind(&chunk_mids)
                .fetch_all(&mut *chunk_tx)
                .await?;
                rows.into_iter().map(|(id, c, p)| (id, (c, p))).collect()
            };

            let mut ins_ids: Vec<Uuid> = Vec::with_capacity(chunk.len());
            let mut ins_cids: Vec<Uuid> = Vec::with_capacity(chunk.len());
            let mut ins_parents: Vec<Option<Uuid>> = Vec::with_capacity(chunk.len());
            let mut ins_senders: Vec<Uuid> = Vec::with_capacity(chunk.len());
            let mut ins_seqs: Vec<i64> = Vec::with_capacity(chunk.len());
            let mut ins_bodies: Vec<Value> = Vec::with_capacity(chunk.len());
            let mut ins_client_ids: Vec<Uuid> = Vec::with_capacity(chunk.len());
            let mut ins_mention_ids_pg: Vec<String> = Vec::with_capacity(chunk.len());
            let mut ins_mention_alls: Vec<Option<bool>> = Vec::with_capacity(chunk.len());
            let mut ins_created_ats: Vec<chrono::DateTime<Utc>> = Vec::with_capacity(chunk.len());
            let mut ins_edited_ats: Vec<Option<chrono::DateTime<Utc>>> =
                Vec::with_capacity(chunk.len());
            let mut pending_meta: HashMap<Uuid, (Uuid, Uuid, bool, Vec<Uuid>, bool)> =
                HashMap::new();
            let mut seen_in_chunk: HashSet<Uuid> = HashSet::with_capacity(chunk.len());

            let mut react_mids: Vec<Uuid> = Vec::new();
            let mut react_uids: Vec<Uuid> = Vec::new();
            let mut react_emojis: Vec<String> = Vec::new();
            let mut react_ts: Vec<chrono::DateTime<Utc>> = Vec::new();
            let mut pin_cids: Vec<Uuid> = Vec::new();
            let mut pin_mids: Vec<Uuid> = Vec::new();
            let mut pin_uids: Vec<Uuid> = Vec::new();

            for &m in chunk {
                let Some(&cid) = ch_id_map.get(m.channel_source_id.as_str()) else {
                    continue;
                };
                let sender_uid = user_id_map
                    .get(m.sender_source_id.as_str())
                    .copied()
                    .unwrap_or(actor_id);
                let new_mid = deterministic_id(workspace_id, &source_scope, "msg", &m.source_id);
                let parent_id = if req.preserve_threads_reactions_pins {
                    m.parent_source_id
                        .as_deref()
                        .and_then(|p| msg_thread_root.get(p).copied())
                        .and_then(|(p_cid, p_root)| {
                            (p_cid == cid && p_root != new_mid).then_some(p_root)
                        })
                } else {
                    None
                };

                let (effective_cid, effective_root) =
                    if let Some(&(ex_cid, ex_parent)) = existing_map.get(&new_mid) {
                        (ex_cid, ex_parent.unwrap_or(new_mid))
                    } else if seen_in_chunk.insert(new_mid) {
                        let next_seq = {
                            let e = chunk_seq_by_ch.entry(cid).or_insert(0);
                            *e += 1;
                            *e
                        };

                        let mut body = serde_json::Map::new();
                        if let Some(ref extra) = m.extra_body {
                            for (k, v) in extra {
                                body.insert(k.clone(), v.clone());
                            }
                        }
                        body.insert("text".into(), Value::String(m.text.clone()));
                        if req.silent_import {
                            body.insert("imported_silent".into(), Value::Bool(true));
                        }
                        let mut explicit_mention_ids: Vec<Uuid> = Vec::new();
                        for src_u in &m.mention_source_user_ids {
                            if let Some(&uid) = user_id_map.get(src_u.as_str())
                                && !explicit_mention_ids.contains(&uid)
                            {
                                explicit_mention_ids.push(uid);
                            }
                        }
                        let explicit_mention_all = m.mention_all.then_some(true);
                        let mapped_atts: Vec<Value> = m
                            .attachments
                            .iter()
                            .filter_map(|a| file_id_map.get(a.file_source_id.as_str()))
                            .map(|(fid, name, mime, size)| {
                                json!({ "file_id": fid, "name": name.as_ref(), "mime": mime, "size": size })
                            })
                            .collect();
                        if !mapped_atts.is_empty() {
                            body.insert("attachments".into(), Value::Array(mapped_atts));
                        }

                        let pg_uuid_arr = format!(
                            "{{{}}}",
                            explicit_mention_ids
                                .iter()
                                .map(Uuid::to_string)
                                .collect::<Vec<_>>()
                                .join(",")
                        );

                        ins_ids.push(new_mid);
                        ins_cids.push(cid);
                        ins_parents.push(parent_id);
                        ins_senders.push(sender_uid);
                        ins_seqs.push(next_seq);
                        ins_bodies.push(Value::Object(body));
                        ins_client_ids.push(new_mid);
                        ins_mention_ids_pg.push(pg_uuid_arr);
                        ins_mention_alls.push(explicit_mention_all);
                        ins_created_ats.push(m.created_at);
                        ins_edited_ats.push(m.edited_at);
                        pending_meta.insert(
                            new_mid,
                            (
                                cid,
                                sender_uid,
                                parent_id.is_some(),
                                explicit_mention_ids,
                                m.mention_all,
                            ),
                        );
                        (cid, parent_id.unwrap_or(new_mid))
                    } else {
                        (cid, parent_id.unwrap_or(new_mid))
                    };
                msg_thread_root.insert(m.source_id.as_str(), (effective_cid, effective_root));

                if req.preserve_threads_reactions_pins {
                    for r in &m.reactions {
                        let ruid = user_id_map
                            .get(r.user_source_id.as_str())
                            .copied()
                            .unwrap_or(actor_id);
                        react_mids.push(new_mid);
                        react_uids.push(ruid);
                        react_emojis.push(r.emoji.clone());
                        react_ts.push(r.created_at);
                    }
                    if m.pinned {
                        let puid = m
                            .pinned_by_source_id
                            .as_deref()
                            .and_then(|s| user_id_map.get(s).copied())
                            .unwrap_or(actor_id);
                        pin_cids.push(effective_cid);
                        pin_mids.push(new_mid);
                        pin_uids.push(puid);
                    }
                }
            }

            let mut chunk_imported_msgs = 0i64;
            let mut chunk_imported_threads = 0i64;

            if !ins_ids.is_empty() {
                let inserted_ids: Vec<Uuid> = sqlx::query_scalar(
                    "INSERT INTO messages (
                        id, channel_id, parent_id, sender_id, seq, body, client_msg_id,
                        explicit_mention_ids, explicit_mention_all, created_at, edited_at
                     )
                     SELECT t.id, t.channel_id, t.parent_id, t.sender_id, t.seq, t.body,
                            t.client_msg_id, t.explicit_mention_ids::uuid[],
                            t.explicit_mention_all, t.created_at, t.edited_at
                     FROM UNNEST(
                         $1::uuid[], $2::uuid[], $3::uuid[], $4::uuid[], $5::bigint[],
                         $6::jsonb[], $7::uuid[], $8::text[], $9::boolean[],
                         $10::timestamptz[], $11::timestamptz[]
                     ) AS t(
                         id, channel_id, parent_id, sender_id, seq, body, client_msg_id,
                         explicit_mention_ids, explicit_mention_all, created_at, edited_at
                     )
                     ON CONFLICT (id) DO NOTHING
                     RETURNING id",
                )
                .bind(&ins_ids)
                .bind(&ins_cids)
                .bind(&ins_parents)
                .bind(&ins_senders)
                .bind(&ins_seqs)
                .bind(&ins_bodies)
                .bind(&ins_client_ids)
                .bind(&ins_mention_ids_pg)
                .bind(&ins_mention_alls)
                .bind(&ins_created_ats)
                .bind(&ins_edited_ats)
                .fetch_all(&mut *chunk_tx)
                .await?;

                if !inserted_ids.is_empty() {
                    sqlx::query(
                        "INSERT INTO data_import_batch_items (job_id, entity_type, entity_id, composite_key)
                         SELECT $1, 'message', eid, NULL
                         FROM UNNEST($2::uuid[]) AS t(eid)",
                    )
                    .bind(job_id)
                    .bind(&inserted_ids)
                    .execute(&mut *chunk_tx)
                    .await?;

                    let mut direct_dedup: HashSet<(Uuid, Uuid)> = HashSet::new();
                    let mut mention_all_mids: Vec<Uuid> = Vec::new();
                    let mut mention_all_cids: Vec<Uuid> = Vec::new();
                    let mut mention_all_senders: Vec<Uuid> = Vec::new();
                    for mid in &inserted_ids {
                        chunk_imported_msgs += 1;
                        if let Some((cid, sender_uid, is_reply, explicit_ids, mention_all)) =
                            pending_meta.get(mid)
                        {
                            if *is_reply {
                                chunk_imported_threads += 1;
                            }
                            for &uid in explicit_ids {
                                direct_dedup.insert((*mid, uid));
                            }
                            if *mention_all {
                                mention_all_mids.push(*mid);
                                mention_all_cids.push(*cid);
                                mention_all_senders.push(*sender_uid);
                            }
                        }
                    }
                    if !direct_dedup.is_empty() {
                        let mut mn_mids = Vec::with_capacity(direct_dedup.len());
                        let mut mn_uids = Vec::with_capacity(direct_dedup.len());
                        for (mid, uid) in direct_dedup {
                            mn_mids.push(mid);
                            mn_uids.push(uid);
                        }
                        for idx in (0..mn_mids.len()).step_by(2000) {
                            let end = (idx + 2000).min(mn_mids.len());
                            sqlx::query(
                                "INSERT INTO mentions (message_id, user_id, is_direct)
                                 SELECT t.mid, t.uid, true
                                 FROM UNNEST($1::uuid[], $2::uuid[]) AS t(mid, uid)
                                 ON CONFLICT (message_id, user_id) DO UPDATE SET is_direct = true",
                            )
                            .bind(&mn_mids[idx..end])
                            .bind(&mn_uids[idx..end])
                            .execute(&mut *chunk_tx)
                            .await?;
                        }
                    }
                    if !mention_all_mids.is_empty() {
                        sqlx::query(
                            "INSERT INTO mentions (message_id, user_id, is_direct)
                             SELECT t.mid, cm.user_id, false
                             FROM UNNEST($1::uuid[], $2::uuid[], $3::uuid[]) AS t(mid, cid, sender_id)
                             JOIN channel_members cm
                               ON cm.channel_id = t.cid AND cm.user_id <> t.sender_id
                             JOIN memberships m
                               ON m.workspace_id = $4
                              AND m.user_id = cm.user_id
                              AND m.deactivated_at IS NULL
                             JOIN users u
                               ON u.id = cm.user_id
                              AND u.deactivated_at IS NULL
                             ON CONFLICT (message_id, user_id) DO NOTHING",
                        )
                        .bind(&mention_all_mids)
                        .bind(&mention_all_cids)
                        .bind(&mention_all_senders)
                        .bind(workspace_id)
                        .execute(&mut *chunk_tx)
                        .await?;
                    }
                }
            }

            if !react_mids.is_empty() {
                let inserted_reacts: Vec<(Uuid, Uuid, String)> = sqlx::query_as(
                    "INSERT INTO reactions (message_id, user_id, emoji, created_at)
                     SELECT t.mid, t.uid, t.emoji, t.created_at
                     FROM UNNEST($1::uuid[], $2::uuid[], $3::text[], $4::timestamptz[]) AS t(mid, uid, emoji, created_at)
                     ON CONFLICT (message_id, user_id, emoji) DO NOTHING
                     RETURNING message_id, user_id, emoji",
                )
                .bind(&react_mids)
                .bind(&react_uids)
                .bind(&react_emojis)
                .bind(&react_ts)
                .fetch_all(&mut *chunk_tx)
                .await?;
                if !inserted_reacts.is_empty() {
                    let bi_mids: Vec<Uuid> = inserted_reacts.iter().map(|r| r.0).collect();
                    let bi_keys: Vec<String> = inserted_reacts
                        .iter()
                        .map(|r| format!("{}:{}", r.1, r.2))
                        .collect();
                    sqlx::query(
                        "INSERT INTO data_import_batch_items (job_id, entity_type, entity_id, composite_key)
                         SELECT $1, 'reaction', t.eid, t.ck
                         FROM UNNEST($2::uuid[], $3::text[]) AS t(eid, ck)",
                    )
                    .bind(job_id)
                    .bind(&bi_mids)
                    .bind(&bi_keys)
                    .execute(&mut *chunk_tx)
                    .await?;
                }
            }

            if !pin_mids.is_empty() {
                let inserted_pins: Vec<(Uuid, Uuid)> = sqlx::query_as(
                    "INSERT INTO pinned_messages (channel_id, message_id, pinned_by)
                     SELECT t.cid, t.mid, t.puid
                     FROM UNNEST($1::uuid[], $2::uuid[], $3::uuid[]) AS t(cid, mid, puid)
                     ON CONFLICT (channel_id, message_id) DO NOTHING
                     RETURNING channel_id, message_id",
                )
                .bind(&pin_cids)
                .bind(&pin_mids)
                .bind(&pin_uids)
                .fetch_all(&mut *chunk_tx)
                .await?;
                if !inserted_pins.is_empty() {
                    let bi_mids: Vec<Uuid> = inserted_pins.iter().map(|p| p.1).collect();
                    let bi_keys: Vec<String> =
                        inserted_pins.iter().map(|p| p.0.to_string()).collect();
                    sqlx::query(
                        "INSERT INTO data_import_batch_items (job_id, entity_type, entity_id, composite_key)
                         SELECT $1, 'pin', t.eid, t.ck
                         FROM UNNEST($2::uuid[], $3::text[]) AS t(eid, ck)",
                    )
                    .bind(job_id)
                    .bind(&bi_mids)
                    .bind(&bi_keys)
                    .execute(&mut *chunk_tx)
                    .await?;
                }
            }

            // Advance `channels.last_seq` and silent-import watermarks atomically inside
            // this short chunk transaction while holding `channels FOR UPDATE` for `chunk_cids`.
            for (&cid, &seq) in &chunk_seq_by_ch {
                let pre = chunk_pre_seq_by_ch.get(&cid).copied().unwrap_or(0);
                if seq <= pre {
                    continue;
                }
                sqlx::query("UPDATE channels SET last_seq = GREATEST(last_seq, $2) WHERE id = $1")
                    .bind(cid)
                    .bind(seq)
                    .execute(&mut *chunk_tx)
                    .await?;
                if req.silent_import
                    && let Some(uids) = silent_locked_by_ch.get(&cid)
                    && !uids.is_empty()
                {
                    sqlx::query(
                        "UPDATE channel_members
                         SET last_read_seq = GREATEST(last_read_seq, $2)
                         WHERE channel_id = $1 AND user_id = ANY($4) AND last_read_seq >= $3",
                    )
                    .bind(cid)
                    .bind(seq)
                    .bind(pre)
                    .bind(uids)
                    .execute(&mut *chunk_tx)
                    .await?;
                }
            }

            chunk_tx.commit().await?;
            drop(chunk_mem_guard);
            stats.imported_messages += chunk_imported_msgs;
            stats.imported_threads += chunk_imported_threads;

            if total_msgs > MSG_BATCH_SIZE && chunk_idx.is_multiple_of(5) {
                let pct = 75 + ((cursor * 20) / total_msgs.max(1)).min(20) as i32;
                let _ =
                    update_import_stage(pool, job_id, pct, "writing_messages", "writing_messages")
                        .await;
            }
        }

        // Phase C (short finalization transaction): verify job wasn't canceled concurrently,
        // workspace is still writable, and actor still has required permissions, then
        // transition job row to `completed` with final report and 24h rollback window.
        if finalize_job_in_tx {
            let mut final_tx = pool.begin().await?;
            let cur_status: Option<String> =
                sqlx::query_scalar("SELECT status FROM data_import_jobs WHERE id = $1 FOR UPDATE")
                    .bind(job_id)
                    .fetch_optional(&mut *final_tx)
                    .await?;
            if !matches!(cur_status.as_deref(), Some("queued" | "running")) {
                let _ = final_tx.rollback().await;
                return Ok(false);
            }
            crate::billing::ensure_workspace_writable_in_tx(&mut final_tx, workspace_id)
                .await
                .map_err(|e| anyhow::anyhow!("{e}"))?;
            if enforce_actor_auth {
                require_import_permission_in_tx(
                    &mut final_tx,
                    workspace_id,
                    actor_id,
                    &archive.source,
                    req.include_direct_messages,
                )
                .await
                .map_err(|_| anyhow::anyhow!("import actor lost required workspace access"))?;
            }

            let rollback_exp = Utc::now() + ChronoDuration::hours(ROLLBACK_WINDOW_HOURS);
            let report_payload = json!({
                "batch_id": job_id,
                "created_channel_ids": stats.created_channel_ids,
                "merged_channel_ids": stats.merged_channel_ids,
                "warnings": stats.warnings,
                "skipped_items": stats.skipped_items,
            });
            sqlx::query(
                "UPDATE data_import_jobs
                 SET status = 'completed', progress_pct = 100, stage = 'completed', progress_detail = 'completed',
                     total_channels = $2, imported_channels = $3, merged_channels = $4,
                     total_users = $5, matched_users = $6, placeholder_users = $7,
                     total_messages = $8, imported_messages = $9, imported_threads = $10,
                     total_files = $11, imported_files = $12, skipped_files = $13,
                     warnings = $14, report_json = $15, rollback_expires_at = $16, completed_at = now()
                 WHERE id = $1",
            )
            .bind(job_id)
            .bind(stats.total_channels)
            .bind(stats.imported_channels)
            .bind(stats.merged_channels)
            .bind(stats.total_users)
            .bind(stats.matched_users)
            .bind(stats.placeholder_users)
            .bind(stats.total_messages)
            .bind(stats.imported_messages)
            .bind(stats.imported_threads)
            .bind(stats.total_files)
            .bind(stats.imported_files)
            .bind(stats.skipped_files)
            .bind(json!(stats.warnings))
            .bind(report_payload)
            .bind(rollback_exp)
            .execute(&mut *final_tx)
            .await?;
            final_tx.commit().await?;
        }
        Ok(true)
    }
    .await;

    drop(phase_b_index_guard);
    drop(setup_mem_guard);

    match post_setup_outcome {
        Ok(true) => Ok(stats),
        Ok(false) => {
            // Canceled mid-import: run compensating rollback of any already-committed chunks
            // and clean up unreferenced newly uploaded storage objects.
            if let Ok(mut rb_tx) = pool.begin().await {
                let _ = sqlx::query("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
                    .bind(workspace_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = sqlx::query("SELECT id FROM data_import_jobs WHERE id = $1 FOR UPDATE")
                    .bind(job_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = rollback_batch_entities_tx(&mut rb_tx, job_id).await;
                let _ = rb_tx.commit().await;
            }
            cleanup_post_commit_import_keys(pool, storage, uploaded_new_keys).await;
            Ok(stats)
        }
        Err(err) => {
            if let Ok(mut rb_tx) = pool.begin().await {
                let _ = sqlx::query("SELECT id FROM workspaces WHERE id = $1 FOR UPDATE")
                    .bind(workspace_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = sqlx::query("SELECT id FROM data_import_jobs WHERE id = $1 FOR UPDATE")
                    .bind(job_id)
                    .fetch_optional(&mut *rb_tx)
                    .await;
                let _ = rollback_batch_entities_tx(&mut rb_tx, job_id).await;
                let _ = rb_tx.commit().await;
            }
            cleanup_post_commit_import_keys(pool, storage, uploaded_new_keys).await;
            Err(err)
        }
    }
}

async fn record_batch_item(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    job_id: Uuid,
    entity_type: &str,
    entity_id: Option<Uuid>,
    composite_key: Option<&str>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO data_import_batch_items (job_id, entity_type, entity_id, composite_key) VALUES ($1, $2, $3, $4)",
    )
    .bind(job_id)
    .bind(entity_type)
    .bind(entity_id)
    .bind(composite_key)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

// ============================================================================
// Cancel & 24-Hour Precision Batch Rollback
// ============================================================================

const SQL_NO_NEWER_SINGLE_BATCH_ITEM: &str = "AND NOT EXISTS (
    SELECT 1 FROM data_import_batch_items newer
    WHERE newer.job_id <> b.job_id
      AND newer.entity_type = b.entity_type
      AND newer.entity_id IS NOT NULL
      AND newer.entity_id = b.entity_id
      AND (newer.created_at > b.created_at OR (newer.created_at = b.created_at AND newer.id > b.id))
)";

const SQL_NO_NEWER_COMPOSITE_BATCH_ITEM: &str = "AND NOT EXISTS (
    SELECT 1 FROM data_import_batch_items newer
    WHERE newer.job_id <> b.job_id
      AND newer.entity_type = b.entity_type
      AND newer.entity_id IS NOT NULL
      AND newer.entity_id = b.entity_id
      AND newer.composite_key IS NOT DISTINCT FROM b.composite_key
      AND (newer.created_at > b.created_at OR (newer.created_at = b.created_at AND newer.id > b.id))
)";

async fn rollback_batch_entities_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    job_id: Uuid,
) -> Result<usize> {
    // Collect ALL batch entities touching `channel_members` and `channels` FIRST, then acquire
    // row locks strictly in canonical `channel_members -> channels` order (callers hold
    // `workspaces FOR UPDATE` -> `data_import_jobs FOR UPDATE`) so ON DELETE CASCADE on
    // `channels` and Step 6 `DELETE FROM channel_members` never AB-BA deadlock with live chat
    // writes, leaves, hides, or deletes (#03).
    // X-0e17425001: exclude any entity subsequently claimed by a newer import batch (`newer.job_id <> b.job_id`).
    let msg_sql = format!(
        "SELECT b.entity_id FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'message' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_SINGLE_BATCH_ITEM}"
    );
    let msg_ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(msg_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    let ch_sql = format!(
        "SELECT b.entity_id FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'channel' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_SINGLE_BATCH_ITEM}"
    );
    let ch_ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(ch_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    let cm_sql = format!(
        "SELECT b.entity_id, b.composite_key FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'channel_member' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_COMPOSITE_BATCH_ITEM}"
    );
    let cm_rows = sqlx::query(sqlx::AssertSqlSafe(cm_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    let mut cm_pairs: Vec<(Uuid, Uuid)> = cm_rows
        .into_iter()
        .filter_map(|r| {
            let cid: Uuid = r.get("entity_id");
            let uid = r
                .get::<Option<String>, _>("composite_key")
                .and_then(|s| Uuid::parse_str(&s).ok())?;
            Some((cid, uid))
        })
        .collect();
    cm_pairs.sort();
    cm_pairs.dedup();

    let pin_sql = format!(
        "SELECT b.entity_id, b.composite_key FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'pin' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_COMPOSITE_BATCH_ITEM}"
    );
    let pin_rows = sqlx::query(sqlx::AssertSqlSafe(pin_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    let mut pin_entries: Vec<(Option<Uuid>, Uuid)> = pin_rows
        .into_iter()
        .map(|r| {
            let mid: Uuid = r.get("entity_id");
            let cid = r
                .get::<Option<String>, _>("composite_key")
                .and_then(|s| Uuid::parse_str(&s).ok());
            (cid, mid)
        })
        .collect();
    // Deterministic `(channel_id, message_id)` PK order for `pinned_messages` deletion.
    pin_entries.sort();
    pin_entries.dedup();

    let rx_sql = format!(
        "SELECT b.entity_id, b.composite_key FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'reaction' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_COMPOSITE_BATCH_ITEM}"
    );
    let rx_rows = sqlx::query(sqlx::AssertSqlSafe(rx_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    let mut rx_entries: Vec<(Uuid, Option<(Uuid, String)>)> = rx_rows
        .into_iter()
        .map(|r| {
            let mid: Uuid = r.get("entity_id");
            let parsed = r.get::<Option<String>, _>("composite_key").and_then(|ck| {
                let (uid_s, emoji) = ck.split_once(':')?;
                let uid = Uuid::parse_str(uid_s).ok()?;
                Some((uid, emoji.to_string()))
            });
            (mid, parsed)
        })
        .collect();
    rx_entries.sort();
    rx_entries.dedup();

    let mut touched_channels: Vec<Uuid> = ch_ids.clone();
    let mut lookup_mids: Vec<Uuid> = msg_ids.clone();
    for &(cid_opt, mid) in &pin_entries {
        if let Some(cid) = cid_opt {
            touched_channels.push(cid);
        } else {
            lookup_mids.push(mid);
        }
    }
    for (mid, _) in &rx_entries {
        lookup_mids.push(*mid);
    }
    lookup_mids.sort();
    lookup_mids.dedup();
    if !lookup_mids.is_empty() {
        let msg_chs: Vec<Uuid> =
            sqlx::query_scalar("SELECT DISTINCT channel_id FROM messages WHERE id = ANY($1)")
                .bind(&lookup_mids)
                .fetch_all(&mut **tx)
                .await?;
        touched_channels.extend(msg_chs);
    }
    touched_channels.sort();
    touched_channels.dedup();

    // Lock `channel_members FOR UPDATE` across ALL `touched_channels` (newly created `ch_ids`
    // AND merged channels touched by `message`/`pin`/`reaction` batch items) plus `cm_pairs`
    // BEFORE locking `channels` so live chat writes/deletes/reactions/pins on merged channels
    // serialize at `channel_members` and cannot AB-BA deadlock against rollback Steps 1-6.
    if !touched_channels.is_empty() || !cm_pairs.is_empty() {
        let cm_cids: Vec<Uuid> = cm_pairs.iter().map(|(c, _)| *c).collect();
        let cm_uids: Vec<Uuid> = cm_pairs.iter().map(|(_, u)| *u).collect();
        sqlx::query(
            "SELECT channel_id, user_id FROM channel_members
             WHERE channel_id = ANY($1)
                OR (channel_id, user_id) IN (SELECT * FROM UNNEST($2::uuid[], $3::uuid[]))
             ORDER BY channel_id ASC, user_id ASC
             FOR UPDATE",
        )
        .bind(&touched_channels)
        .bind(&cm_cids)
        .bind(&cm_uids)
        .fetch_all(&mut **tx)
        .await?;
    }

    if !touched_channels.is_empty() {
        sqlx::query("SELECT id FROM channels WHERE id = ANY($1) ORDER BY id FOR UPDATE")
            .bind(&touched_channels)
            .fetch_all(&mut **tx)
            .await?;
    }

    // 1. Delete ONLY pinned_messages added by this batch in deterministic `(channel_id, message_id)` order (M1).
    for (cid_opt, mid) in pin_entries {
        if let Some(cid) = cid_opt {
            sqlx::query("DELETE FROM pinned_messages WHERE channel_id = $1 AND message_id = $2")
                .bind(cid)
                .bind(mid)
                .execute(&mut **tx)
                .await?;
        } else {
            sqlx::query("DELETE FROM pinned_messages WHERE message_id = $1")
                .bind(mid)
                .execute(&mut **tx)
                .await?;
        }
    }

    // 2. Delete ONLY reactions added by this batch using composite_key (`user_id:emoji`) so
    // live reactions added by real members on existing/merged messages are preserved (M1).
    for (mid, parsed) in rx_entries {
        if let Some((uid, emoji)) = parsed {
            sqlx::query(
                "DELETE FROM reactions WHERE message_id = $1 AND user_id = $2 AND emoji = $3",
            )
            .bind(mid)
            .bind(uid)
            .bind(&emoji)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query("DELETE FROM reactions WHERE message_id = $1")
                .bind(mid)
                .execute(&mut **tx)
                .await?;
        }
    }

    // 3. Preserve post-import live replies under imported thread roots before deleting batch messages (#03)!
    let mut removed_count = 0usize;
    if !msg_ids.is_empty() {
        // Detach any non-batch replies so ON DELETE CASCADE on messages.parent_id NEVER deletes user replies!
        sqlx::query(
            "UPDATE messages SET parent_id = NULL WHERE parent_id = ANY($1) AND NOT (id = ANY($1))",
        )
        .bind(&msg_ids)
        .execute(&mut **tx)
        .await?;

        let r1 = sqlx::query("DELETE FROM messages WHERE id = ANY($1) AND parent_id IS NOT NULL")
            .bind(&msg_ids)
            .execute(&mut **tx)
            .await?;
        let r2 = sqlx::query("DELETE FROM messages WHERE id = ANY($1)")
            .bind(&msg_ids)
            .execute(&mut **tx)
            .await?;
        removed_count += (r1.rows_affected() + r2.rows_affected()) as usize;
    }

    // 4. Delete files inserted by this batch ONLY after locking each file row and confirming
    // zero surviving messages or avatars still reference it, then enqueue durable deletion
    // on the file's OWN storage location so both primary blob & `-thumb` derivative are removed (#22).
    let file_sql = format!(
        "SELECT b.entity_id, b.composite_key FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'file' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_SINGLE_BATCH_ITEM} ORDER BY b.entity_id ASC"
    );
    let file_rows = sqlx::query(sqlx::AssertSqlSafe(file_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    for r in &file_rows {
        let fid: Uuid = r.get("entity_id");
        let fallback_okey: Option<String> = r.get("composite_key");
        let locked_file = sqlx::query(
            "SELECT workspace_id, object_key, storage_backend, storage_endpoint, storage_bucket
             FROM files WHERE id = $1 FOR UPDATE",
        )
        .bind(fid)
        .fetch_optional(&mut **tx)
        .await?;
        let Some(frow) = locked_file else {
            continue;
        };
        let file_ws: Uuid = frow.get("workspace_id");
        if files::is_file_referenced(tx, fid, file_ws).await? {
            continue;
        }
        let db_okey: String = frow.get("object_key");
        let s_backend: Option<String> = frow.get("storage_backend");
        let s_endpoint: Option<String> = frow.get("storage_endpoint");
        let s_bucket: Option<String> = frow.get("storage_bucket");
        let loc = files::FileStorageLocation {
            backend: s_backend.clone(),
            endpoint: s_endpoint.clone(),
            bucket: s_bucket.clone(),
        };
        let key = if !db_okey.is_empty() {
            db_okey
        } else {
            fallback_okey.unwrap_or_default()
        };
        if !key.is_empty() {
            files::lock_storage_object_ref_tx(tx, &key, &loc).await?;
        }
        let del = sqlx::query("DELETE FROM files WHERE id = $1")
            .bind(fid)
            .execute(&mut **tx)
            .await?;
        if del.rows_affected() > 0 {
            removed_count += 1;
            if key.is_empty() || files::is_object_key_referenced_in_files_tx(tx, &key, &loc).await?
            {
                continue;
            }
            sqlx::query(
                "INSERT INTO deleted_storage_objects (id, file_id, object_key, storage_backend, storage_endpoint, storage_bucket)
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(Uuid::new_v4())
            .bind(fid)
            .bind(&key)
            .bind(&s_backend)
            .bind(&s_endpoint)
            .bind(&s_bucket)
            .execute(&mut **tx)
            .await?;
        }
    }

    // 5. Delete ONLY batch-created channels that have ZERO surviving post-import messages (#03)!
    let mut deleted_channels: HashSet<Uuid> = HashSet::new();
    for cid in &ch_ids {
        let has_surviving_msgs: bool =
            sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM messages WHERE channel_id = $1)")
                .bind(cid)
                .fetch_one(&mut **tx)
                .await?;
        if !has_surviving_msgs {
            let d = sqlx::query("DELETE FROM channels WHERE id = $1")
                .bind(cid)
                .execute(&mut **tx)
                .await?;
            if d.rows_affected() > 0 {
                deleted_channels.insert(*cid);
                removed_count += 1;
            }
        }
    }

    // 6. Revoke pre-locked channel_members added to merged channels by this batch (#05)
    for (cid, uid) in cm_pairs {
        if deleted_channels.contains(&cid) {
            continue;
        }
        let has_msg: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE channel_id = $1 AND sender_id = $2)",
        )
        .bind(cid)
        .bind(uid)
        .fetch_one(&mut **tx)
        .await?;
        if !has_msg {
            sqlx::query("DELETE FROM channel_members WHERE channel_id = $1 AND user_id = $2")
                .bind(cid)
                .bind(uid)
                .execute(&mut **tx)
                .await?;
        }
    }

    // 7. Preserve monotonic channels.last_seq high-water mark on all surviving channels!
    // Never lower last_seq after silent import rollback, because channel_members.last_read_seq
    // may already have been advanced to the high-water mark; lowering last_seq would cause future
    // messages to reuse seq numbers <= last_read_seq and falsely appear already read.
    for cid in touched_channels {
        if !deleted_channels.contains(&cid) {
            sqlx::query(
                "UPDATE channels SET last_seq = GREATEST(last_seq, COALESCE((SELECT max(seq) FROM messages WHERE channel_id = $1), 0)) WHERE id = $1",
            )
            .bind(cid)
            .execute(&mut **tx)
            .await?;
        }
    }

    // 8. Delete newly created categories (only if empty)
    let cat_sql = format!(
        "SELECT b.entity_id FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'category' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_SINGLE_BATCH_ITEM}"
    );
    let cat_ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(cat_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    for cat_id in cat_ids {
        let has_chs: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM channel_category_items WHERE category_id = $1)",
        )
        .bind(cat_id)
        .fetch_one(&mut **tx)
        .await?;
        if !has_chs {
            sqlx::query("DELETE FROM channel_categories WHERE id = $1")
                .bind(cat_id)
                .execute(&mut **tx)
                .await?;
        }
    }

    // 9. Remove placeholder memberships created by this batch (if user has no remaining messages)
    let mem_sql = format!(
        "SELECT b.entity_id, b.composite_key FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'membership' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_COMPOSITE_BATCH_ITEM}"
    );
    let mem_rows = sqlx::query(sqlx::AssertSqlSafe(mem_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    for r in mem_rows {
        let uid: Uuid = r.get("entity_id");
        if let Some(ws_str) = r.get::<Option<String>, _>("composite_key")
            && let Ok(ws_id) = Uuid::parse_str(&ws_str)
        {
            let msg_cnt: i64 =
                sqlx::query_scalar("SELECT count(*) FROM messages WHERE sender_id = $1")
                    .bind(uid)
                    .fetch_one(&mut **tx)
                    .await?;
            if msg_cnt == 0 {
                sqlx::query("DELETE FROM memberships WHERE workspace_id = $1 AND user_id = $2")
                    .bind(ws_id)
                    .bind(uid)
                    .execute(&mut **tx)
                    .await?;
            }
        }
    }

    // 10. Clean up placeholder/departed `users` rows created by this batch when no references remain (#1).
    let user_sql = format!(
        "SELECT b.entity_id FROM data_import_batch_items b WHERE b.job_id = $1 AND b.entity_type = 'user' AND b.entity_id IS NOT NULL {SQL_NO_NEWER_SINGLE_BATCH_ITEM}"
    );
    let user_ids: Vec<Uuid> = sqlx::query_scalar(sqlx::AssertSqlSafe(user_sql))
        .bind(job_id)
        .fetch_all(&mut **tx)
        .await?;
    for uid in user_ids {
        let del = sqlx::query(
            "DELETE FROM users u
             WHERE u.id = $1
               AND NOT EXISTS (SELECT 1 FROM memberships WHERE user_id = u.id)
               AND NOT EXISTS (SELECT 1 FROM messages WHERE sender_id = u.id)
               AND NOT EXISTS (SELECT 1 FROM files WHERE uploader_id = u.id)
               AND NOT EXISTS (SELECT 1 FROM channels WHERE created_by = u.id)
               AND NOT EXISTS (SELECT 1 FROM workspaces WHERE created_by = u.id)
               AND NOT EXISTS (SELECT 1 FROM workspace_invites WHERE created_by = u.id)
               AND NOT EXISTS (SELECT 1 FROM incoming_webhooks WHERE created_by = u.id)
               AND NOT EXISTS (SELECT 1 FROM reactions WHERE user_id = u.id)
               AND NOT EXISTS (SELECT 1 FROM pinned_messages WHERE pinned_by = u.id)
               AND NOT EXISTS (SELECT 1 FROM channel_members WHERE user_id = u.id)",
        )
        .bind(uid)
        .execute(&mut **tx)
        .await?;
        if del.rows_affected() > 0 {
            removed_count += 1;
        }
    }

    // X-0e17425001: clear batch items after rolling back so this job's rollback is strictly one-time
    // and can never act as a lingering rollback handle over a future re-import's deterministic IDs.
    sqlx::query("DELETE FROM data_import_batch_items WHERE job_id = $1")
        .bind(job_id)
        .execute(&mut **tx)
        .await?;

    Ok(removed_count)
}

pub async fn cancel_import_job(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<ImportJobDto> {
    let (job, _, _, _, saved_opts) = authorize_import_job(&state.db, job_id, actor_id).await?;

    // Atomically lock workspace -> job row, re-verify suspension and actor/DM authorization
    // inside ONE transaction, claim cancelable status, and roll back any committed batch
    // entities in canonical `workspaces -> data_import_jobs -> channel_members -> channels -> files`
    // lock order before touching object storage (closes TOCTOU bypasses & propagates rollback errors).
    let mut tx = state.db.begin().await?;
    let ws_suspended: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(job.workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_suspended.is_some() {
        return Err(ApiError::Forbidden);
    }

    let locked_job = sqlx::query(
        "SELECT status, options_json, preview_json, requested_by,
                object_key, storage_backend, storage_endpoint, storage_bucket
         FROM data_import_jobs
         WHERE id = $1
         FOR UPDATE",
    )
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let locked_opts: Value = locked_job
        .get::<Option<Value>, _>("options_json")
        .unwrap_or(saved_opts);
    let locked_preview: Option<Value> = locked_job.get("preview_json");
    let locked_requested_by: Uuid = locked_job.get("requested_by");
    let locked_role = require_import_permission_in_tx(
        &mut tx,
        job.workspace_id,
        actor_id,
        &job.source,
        job_includes_dms(&locked_opts),
    )
    .await?;
    if locked_role != "owner"
        && locked_requested_by != actor_id
        && preview_has_dms(locked_preview.as_ref())
    {
        return Err(ApiError::Forbidden);
    }

    let status: String = locked_job.get("status");
    if !matches!(status.as_str(), "previewed" | "queued" | "running") {
        return Err(ApiError::conflict(
            "import_cannot_cancel",
            "仅预检中或执行中的导入任务可取消",
        ));
    }

    let okey: Option<String> = locked_job.get("object_key");
    let loc = FileStorageLocation {
        backend: locked_job.get("storage_backend"),
        endpoint: locked_job.get("storage_endpoint"),
        bucket: locked_job.get("storage_bucket"),
    };

    sqlx::query(
        "UPDATE data_import_jobs
         SET status = 'canceled', stage = 'failed', progress_detail = 'canceled', completed_at = now()
         WHERE id = $1",
    )
    .bind(job_id)
    .execute(&mut *tx)
    .await?;

    let has_batch_items: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM data_import_batch_items WHERE job_id = $1)",
    )
    .bind(job_id)
    .fetch_one(&mut *tx)
    .await?;
    let did_rollback = if has_batch_items {
        rollback_batch_entities_tx(&mut tx, job_id).await?;
        true
    } else {
        false
    };
    tx.commit().await?;

    // Delete staged archive object after commit; preserve object_key on failure so stale sweeper retries (#19).
    if let Some(key) = okey {
        let deleted = match state.resolve_storage_for_location(&loc).await {
            Ok(storage) => match storage.delete(&key).await {
                Ok(()) => true,
                Err(_) => !storage.exists(&key).await.unwrap_or(true),
            },
            Err(_) => false,
        };
        if deleted {
            let _ = sqlx::query("UPDATE data_import_jobs SET object_key = NULL WHERE id = $1")
                .bind(job_id)
                .execute(&state.db)
                .await;
        }
    }
    if did_rollback {
        let _ = files::flush_deleted_storage_objects(state, 256).await;
    }

    audit::log(
        &state.db,
        Some(job.workspace_id),
        Some(actor_id),
        "workspace.import.canceled",
        "import_job",
        job_id.to_string(),
        json!({ "source": job.source }),
        ip,
    )
    .await;

    get_import_job_raw(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)
}

pub async fn rollback_import_job(
    state: &AppState,
    job_id: Uuid,
    actor_id: Uuid,
    ip: Option<String>,
) -> ApiResult<ImportJobDto> {
    let (job, _, _, _, saved_opts) = authorize_import_job(&state.db, job_id, actor_id).await?;

    // Atomically lock workspace (`FOR UPDATE`) -> job row (`FOR UPDATE`), re-verify workspace
    // suspension, `read_only_frozen` writability, actor permissions, and rollback eligibility,
    // then roll back batch entities and transition status to `rolled_back` in ONE transaction
    // preserving canonical `workspaces -> data_import_jobs -> channel_members -> channels -> files`
    // lock order (#22, X-0e17425001).
    let mut tx = state.db.begin().await?;
    let ws_suspended: Option<chrono::DateTime<Utc>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR UPDATE")
            .bind(job.workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(ApiError::NotFound)?;
    if ws_suspended.is_some() {
        return Err(ApiError::Forbidden);
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, job.workspace_id).await?;

    let locked_job = sqlx::query(
        "SELECT status, rollback_expires_at, completed_at, created_at, options_json, preview_json, requested_by
         FROM data_import_jobs WHERE id = $1 FOR UPDATE",
    )
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;
    let locked_opts: Value = locked_job
        .get::<Option<Value>, _>("options_json")
        .unwrap_or(saved_opts);
    let locked_preview: Option<Value> = locked_job.get("preview_json");
    let locked_requested_by: Uuid = locked_job.get("requested_by");
    let locked_role = require_import_permission_in_tx(
        &mut tx,
        job.workspace_id,
        actor_id,
        &job.source,
        job_includes_dms(&locked_opts),
    )
    .await?;
    if locked_role != "owner"
        && locked_requested_by != actor_id
        && preview_has_dms(locked_preview.as_ref())
    {
        return Err(ApiError::Forbidden);
    }

    let status: String = locked_job.get("status");
    let rollback_exp: Option<chrono::DateTime<Utc>> = locked_job.get("rollback_expires_at");
    let completed_at: Option<chrono::DateTime<Utc>> = locked_job.get("completed_at");
    let created_at: chrono::DateTime<Utc> = locked_job.get("created_at");
    let has_batch_items: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM data_import_batch_items WHERE job_id = $1)",
    )
    .bind(job_id)
    .fetch_one(&mut *tx)
    .await?;
    if status != "completed"
        && !(matches!(status.as_str(), "failed" | "canceled") && has_batch_items)
    {
        return Err(ApiError::conflict(
            "import_cannot_rollback",
            "仅已完成或包含已提交批次的导入任务可执行撤销回滚",
        ));
    }
    // Enforce the 24-hour rollback expiry window on completed, failed, AND canceled jobs (X-0e17425001).
    let now = Utc::now();
    let effective_exp = if status == "completed" {
        rollback_exp
    } else {
        Some(rollback_exp.unwrap_or_else(|| {
            completed_at.unwrap_or(created_at) + ChronoDuration::hours(ROLLBACK_WINDOW_HOURS)
        }))
    };
    if !effective_exp.is_some_and(|exp| exp > now) {
        return Err(ApiError::conflict(
            "import_rollback_expired",
            "该导入批次已超过 24 小时安全回滚期",
        ));
    }

    let removed = rollback_batch_entities_tx(&mut tx, job_id).await?;
    sqlx::query(
        "UPDATE data_import_jobs SET status = 'rolled_back', stage = 'rolled_back', progress_detail = 'rolled_back', rolled_back_at = now() WHERE id = $1",
    )
    .bind(job_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let _ = files::flush_deleted_storage_objects(state, 256).await;

    audit::log(
        &state.db,
        Some(job.workspace_id),
        Some(actor_id),
        "workspace.import.rolled_back",
        "import_job",
        job_id.to_string(),
        json!({ "source": job.source, "removed_entities": removed }),
        ip,
    )
    .await;

    get_import_job_raw(&state.db, job_id)
        .await?
        .ok_or(ApiError::NotFound)
}

// ============================================================================
// Staged Import Archive GC Protection, Startup Reconciliation & Cleanup (#19, #32)
// ============================================================================

pub async fn reconcile_interrupted_imports(pool: &PgPool) -> Result<usize> {
    let res = sqlx::query(
        "UPDATE data_import_jobs
         SET status = 'failed', stage = 'failed', error_message = 'interrupted_by_server_restart', completed_at = now()
         WHERE status IN ('queued', 'running')",
    )
    .execute(pool)
    .await?;
    Ok(res.rows_affected() as usize)
}

pub async fn active_import_staged_keys(pool: &PgPool) -> Result<Vec<String>> {
    let keys: Vec<String> =
        sqlx::query_scalar("SELECT object_key FROM data_import_jobs WHERE object_key IS NOT NULL")
            .fetch_all(pool)
            .await?;
    Ok(keys)
}

pub async fn purge_stale_staged_imports(state: &AppState) -> Result<usize> {
    let cutoff = Utc::now() - ChronoDuration::hours(STAGED_PREVIEW_TTL_HOURS);
    let staging_cutoff = Utc::now() - ChronoDuration::minutes(20);
    let rows = sqlx::query(
        "SELECT id, status, object_key, storage_backend, storage_endpoint, storage_bucket
         FROM data_import_jobs
         WHERE object_key IS NOT NULL
           AND ((status = 'previewed' AND created_at < $1)
                OR (status = 'staging' AND created_at < $2)
                OR status IN ('failed', 'canceled', 'completed', 'rolled_back'))
         LIMIT 64",
    )
    .bind(cutoff)
    .bind(staging_cutoff)
    .fetch_all(&state.db)
    .await?;
    let mut count = 0usize;
    for r in rows {
        let id: Uuid = r.get("id");
        let status: String = r.get("status");
        let okey: Option<String> = r.get("object_key");
        let loc = FileStorageLocation {
            backend: r.get("storage_backend"),
            endpoint: r.get("storage_endpoint"),
            bucket: r.get("storage_bucket"),
        };
        // Atomically claim stale 'previewed'/'staging' rows BEFORE deleting storage so a concurrent
        // upload or start_import_job cannot have its staged archive deleted out from under it (R12).
        if status == "previewed" || status == "staging" {
            let reason = if status == "staging" {
                "staging_expired"
            } else {
                "preview_expired"
            };
            let claimed = sqlx::query(
                "UPDATE data_import_jobs
                 SET status = 'canceled', stage = 'canceled', progress_detail = $2, completed_at = COALESCE(completed_at, now())
                 WHERE id = $1 AND status = $3",
            )
            .bind(id)
            .bind(reason)
            .bind(&status)
            .execute(&state.db)
            .await?;
            if claimed.rows_affected() == 0 {
                continue;
            }
        }
        let deleted = if let Some(k) = okey {
            match state.resolve_storage_for_location(&loc).await {
                Ok(storage) => match storage.delete(&k).await {
                    Ok(()) => true,
                    Err(_) => !storage.exists(&k).await.unwrap_or(true),
                },
                Err(_) => false,
            }
        } else {
            true
        };
        // Only clear object_key after confirmed deletion so failed deletes retry next cycle (#19)!
        if !deleted {
            continue;
        }
        sqlx::query("UPDATE data_import_jobs SET object_key = NULL WHERE id = $1")
            .bind(id)
            .execute(&state.db)
            .await?;
        count += 1;
    }
    Ok(count)
}

// ============================================================================
// Unified CLI Runner (`--import-slack / --import-mattermost / --import-zulip / --import-rocketchat / --import-discord`)
// ============================================================================

#[derive(Debug, Clone)]
pub struct CliImportArgs {
    pub source: String,
    pub archive_path: std::path::PathBuf,
    pub workspace_slug_or_id: String,
    pub storage_dir: std::path::PathBuf,
    pub dry_run: bool,
    pub team_filter: Option<String>,
    pub zulip_topic_mode: Option<String>,
    pub slack_token: Option<String>,
    pub passphrase: Option<String>,
    pub include_dms: bool,
    pub conflict_mode: String, // merge | prefix | skip
}

#[derive(Debug, Clone)]
pub struct CliImportSummary {
    pub source: String,
    pub workspace_id: Uuid,
    pub dry_run: bool,
    pub job_id: Option<Uuid>,
    pub channels: i64,
    pub merged_channels: i64,
    pub users: i64,
    pub messages: i64,
    pub threads: i64,
    pub files: i64,
    pub skipped_files: i64,
}

pub async fn run_cli_platform_import(
    pool: &PgPool,
    args: &CliImportArgs,
) -> Result<CliImportSummary> {
    ensure!(
        is_valid_source(&args.source),
        "unsupported source `{}`",
        args.source
    );
    let raw_bytes = tokio::fs::read(&args.archive_path).await.with_context(|| {
        format!(
            "failed to read import archive `{}`",
            args.archive_path.display()
        )
    })?;

    // Resolve target workspace by UUID or slug
    let ws_row = if let Ok(ws_id) = Uuid::parse_str(args.workspace_slug_or_id.trim()) {
        sqlx::query("SELECT id, created_by FROM workspaces WHERE id = $1")
            .bind(ws_id)
            .fetch_optional(pool)
            .await?
    } else {
        sqlx::query("SELECT id, created_by FROM workspaces WHERE lower(slug) = lower($1)")
            .bind(args.workspace_slug_or_id.trim())
            .fetch_optional(pool)
            .await?
    }
    .with_context(|| format!("workspace `{}` not found", args.workspace_slug_or_id))?;
    let ws_id: Uuid = ws_row.get("id");
    let actor_id: Uuid = ws_row.get("created_by");

    let parse_opts = ParseOptions {
        team_filter: args.team_filter.clone(),
        zulip_topic_mode: args.zulip_topic_mode.clone(),
        passphrase: args.passphrase.clone(),
        allow_encrypted_preview_without_passphrase: false,
        limits: super::parsers::ArchiveReadLimits::default(),
    };
    let archive = parse_source_archive(&args.source, &raw_bytes, &parse_opts)?;

    if args.dry_run {
        let threads = archive
            .messages
            .iter()
            .filter(|m| m.parent_source_id.is_some())
            .count() as i64;
        return Ok(CliImportSummary {
            source: args.source.clone(),
            workspace_id: ws_id,
            dry_run: true,
            job_id: None,
            channels: archive.channels.len() as i64,
            merged_channels: 0,
            users: archive.users.len() as i64,
            messages: archive.messages.len() as i64,
            threads,
            files: archive.files.len() as i64,
            skipped_files: 0,
        });
    }

    let job_id = Uuid::new_v4();
    let fname = args
        .archive_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("cli-import")
        .to_string();
    let cli_opts = json!({
        "team_filter": args.team_filter,
        "zulip_topic_mode": args.zulip_topic_mode,
        "include_direct_messages": args.include_dms,
        "conflict_mode": args.conflict_mode,
        "origin": "cli",
    });
    sqlx::query(
        "INSERT INTO data_import_jobs (id, workspace_id, requested_by, source, file_name, file_size_bytes, status, progress_pct, stage, progress_detail, options_json)
         VALUES ($1, $2, $3, $4, $5, $6, 'running', 10, 'parsing', 'cli', $7)",
    )
    .bind(job_id)
    .bind(ws_id)
    .bind(actor_id)
    .bind(&args.source)
    .bind(&fname)
    .bind(raw_bytes.len() as i64)
    .bind(cli_opts)
    .execute(pool)
    .await?;

    let stats = match async {
        let conflict_action = match args.conflict_mode.as_str() {
            "prefix" => "prefix",
            "skip" => "skip",
            _ => "merge",
        };
        let existing_names: HashSet<String> = sqlx::query_scalar::<_, String>(
            "SELECT lower(name) FROM channels WHERE workspace_id = $1",
        )
        .bind(ws_id)
        .fetch_all(pool)
        .await?
        .into_iter()
        .collect();

        let channel_overrides: Vec<ImportChannelOverride> = archive
            .channels
            .iter()
            .map(|c| {
                // Strictly scope --include-dms to `direct` channels ONLY; never bypass private
                // or unverified-visibility (e.g. Discord guild) channel boundaries (H1).
                let selected = !c.archived
                    && ((c.kind == "public" && c.visibility_verified)
                        || (c.kind == "direct" && args.include_dms));
                let is_conflict =
                    c.kind != "direct" && existing_names.contains(&c.name.to_ascii_lowercase());
                let action = if !selected {
                    "skip"
                } else if is_conflict {
                    conflict_action
                } else {
                    "create"
                };
                ImportChannelOverride {
                    source_id: c.source_id.clone(),
                    selected,
                    action: action.into(),
                    prefix: Some(args.source.clone()),
                }
            })
            .collect();

        let req = StartImportRequest {
            team_filter: args.team_filter.clone(),
            zulip_topic_mode: args.zulip_topic_mode.clone(),
            slack_token: if args.source == "slack" {
                args.slack_token.clone()
            } else {
                None
            },
            passphrase: args.passphrase.clone(),
            include_direct_messages: args.include_dms,
            preserve_threads_reactions_pins: true,
            silent_import: true,
            channel_overrides,
            member_overrides: Vec::new(),
        };

        tokio::fs::create_dir_all(&args.storage_dir).await?;
        let storage = crate::storage::LocalStorage::new(args.storage_dir.clone());
        let local_loc = FileStorageLocation {
            backend: Some("local".into()),
            endpoint: None,
            bucket: None,
        };
        execute_normalized_import(
            pool,
            &storage,
            Some(&local_loc),
            job_id,
            ws_id,
            actor_id,
            &archive,
            &req,
            None,
            true,
        )
        .await
    }
    .await
    {
        Ok(s) => s,
        Err(err) => {
            let msg: String = err.to_string().chars().take(400).collect();
            let _ = sqlx::query(
                "UPDATE data_import_jobs SET status = 'failed', stage = 'failed', error_message = $2, completed_at = now() WHERE id = $1",
            )
            .bind(job_id)
            .bind(msg)
            .execute(pool)
            .await;
            return Err(err);
        }
    };

    Ok(CliImportSummary {
        source: args.source.clone(),
        workspace_id: ws_id,
        dry_run: false,
        job_id: Some(job_id),
        channels: stats.imported_channels,
        merged_channels: stats.merged_channels,
        users: stats.matched_users + stats.placeholder_users,
        messages: stats.imported_messages,
        threads: stats.imported_threads,
        files: stats.imported_files,
        skipped_files: stats.skipped_files,
    })
}

pub fn default_storage_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(
        std::env::var("FILES_DIR").unwrap_or_else(|_| "./data/files".to_string()),
    )
}

pub fn parse_cli_source_flag(flag: &str) -> Option<&'static str> {
    match flag {
        "--import-slack" => Some("slack"),
        "--import-mattermost" => Some("mattermost"),
        "--import-zulip" => Some("zulip"),
        "--import-rocketchat" => Some("rocketchat"),
        "--import-discord" => Some("discord"),
        _ => None,
    }
}

pub fn ensure_archive_exists(path: &Path) -> Result<()> {
    ensure!(
        path.is_file(),
        "import archive file not found: `{}`",
        path.display()
    );
    Ok(())
}
