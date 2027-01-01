//! OarChat Issues — Native Linear-style Issue Tracking, Triage, Cycles & Projects.
//!
//! Security & Architecture Invariants:
//! - Strict 4-Role RBAC:
//!   - `Owner` / `Admin`: full workspace CRUD, triage, cycles, projects, git webhooks.
//!   - `Member`: read/write workspace issues, triage decisions, subtasks, comments, cycles/projects.
//!   - `Guest`: `403` on global triage, global projects, Beacon-sourced issues, and any channel
//!     the guest is not a member of; scoped strictly to non-sensitive issues linked to their
//!     invited channel(s).
//! - Live Channel Cards (`messages.body["issue_card"]`): posted via server-controlled integration
//!   message helpers and automatically refreshed (`message.updated`) whenever issue status,
//!   priority, assignee, title, or subtasks change.
//! - Zero-Peek & Guest redaction: Beacon-sourced or triage cards are redacted for Guests across
//!   HTTP, WebSocket, and exports.

use crate::auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{attach_issue_card, normalize_body_full_with_limits_and_card};
use crate::state::AppState;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, header};
use chrono::{DateTime, Duration, Utc};
use oarchat_protocol::{
    ALL_ISSUE_BRANCH_FORMATS, ALL_ISSUE_PRIORITIES, ALL_ISSUE_STATUSES, BatchDeleteIssuesRequest,
    BatchDeleteIssuesResponse, BatchUpdateIssuesRequest, BatchUpdateIssuesResponse,
    CreateIssueCommentRequest, CreateIssueCycleRequest, CreateIssueGitWebhookRequest,
    CreateIssueGitWebhookResponse, CreateIssueLabelRequest, CreateIssueProjectRequest,
    CreateIssueRequest, CreateIssueResponse, CreateIssueSubtaskRequest, DeleteIssueLabelResponse,
    DeleteIssueProjectResponse, ISSUE_LABEL_TONES, ISSUE_PRIORITY_MEDIUM, ISSUE_STATUS_BACKLOG,
    ISSUE_STATUS_DONE, ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO,
    ISSUE_STATUS_TRIAGE, IssueActivityDto, IssueBurnupPointDto, IssueCycleDto, IssueDto,
    IssueGitBranchConfigDto, IssueGitWebhookDto, IssueGitWebhookPayload, IssueGitWebhookResponse,
    IssueLabelDto, IssueProjectDto, IssueSubtaskDto, IssuesWorkspaceOverviewResponse,
    MAX_LABELS_PER_ISSUE, TriageDecisionRequest, TriageDecisionResponse,
    UpdateIssueGitBranchConfigRequest, UpdateIssueLabelRequest, UpdateIssueProjectRequest,
    UpdateIssueRequest, UpdateIssueSubtaskRequest, default_issue_label_tone,
    generate_issue_git_branch, normalize_issue_branch_prefix, normalize_issue_key_prefix,
    normalize_project_iso_date, sanitize_custom_git_branch,
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Postgres, Row, Transaction};
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

type St = State<AppState>;

const ISSUE_WRITE_LIMIT_PER_MIN: u32 = 90;
const MAX_ISSUES_PER_WORKSPACE: i64 = 10_000;
const MAX_SUBTASKS_PER_ISSUE: i64 = 50;
const MAX_BATCH_IDS: usize = 100;
const MAX_WORKSPACE_LABELS: i64 = 200;
const ISSUE_SYSTEM_SENDER_NAME: &str = "OarChat Issues";

#[derive(Debug, Default, Deserialize)]
pub struct ListIssuesQuery {
    #[serde(default)]
    pub channel_id: Option<Uuid>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub assignee_id: Option<Uuid>,
    #[serde(default)]
    pub project_id: Option<Uuid>,
    #[serde(default)]
    pub cycle_id: Option<Uuid>,
    #[serde(default)]
    pub q: Option<String>,
}

async fn authenticate_user(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
    let raw = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or(ApiError::Unauthorized)?;
    if raw.starts_with("ocm_live_") || raw.starts_with("oca_live_") {
        return Err(ApiError::forbidden(
            "issue_agent_token_forbidden",
            "Agent tokens cannot access workspace issue endpoints",
        ));
    }
    let (user_id, _, _) = auth::require_ws_session(raw, state).await?;
    Ok(user_id)
}

async fn require_workspace_member(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<(Uuid, String)> {
    let user_id = authenticate_user(state, headers).await?;
    let role = db::workspace_role(&state.db, workspace_id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((user_id, role))
}

async fn require_non_guest(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<(Uuid, String)> {
    let (user_id, role) = require_workspace_member(state, headers, workspace_id).await?;
    if role == "guest" {
        return Err(ApiError::forbidden(
            "guest_issues_forbidden",
            "External guests can only access issues linked to their invited channels",
        ));
    }
    Ok((user_id, role))
}

async fn enforce_issue_write_rate(
    state: &AppState,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    crate::api::enforce_rate(
        state,
        "issues_write",
        &format!("{workspace_id}:{user_id}"),
        ISSUE_WRITE_LIMIT_PER_MIN,
        60,
    )
    .await
}

fn normalize_status(raw: Option<&str>, default: &str) -> ApiResult<String> {
    let s = raw.unwrap_or(default).trim().to_ascii_lowercase();
    if ALL_ISSUE_STATUSES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(ApiError::bad_request(
            "invalid_issue_status",
            "Unsupported issue status",
        ))
    }
}

fn normalize_priority(raw: Option<&str>, default: &str) -> ApiResult<String> {
    let s = raw.unwrap_or(default).trim().to_ascii_lowercase();
    if ALL_ISSUE_PRIORITIES.contains(&s.as_str()) {
        Ok(s)
    } else {
        Err(ApiError::bad_request(
            "invalid_issue_priority",
            "Unsupported issue priority",
        ))
    }
}

fn normalize_project_date_opt(raw: Option<&str>) -> ApiResult<Option<String>> {
    match raw {
        None => Ok(None),
        Some(s) => normalize_project_iso_date(s).map_err(|_| {
            ApiError::bad_request("invalid_project_date", "Project date must be YYYY-MM-DD")
        }),
    }
}

fn validate_project_date_range(start: Option<&str>, target: Option<&str>) -> ApiResult<()> {
    if let (Some(s), Some(t)) = (start, target)
        && s > t
    {
        return Err(ApiError::bad_request(
            "invalid_project_date_range",
            "Project start date must be on or before target date",
        ));
    }
    Ok(())
}

fn normalize_project_status(raw: Option<&str>) -> ApiResult<String> {
    let s = raw.unwrap_or("in_progress").trim().to_ascii_lowercase();
    if matches!(
        s.as_str(),
        "in_progress" | "near_launch" | "planned" | "completed" | "paused"
    ) {
        Ok(s)
    } else {
        Err(ApiError::bad_request(
            "invalid_project_status",
            "Unsupported project status",
        ))
    }
}

fn normalize_cycle_status(raw: Option<&str>) -> ApiResult<String> {
    let s = raw.unwrap_or("active").trim().to_ascii_lowercase();
    if matches!(s.as_str(), "active" | "upcoming" | "completed") {
        Ok(s)
    } else {
        Err(ApiError::bad_request(
            "invalid_cycle_status",
            "Unsupported cycle status",
        ))
    }
}

fn normalize_source_type(raw: Option<&str>) -> ApiResult<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    let lower = s.to_ascii_lowercase();
    if matches!(lower.as_str(), "chat" | "beacon" | "support" | "github") {
        Ok(Some(lower))
    } else {
        Err(ApiError::bad_request(
            "invalid_source_type",
            "Unsupported issue source type",
        ))
    }
}

async fn verify_source_message_in_ws(
    pool: &PgPool,
    workspace_id: Uuid,
    message_id: Uuid,
    user_id: Uuid,
    role: &str,
) -> ApiResult<()> {
    let row = sqlx::query(
        "SELECT c.id AS channel_id, c.kind,
                EXISTS(SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $3) AS is_member
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         WHERE m.id = $1 AND c.workspace_id = $2",
    )
    .bind(message_id)
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        ApiError::bad_request(
            "invalid_source_message_id",
            "Source message not found in workspace",
        )
    })?;
    let kind: String = row.get("kind");
    let is_member: bool = row.get("is_member");
    if kind == "direct" {
        return Err(ApiError::bad_request(
            "direct_channel_not_linkable",
            "Private DMs cannot be linked to workspace issues",
        ));
    }
    if role == "guest" && !is_member {
        return Err(ApiError::forbidden(
            "guest_channel_forbidden",
            "Guest is not a member of the source message channel",
        ));
    }
    if kind == "private" && !is_member && role != "owner" && role != "admin" {
        return Err(ApiError::forbidden(
            "private_channel_forbidden",
            "You do not have access to the source message channel",
        ));
    }
    Ok(())
}

/// Prevents cross-workspace FK injection for assignee, project, and cycle references,
/// and enforces private-channel visibility when linking an issue to a project.
async fn verify_workspace_issue_refs(
    pool: &PgPool,
    workspace_id: Uuid,
    user_id: Uuid,
    role: &str,
    assignee_id: Option<Uuid>,
    project_id: Option<Uuid>,
    cycle_id: Option<Uuid>,
) -> ApiResult<()> {
    if let Some(uid) = assignee_id {
        let is_ws_member = db::workspace_role(pool, workspace_id, uid).await?.is_some();
        if !is_ws_member {
            return Err(ApiError::bad_request(
                "invalid_assignee_id",
                "Assignee must be a member of the workspace",
            ));
        }
    }
    if let Some(pid) = project_id {
        let row = sqlx::query(
            "SELECT channel_id FROM issue_projects WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
        )
        .bind(pid)
        .bind(workspace_id)
        .fetch_optional(pool)
        .await?
        .ok_or_else(|| {
            ApiError::bad_request("invalid_project_id", "Project not found in workspace")
        })?;
        let proj_channel_id: Option<Uuid> = row.get("channel_id");
        if let Some(cid) = proj_channel_id {
            let _ = verify_channel_access_in_ws(pool, workspace_id, cid, user_id, role).await?;
        }
    }
    if let Some(cid) = cycle_id {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM issue_cycles WHERE id = $1 AND workspace_id = $2)",
        )
        .bind(cid)
        .bind(workspace_id)
        .fetch_one(pool)
        .await?;
        if !exists {
            return Err(ApiError::bad_request(
                "invalid_cycle_id",
                "Cycle not found in workspace",
            ));
        }
    }
    Ok(())
}

async fn verify_guest_assignee_in_channel(
    pool: &PgPool,
    channel_id: Uuid,
    assignee_id: Uuid,
) -> ApiResult<()> {
    let in_ch: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
    )
    .bind(channel_id)
    .bind(assignee_id)
    .fetch_one(pool)
    .await?;
    if !in_ch {
        return Err(ApiError::forbidden(
            "guest_assignee_forbidden",
            "Guests can only assign issues to members of the linked channel",
        ));
    }
    Ok(())
}

fn normalize_optional_bounded_text(
    raw: Option<&str>,
    max_chars: usize,
    code: &'static str,
    message: &'static str,
) -> ApiResult<Option<String>> {
    let Some(trimmed) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if trimmed.chars().count() > max_chars {
        return Err(ApiError::bad_request(code, message));
    }
    Ok(Some(trimmed.to_string()))
}

fn escape_ilike(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        if matches!(ch, '\\' | '%' | '_') {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

fn normalize_title(raw: &str) -> ApiResult<String> {
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return Err(ApiError::bad_request(
            "issue_title_empty",
            "Issue title cannot be empty",
        ));
    }
    if clean.chars().count() > 200 {
        return Err(ApiError::bad_request(
            "issue_title_too_long",
            "Issue title cannot exceed 200 characters",
        ));
    }
    Ok(clean)
}

fn normalize_description(raw: &str) -> ApiResult<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > 20_000 {
        return Err(ApiError::bad_request(
            "issue_description_too_long",
            "Issue description cannot exceed 20,000 characters",
        ));
    }
    Ok(trimmed.to_string())
}

fn normalize_labels(raw: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for l in raw {
        let clean: String = l.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.is_empty() || clean.chars().count() > 32 {
            continue;
        }
        let key = clean.to_ascii_lowercase();
        if seen.insert(key) {
            out.push(clean);
            if out.len() >= MAX_LABELS_PER_ISSUE {
                break;
            }
        }
    }
    out
}

fn normalize_label_name(raw: &str) -> ApiResult<String> {
    let clean: String = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() {
        return Err(ApiError::bad_request(
            "issue_label_name_empty",
            "Label name cannot be empty",
        ));
    }
    if clean.chars().count() > 32 {
        return Err(ApiError::bad_request(
            "issue_label_name_too_long",
            "Label name cannot exceed 32 characters",
        ));
    }
    Ok(clean)
}

fn normalize_label_color(raw: Option<&str>, fallback_name: &str) -> ApiResult<String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(default_issue_label_tone(fallback_name).to_string()),
        Some(c) => {
            let lc = c.to_ascii_lowercase();
            if ISSUE_LABEL_TONES.contains(&lc.as_str()) {
                Ok(lc)
            } else {
                Err(ApiError::bad_request(
                    "invalid_issue_label_color",
                    "Unsupported label color tone",
                ))
            }
        }
    }
}

fn normalize_label_description(raw: &str) -> ApiResult<String> {
    let clean = raw.trim();
    if clean.chars().count() > 160 {
        return Err(ApiError::bad_request(
            "issue_label_description_too_long",
            "Label description cannot exceed 160 characters",
        ));
    }
    Ok(clean.to_string())
}

fn apply_batch_label_delta(current: &[String], add: &[String], remove: &[String]) -> Vec<String> {
    let remove_keys: HashSet<String> = remove
        .iter()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let mut next: Vec<String> = current
        .iter()
        .filter(|s| !remove_keys.contains(&s.trim().to_ascii_lowercase()))
        .cloned()
        .collect();
    for a in add {
        next.push(a.clone());
    }
    normalize_labels(&next)
}

async fn ensure_workspace_labels_for_names(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
    labels: &[String],
) -> ApiResult<()> {
    if labels.is_empty() {
        return Ok(());
    }
    let existing_count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM issue_labels WHERE workspace_id = $1")
            .bind(workspace_id)
            .fetch_one(&mut **tx)
            .await?;
    let mut remaining = (MAX_WORKSPACE_LABELS - existing_count).max(0);
    if remaining == 0 {
        return Ok(());
    }
    for name in labels {
        if remaining == 0 {
            break;
        }
        let name_lower = name.to_ascii_lowercase();
        let tone = default_issue_label_tone(name);
        let res = sqlx::query(
            "INSERT INTO issue_labels (id, workspace_id, name, name_lower, color_token, description)
             VALUES ($1, $2, $3, $4, $5, '')
             ON CONFLICT (workspace_id, name_lower) DO NOTHING",
        )
        .bind(Uuid::new_v4())
        .bind(workspace_id)
        .bind(name)
        .bind(&name_lower)
        .bind(tone)
        .execute(&mut **tx)
        .await?;
        if res.rows_affected() > 0 {
            remaining -= 1;
        }
    }
    Ok(())
}

/// Strictly read-only workspace label directory with usage counts derived from visible issues.
/// Never mutates `issue_labels` on `GET` requests (including Guest reads).
async fn load_workspace_labels(
    pool: &PgPool,
    workspace_id: Uuid,
    visible_issues: &[IssueDto],
) -> ApiResult<Vec<IssueLabelDto>> {
    let mut usage_by_lower: HashMap<String, (String, u32)> = HashMap::new();
    for iss in visible_issues {
        for lb in &iss.labels {
            let key = lb.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let entry = usage_by_lower.entry(key).or_insert_with(|| (lb.clone(), 0));
            entry.1 += 1;
        }
    }

    let rows = sqlx::query(
        "SELECT id, workspace_id, name, name_lower, color_token, description, created_at, updated_at
         FROM issue_labels
         WHERE workspace_id = $1
         ORDER BY name_lower ASC",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;

    let mut seen: HashSet<String> = HashSet::new();
    let mut out: Vec<IssueLabelDto> = Vec::with_capacity(rows.len() + usage_by_lower.len());
    for r in rows {
        let name_lower: String = r.get("name_lower");
        seen.insert(name_lower.clone());
        let cnt = usage_by_lower.get(&name_lower).map_or(0, |v| v.1);
        out.push(IssueLabelDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            name: r.get("name"),
            color_token: r.get("color_token"),
            description: r.get("description"),
            issue_count: cnt,
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        });
    }

    // Surface any legacy labels still present on issues before 0093_issue_labels.sql ran
    // purely in memory with deterministic fallback IDs (strictly read-only).
    let now = Utc::now();
    for (lower, (display_name, cnt)) in usage_by_lower {
        if seen.insert(lower.clone()) {
            let tone = default_issue_label_tone(&display_name).to_string();
            let mut hasher = Sha256::new();
            hasher.update(workspace_id.as_bytes());
            hasher.update(b":issue-label:");
            hasher.update(lower.as_bytes());
            let digest = hasher.finalize();
            let mut id_bytes = [0u8; 16];
            id_bytes.copy_from_slice(&digest[..16]);
            let fallback_id = Uuid::from_bytes(id_bytes);
            out.push(IssueLabelDto {
                id: fallback_id,
                workspace_id,
                name: display_name,
                color_token: tone,
                description: String::new(),
                issue_count: cnt,
                created_at: now,
                updated_at: now,
            });
        }
    }
    out.sort_by(|a, b| {
        b.issue_count.cmp(&a.issue_count).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    Ok(out)
}

#[cfg(test)]
pub(crate) fn slugify_branch(issue_key: &str, title: &str) -> String {
    let key_lc = issue_key.to_ascii_lowercase();
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 32 {
            break;
        }
    }
    let slug = slug.trim_matches('-');
    if slug.is_empty() {
        format!("feat/{key_lc}")
    } else {
        format!("feat/{key_lc}-{slug}")
    }
}

/// Extracts uppercase issue keys such as `OAR-142` from branch names, PR titles, or commit text.
pub fn extract_issue_keys(text: &str) -> Vec<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i].is_ascii_alphabetic() {
            let start = i;
            if start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_') {
                i += 1;
                continue;
            }
            while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
                i += 1;
            }
            let alpha_len = i - start;
            if (2..=6).contains(&alpha_len) && bytes.get(i) == Some(&b'-') {
                let d_start = i + 1;
                let mut d_end = d_start;
                while d_end < bytes.len() && bytes[d_end].is_ascii_digit() {
                    d_end += 1;
                }
                let boundary_ok = d_end == bytes.len() || !bytes[d_end].is_ascii_alphanumeric();
                if d_end > d_start && (d_end - d_start) <= 6 && boundary_ok {
                    let key = format!(
                        "{}-{}",
                        text[start..i].to_ascii_uppercase(),
                        &text[d_start..d_end]
                    );
                    if seen.insert(key.clone()) {
                        out.push(key);
                    }
                    i = d_end;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

async fn user_display_name(pool: &PgPool, user_id: Uuid) -> String {
    sqlx::query_scalar::<_, String>("SELECT display_name FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
        .unwrap_or_else(|| "Member".to_string())
}

async fn verify_channel_access_in_ws(
    pool: &PgPool,
    workspace_id: Uuid,
    channel_id: Uuid,
    user_id: Uuid,
    role: &str,
) -> ApiResult<String> {
    let row = sqlx::query(
        "SELECT c.name, c.kind,
                EXISTS(SELECT 1 FROM channel_members cm WHERE cm.channel_id = c.id AND cm.user_id = $3) AS is_member
         FROM channels c
         WHERE c.id = $1 AND c.workspace_id = $2",
    )
    .bind(channel_id)
    .bind(workspace_id)
    .bind(user_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| ApiError::bad_request("invalid_channel_id", "Channel not found in workspace"))?;
    let name: String = row.get("name");
    let kind: String = row.get("kind");
    let is_member: bool = row.get("is_member");
    if kind == "direct" {
        return Err(ApiError::bad_request(
            "direct_channel_not_linkable",
            "Private DMs cannot be linked to workspace issues",
        ));
    }
    if role == "guest" && !is_member {
        return Err(ApiError::forbidden(
            "guest_channel_forbidden",
            "Guest is not a member of the target channel",
        ));
    }
    if kind == "private" && !is_member && role != "owner" && role != "admin" {
        return Err(ApiError::forbidden(
            "private_channel_forbidden",
            "You do not have access to the target private channel",
        ));
    }
    Ok(name)
}

async fn hydrate_issues_by_ids(pool: &PgPool, ids: &[Uuid]) -> ApiResult<Vec<IssueDto>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query(
        "SELECT i.id, i.workspace_id, i.number, i.issue_key, i.title, i.description,
                i.status, i.priority, i.assignee_id, ua.display_name AS assignee_name,
                i.creator_id, COALESCE(uc.display_name, '') AS creator_name,
                i.channel_id, ch.name AS channel_name,
                i.project_id, i.cycle_id, cy.name AS cycle_name,
                i.labels_json, i.source_type, i.source_label, i.source_quote,
                i.source_message_id, i.source_beacon_node_id, i.source_support_session_id,
                i.notebook_note_id, i.notebook_title, i.git_branch, i.git_branch_custom, i.pr_ref,
                i.card_message_id, i.snoozed_until, i.created_at, i.updated_at
         FROM issues i
         LEFT JOIN users ua ON ua.id = i.assignee_id
         LEFT JOIN users uc ON uc.id = i.creator_id
         LEFT JOIN channels ch ON ch.id = i.channel_id
         LEFT JOIN issue_cycles cy ON cy.id = i.cycle_id
         WHERE i.id = ANY($1) AND i.deleted_at IS NULL
         ORDER BY i.updated_at DESC, i.number DESC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;

    let sub_rows = sqlx::query(
        "SELECT id, issue_id, title, done, sort_order, created_at
         FROM issue_subtasks
         WHERE issue_id = ANY($1)
         ORDER BY sort_order ASC, created_at ASC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;

    let mut subs_map: HashMap<Uuid, Vec<IssueSubtaskDto>> = HashMap::new();
    for sr in sub_rows {
        let iid: Uuid = sr.get("issue_id");
        subs_map.entry(iid).or_default().push(IssueSubtaskDto {
            id: sr.get("id"),
            issue_id: iid,
            title: sr.get("title"),
            done: sr.get("done"),
            sort_order: sr.get("sort_order"),
            created_at: sr.get("created_at"),
        });
    }

    let act_rows = sqlx::query(
        "SELECT id, issue_id, actor_id, actor_name, kind, body, created_at
         FROM (
             SELECT id, issue_id, actor_id, actor_name, kind, body, created_at,
                    ROW_NUMBER() OVER (PARTITION BY issue_id ORDER BY created_at DESC, id DESC) AS rn
             FROM issue_activities
             WHERE issue_id = ANY($1)
         ) sub
         WHERE rn <= 80
         ORDER BY issue_id, created_at DESC, id DESC",
    )
    .bind(ids)
    .fetch_all(pool)
    .await?;

    let mut acts_map: HashMap<Uuid, Vec<IssueActivityDto>> = HashMap::new();
    for ar in act_rows {
        let iid: Uuid = ar.get("issue_id");
        acts_map.entry(iid).or_default().push(IssueActivityDto {
            id: ar.get("id"),
            issue_id: iid,
            actor_id: ar.get("actor_id"),
            actor_name: ar.get("actor_name"),
            kind: ar.get("kind"),
            body: ar.get("body"),
            created_at: ar.get("created_at"),
        });
    }

    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        let id: Uuid = r.get("id");
        let labels_val: Value = r.get("labels_json");
        let labels: Vec<String> = serde_json::from_value(labels_val).unwrap_or_default();
        out.push(IssueDto {
            id,
            workspace_id: r.get("workspace_id"),
            number: r.get("number"),
            key: r.get("issue_key"),
            title: r.get("title"),
            description: r.get("description"),
            status: r.get("status"),
            priority: r.get("priority"),
            assignee_id: r.get("assignee_id"),
            assignee_name: r.get("assignee_name"),
            creator_id: r.get("creator_id"),
            creator_name: r.get("creator_name"),
            channel_id: r.get("channel_id"),
            channel_name: r.get("channel_name"),
            project_id: r.get("project_id"),
            cycle_id: r.get("cycle_id"),
            cycle_name: r.get("cycle_name"),
            labels,
            source_type: r.get("source_type"),
            source_label: r.get("source_label"),
            source_quote: r.get("source_quote"),
            source_message_id: r.get("source_message_id"),
            source_beacon_node_id: r.get("source_beacon_node_id"),
            source_support_session_id: r.get("source_support_session_id"),
            notebook_note_id: r.get("notebook_note_id"),
            notebook_title: r.get("notebook_title"),
            git_branch: r.get("git_branch"),
            git_branch_custom: r.get("git_branch_custom"),
            pr_ref: r.get("pr_ref"),
            card_message_id: r.get("card_message_id"),
            snoozed_until: r.get("snoozed_until"),
            subtasks: subs_map.remove(&id).unwrap_or_default(),
            activities: acts_map.remove(&id).unwrap_or_default(),
            created_at: r.get("created_at"),
            updated_at: r.get("updated_at"),
        });
    }
    Ok(out)
}

async fn load_single_issue(pool: &PgPool, issue_id: Uuid) -> ApiResult<IssueDto> {
    hydrate_issues_by_ids(pool, &[issue_id])
        .await?
        .into_iter()
        .next()
        .ok_or(ApiError::NotFound)
}

fn scrub_issue_for_guest(issue: &mut IssueDto) {
    issue.project_id = None;
    issue.cycle_id = None;
    issue.cycle_name = None;
    issue.notebook_note_id = None;
    issue.notebook_title = None;
    issue.source_beacon_node_id = None;
}

async fn lookup_channel_kind(pool: &PgPool, channel_id: Option<Uuid>) -> Option<String> {
    let cid = channel_id?;
    sqlx::query_scalar::<_, String>("SELECT kind FROM channels WHERE id = $1")
        .bind(cid)
        .fetch_optional(pool)
        .await
        .ok()
        .flatten()
}

async fn lookup_channel_kinds(pool: &PgPool, channel_ids: &[Uuid]) -> HashMap<Uuid, String> {
    if channel_ids.is_empty() {
        return HashMap::new();
    }
    let rows: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT id, kind FROM channels WHERE id = ANY($1)")
            .bind(channel_ids)
            .fetch_all(pool)
            .await
            .unwrap_or_default();
    rows.into_iter().collect()
}

async fn broadcast_issue_upserted_with_kind(
    state: &AppState,
    issue: &IssueDto,
    channel_kind: Option<&str>,
) {
    let mut ev = json!({
        "type": "issue.upserted",
        "workspace_id": issue.workspace_id,
        "channel_id": issue.channel_id,
        "issue": issue,
    });
    if let Some(kind) = channel_kind
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_channel_kind".to_string(), Value::String(kind.to_string()));
    }
    crate::api::publish_event(state, ev).await;
}

async fn broadcast_issue_upserted(state: &AppState, issue: &IssueDto) {
    let kind = lookup_channel_kind(&state.db, issue.channel_id).await;
    broadcast_issue_upserted_with_kind(state, issue, kind.as_deref()).await;
}

/// Paced bulk broadcaster for label / git-config mutations so updating thousands of issues
/// never saturates `state.hub`'s `broadcast::channel(2048)` ring buffer and kicks WS clients.
async fn broadcast_issues_upserted_bulk(state: &AppState, mut ids: Vec<Uuid>) {
    if ids.is_empty() {
        return;
    }
    const SYNC_LIMIT: usize = 64;
    const MAX_BULK_BROADCAST: usize = 500;
    const CHUNK_SIZE: usize = 32;

    if ids.len() <= SYNC_LIMIT {
        let Ok(hydrated) = hydrate_issues_by_ids(&state.db, &ids).await else {
            return;
        };
        let cids: Vec<Uuid> = hydrated
            .iter()
            .filter_map(|i| i.channel_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let kinds = lookup_channel_kinds(&state.db, &cids).await;
        for (idx, iss) in hydrated.iter().enumerate() {
            let kind = iss
                .channel_id
                .and_then(|c| kinds.get(&c).map(String::as_str));
            broadcast_issue_upserted_with_kind(state, iss, kind).await;
            if (idx + 1) % 16 == 0 {
                tokio::task::yield_now().await;
            }
        }
        return;
    }

    if ids.len() > MAX_BULK_BROADCAST {
        ids.truncate(MAX_BULK_BROADCAST);
    }
    let bg_state = state.clone();
    tokio::spawn(async move {
        let Ok(hydrated) = hydrate_issues_by_ids(&bg_state.db, &ids).await else {
            return;
        };
        let cids: Vec<Uuid> = hydrated
            .iter()
            .filter_map(|i| i.channel_id)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let kinds = lookup_channel_kinds(&bg_state.db, &cids).await;
        for chunk in hydrated.chunks(CHUNK_SIZE) {
            for iss in chunk {
                let kind = iss
                    .channel_id
                    .and_then(|c| kinds.get(&c).map(String::as_str));
                broadcast_issue_upserted_with_kind(&bg_state, iss, kind).await;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    });
}

async fn broadcast_issue_deleted(
    state: &AppState,
    workspace_id: Uuid,
    channel_id: Option<Uuid>,
    issue_id: Uuid,
) {
    let kind = lookup_channel_kind(&state.db, channel_id).await;
    let mut ev = json!({
        "type": "issue.deleted",
        "workspace_id": workspace_id,
        "channel_id": channel_id,
        "issue_id": issue_id,
    });
    if let Some(k) = kind
        && let Some(obj) = ev.as_object_mut()
    {
        obj.insert("_channel_kind".to_string(), Value::String(k));
    }
    crate::api::publish_event(state, ev).await;
}

/// Builds the canceled card snapshot for a deleted or declined issue while preserving
/// Guest restriction when the issue was previously restricted (e.g. Triage or Beacon) so
/// switching status to `canceled` never flips `is_restricted_for_guest()` to `false`.
fn canceled_card_snapshot_for_deleted_issue(current: &IssueDto) -> IssueDto {
    let was_restricted = current.to_card().is_restricted_for_guest();
    let mut canceled_view = current.clone();
    canceled_view.status = oarchat_protocol::ISSUE_STATUS_CANCELED.to_string();
    if was_restricted {
        canceled_view.channel_id = None;
        canceled_view.channel_name = None;
    }
    canceled_view
}

async fn sync_linked_channel_card(state: &AppState, issue: &IssueDto) {
    let Some(msg_id) = issue.card_message_id else {
        return;
    };
    let Ok(Some(row)) = sqlx::query(
        "SELECT m.channel_id, m.body
         FROM messages m
         JOIN channels c ON c.id = m.channel_id
         WHERE m.id = $1 AND c.workspace_id = $2 AND m.deleted_at IS NULL",
    )
    .bind(msg_id)
    .bind(issue.workspace_id)
    .fetch_optional(&state.db)
    .await
    else {
        return;
    };
    let card_channel_id: Uuid = row.get("channel_id");
    let mut body: Value = row.get("body");

    let card = match issue.channel_id {
        Some(new_cid) if new_cid == card_channel_id => issue.to_card(),
        None => issue.to_card(),
        Some(new_cid) => {
            let new_kind = lookup_channel_kind(&state.db, Some(new_cid)).await;
            if new_kind.as_deref() == Some("private") {
                oarchat_protocol::IssueCardDto::redacted_placeholder()
            } else {
                let mut detached = issue.to_card();
                detached.channel_id = None;
                detached.channel_name = None;
                detached
            }
        }
    };
    attach_issue_card(&mut body, &card);
    let _ = sqlx::query("UPDATE messages SET body = $1, edited_at = now() WHERE id = $2")
        .bind(&body)
        .bind(msg_id)
        .execute(&state.db)
        .await;
    if let Ok(updated) = crate::messages::fetch_message_for_broadcast(&state.db, msg_id).await {
        crate::api::publish_event(
            state,
            json!({
                "type": "message.updated",
                "channel_id": card_channel_id,
                "message": updated,
            }),
        )
        .await;
    }
}

async fn load_workspace_git_branch_config(
    pool: &PgPool,
    workspace_id: Uuid,
) -> ApiResult<IssueGitBranchConfigDto> {
    let row = sqlx::query(
        "SELECT prefix, branch_format, branch_default_prefix,
                branch_auto_fix_for_bug, branch_cjk_key_only
         FROM workspace_issue_counters
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(pool)
    .await?;
    Ok(match row {
        Some(r) => IssueGitBranchConfigDto {
            key_prefix: r.get("prefix"),
            branch_format: r.get("branch_format"),
            default_prefix: r.get("branch_default_prefix"),
            auto_fix_for_bug: r.get("branch_auto_fix_for_bug"),
            cjk_key_only: r.get("branch_cjk_key_only"),
        },
        None => IssueGitBranchConfigDto::default(),
    })
}

async fn next_issue_number_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    workspace_id: Uuid,
) -> ApiResult<(IssueGitBranchConfigDto, i32)> {
    sqlx::query(
        "INSERT INTO workspace_issue_counters (workspace_id, prefix, next_number)
         VALUES ($1, 'OAR', 1)
         ON CONFLICT (workspace_id) DO NOTHING",
    )
    .bind(workspace_id)
    .execute(&mut **tx)
    .await?;
    let row = sqlx::query(
        "UPDATE workspace_issue_counters
         SET next_number = next_number + 1, updated_at = now()
         WHERE workspace_id = $1
         RETURNING prefix, branch_format, branch_default_prefix,
                   branch_auto_fix_for_bug, branch_cjk_key_only,
                   next_number - 1 AS allocated",
    )
    .bind(workspace_id)
    .fetch_one(&mut **tx)
    .await?;
    let cfg = IssueGitBranchConfigDto {
        key_prefix: row.get("prefix"),
        branch_format: row.get("branch_format"),
        default_prefix: row.get("branch_default_prefix"),
        auto_fix_for_bug: row.get("branch_auto_fix_for_bug"),
        cjk_key_only: row.get("branch_cjk_key_only"),
    };
    let num: i32 = row.get("allocated");
    Ok((cfg, num))
}

async fn record_activity_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    issue_id: Uuid,
    actor_id: Option<Uuid>,
    actor_name: &str,
    kind: &str,
    body: &str,
) -> ApiResult<()> {
    sqlx::query(
        "INSERT INTO issue_activities (id, issue_id, actor_id, actor_name, kind, body)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(issue_id)
    .bind(actor_id)
    .bind(actor_name)
    .bind(kind)
    .bind(body)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

fn build_cycle_burnup(total: u32, in_prog: u32, done: u32) -> Vec<IssueBurnupPointDto> {
    let steps = 5u32;
    (0..=steps)
        .map(|s| {
            let frac = f64::from(s) / f64::from(steps);
            let scope = ((f64::from(total) * (0.72 + 0.28 * frac)).round() as u32).max(done);
            let comp = (f64::from(done) * frac).round() as u32;
            let prog = (comp + (f64::from(in_prog) * frac).round() as u32).min(scope);
            IssueBurnupPointDto {
                label: format!("D{}", s * 2 + 1),
                scope,
                in_progress: prog,
                completed: comp,
            }
        })
        .collect()
}

pub async fn list_workspace_issues(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Query(query): Query<ListIssuesQuery>,
) -> ApiResult<Json<IssuesWorkspaceOverviewResponse>> {
    let (user_id, role) = require_workspace_member(&state, &headers, workspace_id).await?;
    let is_guest = role == "guest";

    if is_guest {
        if query.status.as_deref() == Some(ISSUE_STATUS_TRIAGE) || query.project_id.is_some() {
            return Err(ApiError::forbidden(
                "guest_issues_forbidden",
                "External guests cannot access workspace triage or cross-channel projects",
            ));
        }
        if let Some(cid) = query.channel_id {
            verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?;
        }
    }

    let git_branch_config = load_workspace_git_branch_config(&state.db, workspace_id).await?;
    let prefix = git_branch_config.key_prefix.clone();
    let q_pattern: Option<String> = query
        .q
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| format!("%{}%", escape_ilike(s)));

    let issue_ids: Vec<Uuid> = if is_guest {
        sqlx::query_scalar(
            "SELECT i.id
             FROM issues i
             JOIN channel_members cm ON cm.channel_id = i.channel_id AND cm.user_id = $2
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND i.status <> 'triage'
               AND COALESCE(i.source_type, '') <> 'beacon'
               AND ($3::uuid IS NULL OR i.channel_id = $3)
               AND ($4::text IS NULL OR i.status = $4)
               AND ($5::uuid IS NULL OR i.assignee_id = $5)
               AND ($6::uuid IS NULL OR i.cycle_id = $6)
               AND (
                   $7::text IS NULL
                   OR i.issue_key ILIKE $7 ESCAPE '\\'
                   OR i.title ILIKE $7 ESCAPE '\\'
                   OR i.description ILIKE $7 ESCAPE '\\'
                   OR EXISTS (
                       SELECT 1 FROM jsonb_array_elements_text(i.labels_json) AS lb
                       WHERE lb ILIKE $7 ESCAPE '\\'
                   )
               )
             ORDER BY i.updated_at DESC, i.number DESC
             LIMIT 500",
        )
        .bind(workspace_id)
        .bind(user_id)
        .bind(query.channel_id)
        .bind(query.status.as_deref())
        .bind(query.assignee_id)
        .bind(None::<Uuid>)
        .bind(q_pattern.as_deref())
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT i.id
             FROM issues i
             LEFT JOIN channels c ON c.id = i.channel_id
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND (
                   i.channel_id IS NULL
                   OR c.kind = 'public'
                   OR $2 IN ('owner', 'admin')
                   OR EXISTS (
                       SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = i.channel_id AND cm.user_id = $3
                   )
               )
               AND ($4::uuid IS NULL OR i.channel_id = $4)
               AND ($5::text IS NULL OR i.status = $5)
               AND ($6::uuid IS NULL OR i.assignee_id = $6)
               AND ($7::uuid IS NULL OR i.project_id = $7)
               AND ($8::uuid IS NULL OR i.cycle_id = $8)
               AND (
                   $9::text IS NULL
                   OR i.issue_key ILIKE $9 ESCAPE '\\'
                   OR i.title ILIKE $9 ESCAPE '\\'
                   OR i.description ILIKE $9 ESCAPE '\\'
                   OR EXISTS (
                       SELECT 1 FROM jsonb_array_elements_text(i.labels_json) AS lb
                       WHERE lb ILIKE $9 ESCAPE '\\'
                   )
               )
             ORDER BY i.updated_at DESC, i.number DESC
             LIMIT 500",
        )
        .bind(workspace_id)
        .bind(&role)
        .bind(user_id)
        .bind(query.channel_id)
        .bind(query.status.as_deref())
        .bind(query.assignee_id)
        .bind(query.project_id)
        .bind(query.cycle_id)
        .bind(q_pattern.as_deref())
        .fetch_all(&state.db)
        .await?
    };

    let mut issues = hydrate_issues_by_ids(&state.db, &issue_ids).await?;
    if is_guest {
        for iss in &mut issues {
            scrub_issue_for_guest(iss);
        }
    }

    // Compute authoritative workspace-wide visible stats (`triage_count`, Project progress,
    // and Cycle burnup) directly in SQL across ALL visible issues, independent of active
    // list filters or the 500-row page cap.
    let stat_rows = if is_guest {
        sqlx::query(
            "SELECT i.status, i.project_id, i.cycle_id,
                    (i.snoozed_until IS NOT NULL AND i.snoozed_until > now()) AS is_snoozed,
                    COUNT(*)::bigint AS cnt
             FROM issues i
             JOIN channel_members cm ON cm.channel_id = i.channel_id AND cm.user_id = $2
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND i.status <> 'triage'
               AND COALESCE(i.source_type, '') <> 'beacon'
             GROUP BY i.status, i.project_id, i.cycle_id, is_snoozed",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query(
            "SELECT i.status, i.project_id, i.cycle_id,
                    (i.snoozed_until IS NOT NULL AND i.snoozed_until > now()) AS is_snoozed,
                    COUNT(*)::bigint AS cnt
             FROM issues i
             LEFT JOIN channels c ON c.id = i.channel_id
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND (
                   i.channel_id IS NULL
                   OR c.kind = 'public'
                   OR $2 IN ('owner', 'admin')
                   OR EXISTS (
                       SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = i.channel_id AND cm.user_id = $3
                   )
               )
             GROUP BY i.status, i.project_id, i.cycle_id, is_snoozed",
        )
        .bind(workspace_id)
        .bind(&role)
        .bind(user_id)
        .fetch_all(&state.db)
        .await?
    };

    let mut triage_count: u32 = 0;
    let mut proj_counts: HashMap<Uuid, (u32, u32)> = HashMap::new();
    let mut cycle_counts: HashMap<Uuid, (u32, u32, u32)> = HashMap::new();
    for sr in stat_rows {
        let status: String = sr.get("status");
        let proj_id: Option<Uuid> = sr.get("project_id");
        let cyc_id: Option<Uuid> = sr.get("cycle_id");
        let is_snoozed: bool = sr.get("is_snoozed");
        let cnt = sr.get::<i64, _>("cnt").max(0) as u32;
        if status == ISSUE_STATUS_TRIAGE && !is_snoozed {
            triage_count = triage_count.saturating_add(cnt);
        }
        if let Some(pid) = proj_id {
            let entry = proj_counts.entry(pid).or_insert((0, 0));
            entry.0 = entry.0.saturating_add(cnt);
            if status == ISSUE_STATUS_DONE {
                entry.1 = entry.1.saturating_add(cnt);
            }
        }
        if let Some(cid) = cyc_id {
            let entry = cycle_counts.entry(cid).or_insert((0, 0, 0));
            entry.0 = entry.0.saturating_add(cnt);
            if status == ISSUE_STATUS_DONE {
                entry.1 = entry.1.saturating_add(cnt);
            } else if matches!(
                status.as_str(),
                ISSUE_STATUS_IN_PROGRESS | ISSUE_STATUS_IN_REVIEW
            ) {
                entry.2 = entry.2.saturating_add(cnt);
            }
        }
    }

    let projects = if is_guest {
        Vec::new()
    } else {
        let prows = sqlx::query(
            "SELECT p.id, p.workspace_id, p.name, p.description, p.status,
                    p.lead_id, u.display_name AS lead_name, p.start_date, p.target_date,
                    p.channel_id, c.name AS channel_name,
                    p.notebook_note_id, p.notebook_title, p.created_at
             FROM issue_projects p
             LEFT JOIN users u ON u.id = p.lead_id
             LEFT JOIN channels c ON c.id = p.channel_id
             WHERE p.workspace_id = $1
               AND p.deleted_at IS NULL
               AND (
                   p.channel_id IS NULL
                   OR c.kind = 'public'
                   OR $2 IN ('owner', 'admin')
                   OR EXISTS (
                       SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = p.channel_id AND cm.user_id = $3
                   )
               )
             ORDER BY p.created_at DESC",
        )
        .bind(workspace_id)
        .bind(&role)
        .bind(user_id)
        .fetch_all(&state.db)
        .await?;
        prows
            .into_iter()
            .map(|r| {
                let pid: Uuid = r.get("id");
                let (total, done) = proj_counts.get(&pid).copied().unwrap_or((0, 0));
                IssueProjectDto {
                    id: pid,
                    workspace_id: r.get("workspace_id"),
                    name: r.get("name"),
                    description: r.get("description"),
                    status: r.get("status"),
                    lead_id: r.get("lead_id"),
                    lead_name: r.get("lead_name"),
                    start_date: r.get("start_date"),
                    target_date: r.get("target_date"),
                    channel_id: r.get("channel_id"),
                    channel_name: r.get("channel_name"),
                    notebook_note_id: r.get("notebook_note_id"),
                    notebook_title: r.get("notebook_title"),
                    issue_count: total,
                    done_count: done,
                    created_at: r.get("created_at"),
                }
            })
            .collect()
    };

    let cycles = if is_guest {
        Vec::new()
    } else {
        let crows = sqlx::query(
            "SELECT id, workspace_id, name, status, starts_at, ends_at
             FROM issue_cycles
             WHERE workspace_id = $1
             ORDER BY starts_at DESC
             LIMIT 20",
        )
        .bind(workspace_id)
        .fetch_all(&state.db)
        .await?;

        crows
            .into_iter()
            .map(|r| {
                let cid: Uuid = r.get("id");
                let (total, done, in_prog) = cycle_counts.get(&cid).copied().unwrap_or((0, 0, 0));
                IssueCycleDto {
                    id: cid,
                    workspace_id: r.get("workspace_id"),
                    name: r.get("name"),
                    status: r.get("status"),
                    starts_at: r.get("starts_at"),
                    ends_at: r.get("ends_at"),
                    total_count: total,
                    done_count: done,
                    in_progress_count: in_prog,
                    burnup_points: build_cycle_burnup(total, in_prog, done),
                }
            })
            .collect()
    };

    let labels = load_workspace_labels(&state.db, workspace_id, &issues).await?;

    Ok(Json(IssuesWorkspaceOverviewResponse {
        workspace_id,
        key_prefix: prefix,
        role,
        git_branch_config,
        issues,
        projects,
        cycles,
        labels,
        triage_count,
    }))
}

pub async fn create_issue(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<CreateIssueRequest>,
) -> ApiResult<Json<CreateIssueResponse>> {
    let (user_id, role) = require_workspace_member(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;

    let title = normalize_title(&req.title)?;
    let description = normalize_description(&req.description)?;
    let status = normalize_status(req.status.as_deref(), ISSUE_STATUS_TODO)?;
    let priority = normalize_priority(req.priority.as_deref(), ISSUE_PRIORITY_MEDIUM)?;
    let source_type = normalize_source_type(req.source_type.as_deref())?;
    let labels = normalize_labels(&req.labels);

    let source_label = normalize_optional_bounded_text(
        req.source_label.as_deref(),
        160,
        "issue_source_label_too_long",
        "Issue source label cannot exceed 160 characters",
    )?;
    let source_quote = normalize_optional_bounded_text(
        req.source_quote.as_deref(),
        2000,
        "issue_source_quote_too_long",
        "Issue source quote cannot exceed 2000 characters",
    )?;

    if role == "guest" {
        let Some(cid) = req.channel_id else {
            return Err(ApiError::forbidden(
                "guest_issue_channel_required",
                "Guests can only create issues linked to an invited channel",
            ));
        };
        verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?;
        if status == ISSUE_STATUS_TRIAGE || source_type.as_deref() == Some("beacon") {
            return Err(ApiError::forbidden(
                "guest_issues_forbidden",
                "Guests cannot submit triage or Beacon infrastructure issues",
            ));
        }
        if let Some(aid) = req.assignee_id {
            verify_guest_assignee_in_channel(&state.db, cid, aid).await?;
        }
    } else if let Some(cid) = req.channel_id {
        verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?;
    }
    if let Some(src_mid) = req.source_message_id {
        verify_source_message_in_ws(&state.db, workspace_id, src_mid, user_id, &role).await?;
    }
    let effective_project_id = if role == "guest" {
        None
    } else {
        req.project_id
    };
    let effective_cycle_id = if role == "guest" { None } else { req.cycle_id };
    verify_workspace_issue_refs(
        &state.db,
        workspace_id,
        user_id,
        &role,
        req.assignee_id,
        effective_project_id,
        effective_cycle_id,
    )
    .await?;

    let effective_beacon_node_id = if role == "guest" {
        None
    } else {
        let clean = normalize_optional_bounded_text(
            req.source_beacon_node_id.as_deref(),
            120,
            "invalid_source_beacon_node_id",
            "Source Beacon node id is too long",
        )?;
        if let Some(ref bid) = clean {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM monitor_nodes WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL)",
            )
            .bind(bid)
            .bind(workspace_id)
            .fetch_one(&state.db)
            .await?;
            if !exists {
                return Err(ApiError::bad_request(
                    "invalid_source_beacon_node_id",
                    "Source Beacon node not found in workspace",
                ));
            }
        }
        clean
    };
    let effective_support_session_id = if role == "guest" {
        None
    } else {
        if let Some(sid) = req.source_support_session_id {
            let exists: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM support_sessions WHERE id = $1 AND workspace_id = $2)",
            )
            .bind(sid)
            .bind(workspace_id)
            .fetch_one(&state.db)
            .await?;
            if !exists {
                return Err(ApiError::bad_request(
                    "invalid_source_support_session_id",
                    "Source Live Support session not found in workspace",
                ));
            }
        }
        req.source_support_session_id
    };
    let effective_notebook_note_id = if role == "guest" {
        None
    } else {
        if let Some(nid) = req.notebook_note_id {
            verify_shared_notebook_note_in_ws(&state.db, workspace_id, nid, user_id, &role).await?;
        }
        req.notebook_note_id
    };
    let effective_notebook_title = if role == "guest" {
        None
    } else {
        normalize_optional_bounded_text(
            req.notebook_title.as_deref(),
            160,
            "issue_notebook_title_too_long",
            "Linked notebook title cannot exceed 160 characters",
        )?
    };

    let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM issues WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;
    if count >= MAX_ISSUES_PER_WORKSPACE {
        return Err(ApiError::bad_request(
            "issue_workspace_limit",
            "Workspace issue limit reached",
        ));
    }

    let actor_name = user_display_name(&state.db, user_id).await;
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let (branch_cfg, number) = next_issue_number_in_tx(&mut tx, workspace_id).await?;
    let issue_key = format!("{}-{number}", branch_cfg.key_prefix);
    let git_branch =
        generate_issue_git_branch(&branch_cfg, &issue_key, &title, &labels, Some(&actor_name));
    let issue_id = Uuid::new_v4();

    sqlx::query(
        "INSERT INTO issues (
            id, workspace_id, number, issue_key, title, description,
            status, priority, assignee_id, creator_id, channel_id, project_id, cycle_id,
            labels_json, source_type, source_label, source_quote,
            source_message_id, source_beacon_node_id, source_support_session_id,
            notebook_note_id, notebook_title, git_branch
         ) VALUES (
            $1, $2, $3, $4, $5, $6,
            $7, $8, $9, $10, $11, $12, $13,
            $14, $15, $16, $17,
            $18, $19, $20,
            $21, $22, $23
         )",
    )
    .bind(issue_id)
    .bind(workspace_id)
    .bind(number)
    .bind(&issue_key)
    .bind(&title)
    .bind(&description)
    .bind(&status)
    .bind(&priority)
    .bind(req.assignee_id)
    .bind(user_id)
    .bind(req.channel_id)
    .bind(effective_project_id)
    .bind(effective_cycle_id)
    .bind(json!(labels))
    .bind(source_type.as_deref())
    .bind(source_label.as_deref())
    .bind(source_quote.as_deref())
    .bind(req.source_message_id)
    .bind(effective_beacon_node_id.as_deref())
    .bind(effective_support_session_id)
    .bind(effective_notebook_note_id)
    .bind(effective_notebook_title.as_deref())
    .bind(&git_branch)
    .execute(&mut *tx)
    .await?;

    if role != "guest" && !labels.is_empty() {
        ensure_workspace_labels_for_names(&mut tx, workspace_id, &labels).await?;
    }

    let act_body = match source_type.as_deref() {
        Some("chat") => format!("Created {issue_key} from chat message"),
        Some("beacon") => format!("Escalated {issue_key} from Beacon alert"),
        Some("support") => format!("Escalated {issue_key} from Live Support session"),
        _ => format!("Created {issue_key}"),
    };
    record_activity_in_tx(
        &mut tx,
        issue_id,
        Some(user_id),
        &actor_name,
        "system",
        &act_body,
    )
    .await?;
    tx.commit().await?;

    let mut issue = load_single_issue(&state.db, issue_id).await?;
    let mut card_message = None;

    if req.post_card_to_channel
        && let Some(channel_id) = issue.channel_id
    {
        let mut body = normalize_body_full_with_limits_and_card("", &[], None, true, 4000, 10)?;
        attach_issue_card(&mut body, &issue.to_card());
        body["sender_name"] = Value::String(ISSUE_SYSTEM_SENDER_NAME.to_string());
        body["system_source"] = Value::String("issues".to_string());
        let created = crate::messages::create_integration_message_detailed(
            &state.db,
            channel_id,
            user_id,
            None,
            Uuid::new_v4(),
            body,
            true,
        )
        .await?;
        let mid = created.message.id;
        let _ = sqlx::query("UPDATE issues SET card_message_id = $1 WHERE id = $2")
            .bind(mid)
            .bind(issue_id)
            .execute(&state.db)
            .await;
        issue.card_message_id = Some(mid);
        crate::api::broadcast_server_message(&state, &created).await;
        card_message = Some(created.message);
    }

    broadcast_issue_upserted(&state, &issue).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut issue);
    }
    Ok(Json(CreateIssueResponse {
        issue,
        card_message,
    }))
}

async fn load_issue_with_access(
    state: &AppState,
    headers: &HeaderMap,
    issue_id: Uuid,
) -> ApiResult<(Uuid, String, IssueDto)> {
    let user_id = authenticate_user(state, headers).await?;
    let issue = load_single_issue(&state.db, issue_id).await?;
    let role = db::workspace_role(&state.db, issue.workspace_id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if role == "guest" {
        let Some(cid) = issue.channel_id else {
            return Err(ApiError::forbidden(
                "guest_issues_forbidden",
                "Guest cannot access workspace-scoped issues",
            ));
        };
        if issue.status == ISSUE_STATUS_TRIAGE || issue.source_type.as_deref() == Some("beacon") {
            return Err(ApiError::forbidden(
                "guest_issues_forbidden",
                "Guest cannot access internal triage or Beacon issues",
            ));
        }
        verify_channel_access_in_ws(&state.db, issue.workspace_id, cid, user_id, &role).await?;
    } else if let Some(cid) = issue.channel_id {
        verify_channel_access_in_ws(&state.db, issue.workspace_id, cid, user_id, &role).await?;
    }
    Ok((user_id, role, issue))
}

pub async fn get_issue(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
) -> ApiResult<Json<IssueDto>> {
    let (_, role, mut issue) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" {
        scrub_issue_for_guest(&mut issue);
    }
    Ok(Json(issue))
}

pub async fn update_issue(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
    Json(req): Json<UpdateIssueRequest>,
) -> ApiResult<Json<IssueDto>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" && current.creator_id != Some(user_id) {
        return Err(ApiError::forbidden(
            "guest_modify_issue_forbidden",
            "Guests can only edit issues they created",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;

    let title = match req.title.as_deref() {
        Some(t) => normalize_title(t)?,
        None => current.title.clone(),
    };
    let description = match req.description.as_deref() {
        Some(d) => normalize_description(d)?,
        None => current.description.clone(),
    };
    let status = match req.status.as_deref() {
        Some(s) => {
            let norm = normalize_status(Some(s), &current.status)?;
            if role == "guest" && norm == ISSUE_STATUS_TRIAGE {
                return Err(ApiError::forbidden(
                    "guest_issues_forbidden",
                    "Guests cannot move issues into triage",
                ));
            }
            norm
        }
        None => current.status.clone(),
    };
    let priority = match req.priority.as_deref() {
        Some(p) => normalize_priority(Some(p), &current.priority)?,
        None => current.priority.clone(),
    };
    let assignee_id = req.assignee_id.unwrap_or(current.assignee_id);
    let mut new_channel_name: Option<String> = current.channel_name.clone();
    let channel_id = match req.channel_id {
        Some(Some(cid)) => {
            let name =
                verify_channel_access_in_ws(&state.db, current.workspace_id, cid, user_id, &role)
                    .await?;
            new_channel_name = Some(name);
            Some(cid)
        }
        Some(None) if role == "guest" => {
            return Err(ApiError::forbidden(
                "guest_issue_channel_required",
                "Guests cannot detach an issue from its channel",
            ));
        }
        Some(None) => {
            new_channel_name = None;
            None
        }
        None => current.channel_id,
    };
    if role == "guest"
        && req.assignee_id.is_some()
        && let (Some(cid), Some(aid)) = (channel_id, assignee_id)
    {
        verify_guest_assignee_in_channel(&state.db, cid, aid).await?;
    }
    let project_id = if role == "guest" {
        current.project_id
    } else {
        req.project_id.unwrap_or(current.project_id)
    };
    let cycle_id = if role == "guest" {
        current.cycle_id
    } else {
        req.cycle_id.unwrap_or(current.cycle_id)
    };
    verify_workspace_issue_refs(
        &state.db,
        current.workspace_id,
        user_id,
        &role,
        if req.assignee_id.is_some() {
            assignee_id
        } else {
            None
        },
        if req.project_id.is_some() && role != "guest" {
            project_id
        } else {
            None
        },
        if req.cycle_id.is_some() && role != "guest" {
            cycle_id
        } else {
            None
        },
    )
    .await?;
    let labels = match req.labels.as_deref() {
        Some(l) => normalize_labels(l),
        None => current.labels.clone(),
    };
    let notebook_note_id = if role == "guest" {
        current.notebook_note_id
    } else {
        let next_nid = req.notebook_note_id.unwrap_or(current.notebook_note_id);
        if req.notebook_note_id.is_some()
            && let Some(nid) = next_nid
        {
            verify_shared_notebook_note_in_ws(&state.db, current.workspace_id, nid, user_id, &role)
                .await?;
        }
        next_nid
    };
    let notebook_title = if role == "guest" {
        current.notebook_title.clone()
    } else {
        match req.notebook_title {
            Some(v) => normalize_optional_bounded_text(
                v.as_deref(),
                160,
                "issue_notebook_title_too_long",
                "Linked notebook title cannot exceed 160 characters",
            )?,
            None => current.notebook_title.clone(),
        }
    };
    let pr_ref = if role == "guest" {
        current.pr_ref.clone()
    } else {
        match req.pr_ref {
            Some(v) => normalize_optional_bounded_text(
                v.as_deref(),
                120,
                "issue_pr_ref_too_long",
                "PR reference cannot exceed 120 characters",
            )?,
            None => current.pr_ref.clone(),
        }
    };
    let (git_branch, git_branch_custom) = if role == "guest" {
        (current.git_branch.clone(), current.git_branch_custom)
    } else {
        match req.git_branch {
            Some(Some(raw)) => {
                let clean = sanitize_custom_git_branch(&raw).map_err(|code| {
                    ApiError::bad_request(code, "Git branch name contains invalid characters")
                })?;
                (clean, true)
            }
            Some(None) => {
                let cfg = load_workspace_git_branch_config(&state.db, current.workspace_id).await?;
                let author_hint = if !current.creator_name.trim().is_empty() {
                    Some(current.creator_name.as_str())
                } else {
                    None
                };
                (
                    generate_issue_git_branch(&cfg, &current.key, &title, &labels, author_hint),
                    false,
                )
            }
            None if !current.git_branch_custom
                && (title != current.title || labels != current.labels) =>
            {
                let cfg = load_workspace_git_branch_config(&state.db, current.workspace_id).await?;
                let author_hint = if !current.creator_name.trim().is_empty() {
                    Some(current.creator_name.as_str())
                } else {
                    None
                };
                (
                    generate_issue_git_branch(&cfg, &current.key, &title, &labels, author_hint),
                    false,
                )
            }
            None => (current.git_branch.clone(), current.git_branch_custom),
        }
    };

    let actor_name = user_display_name(&state.db, user_id).await;
    let new_assignee_name = if assignee_id != current.assignee_id {
        match assignee_id {
            Some(uid) => Some(user_display_name(&state.db, uid).await),
            None => None,
        }
    } else {
        current.assignee_name.clone()
    };
    let new_cycle_name = if cycle_id != current.cycle_id {
        match cycle_id {
            Some(cid) => {
                sqlx::query_scalar::<_, String>("SELECT name FROM issue_cycles WHERE id = $1")
                    .bind(cid)
                    .fetch_optional(&state.db)
                    .await?
            }
            None => None,
        }
    } else {
        current.cycle_name.clone()
    };
    let (old_project_name, new_project_name) = if project_id != current.project_id {
        let old_n = match current.project_id {
            Some(pid) => {
                sqlx::query_scalar::<_, String>("SELECT name FROM issue_projects WHERE id = $1")
                    .bind(pid)
                    .fetch_optional(&state.db)
                    .await?
            }
            None => None,
        };
        let new_n = match project_id {
            Some(pid) => {
                sqlx::query_scalar::<_, String>("SELECT name FROM issue_projects WHERE id = $1")
                    .bind(pid)
                    .fetch_optional(&state.db)
                    .await?
            }
            None => None,
        };
        (old_n, new_n)
    } else {
        (None, None)
    };

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;

    let clear_snooze = status != current.status;
    sqlx::query(
        "UPDATE issues
         SET title = $2, description = $3, status = $4, priority = $5,
             assignee_id = $6, channel_id = $7, project_id = $8, cycle_id = $9,
             labels_json = $10, notebook_note_id = $11, notebook_title = $12,
             pr_ref = $13, git_branch = $14, git_branch_custom = $15,
             snoozed_until = CASE WHEN $16 THEN NULL ELSE snoozed_until END,
             updated_at = now()
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(issue_id)
    .bind(&title)
    .bind(&description)
    .bind(&status)
    .bind(&priority)
    .bind(assignee_id)
    .bind(channel_id)
    .bind(project_id)
    .bind(cycle_id)
    .bind(json!(labels))
    .bind(notebook_note_id)
    .bind(notebook_title.as_deref())
    .bind(pr_ref.as_deref())
    .bind(&git_branch)
    .bind(git_branch_custom)
    .bind(clear_snooze)
    .execute(&mut *tx)
    .await?;

    if role != "guest" && req.labels.is_some() && !labels.is_empty() {
        ensure_workspace_labels_for_names(&mut tx, current.workspace_id, &labels).await?;
    }

    if status != current.status {
        let msg = format!("Changed status from {} to {status}", current.status);
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if priority != current.priority {
        let msg = format!("Changed priority from {} to {priority}", current.priority);
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if assignee_id != current.assignee_id {
        let msg = format_assignee_activity(
            current.assignee_name.as_deref(),
            new_assignee_name.as_deref(),
        );
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if cycle_id != current.cycle_id {
        let msg = format_named_field_activity(
            "cycle",
            current.cycle_name.as_deref(),
            new_cycle_name.as_deref(),
        );
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if project_id != current.project_id {
        let msg = format_named_field_activity(
            "project",
            old_project_name.as_deref(),
            new_project_name.as_deref(),
        );
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if channel_id != current.channel_id {
        let msg =
            format_channel_activity(current.channel_name.as_deref(), new_channel_name.as_deref());
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    if labels != current.labels {
        let msg = if labels.is_empty() {
            "Cleared labels".to_string()
        } else {
            format!("Updated labels: {}", labels.join(", "))
        };
        record_activity_in_tx(
            &mut tx,
            issue_id,
            Some(user_id),
            &actor_name,
            "system",
            &msg,
        )
        .await?;
    }
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    sync_linked_channel_card(&state, &updated).await;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

pub async fn delete_issue(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
) -> ApiResult<Json<Value>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" && current.creator_id != Some(user_id) {
        return Err(ApiError::forbidden(
            "guest_delete_issue_forbidden",
            "Guests can only delete issues they created",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    sqlx::query("UPDATE issues SET deleted_at = now(), updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    if current.card_message_id.is_some() {
        let canceled_view = canceled_card_snapshot_for_deleted_issue(&current);
        sync_linked_channel_card(&state, &canceled_view).await;
    }
    broadcast_issue_deleted(&state, current.workspace_id, current.channel_id, issue_id).await;
    Ok(Json(json!({ "ok": true, "deleted_id": issue_id })))
}

pub async fn batch_update_issues(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<BatchUpdateIssuesRequest>,
) -> ApiResult<Json<BatchUpdateIssuesResponse>> {
    let (user_id, role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;
    if req.issue_ids.is_empty() || req.issue_ids.len() > MAX_BATCH_IDS {
        return Err(ApiError::bad_request(
            "invalid_batch_size",
            "Batch size must be between 1 and 100 issues",
        ));
    }
    let status = req
        .status
        .as_deref()
        .map(|s| normalize_status(Some(s), ISSUE_STATUS_TODO))
        .transpose()?;
    let priority = req
        .priority
        .as_deref()
        .map(|p| normalize_priority(Some(p), ISSUE_PRIORITY_MEDIUM))
        .transpose()?;
    verify_workspace_issue_refs(
        &state.db,
        workspace_id,
        user_id,
        &role,
        req.assignee_id.flatten(),
        None,
        req.cycle_id.flatten(),
    )
    .await?;

    // Strict private-channel visibility enforcement for Members during batch mutations.
    let accessible_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id
         FROM issues i
         LEFT JOIN channels c ON c.id = i.channel_id
         WHERE i.workspace_id = $1
           AND i.id = ANY($2)
           AND i.deleted_at IS NULL
           AND (
               i.channel_id IS NULL
               OR c.kind = 'public'
               OR $3 IN ('owner', 'admin')
               OR EXISTS (
                   SELECT 1 FROM channel_members cm
                   WHERE cm.channel_id = i.channel_id AND cm.user_id = $4
               )
           )",
    )
    .bind(workspace_id)
    .bind(&req.issue_ids)
    .bind(&role)
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    if accessible_ids.is_empty() {
        return Ok(Json(BatchUpdateIssuesResponse {
            updated: Vec::new(),
        }));
    }

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if let Some(ref s) = status {
        sqlx::query(
            "UPDATE issues SET status = $3, snoozed_until = NULL, updated_at = now()
             WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&accessible_ids)
        .bind(s)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(ref p) = priority {
        sqlx::query(
            "UPDATE issues SET priority = $3, updated_at = now()
             WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&accessible_ids)
        .bind(p)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(aid) = req.assignee_id {
        sqlx::query(
            "UPDATE issues SET assignee_id = $3, updated_at = now()
             WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&accessible_ids)
        .bind(aid)
        .execute(&mut *tx)
        .await?;
    }
    if let Some(cid) = req.cycle_id {
        sqlx::query(
            "UPDATE issues SET cycle_id = $3, updated_at = now()
             WHERE workspace_id = $1 AND id = ANY($2) AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&accessible_ids)
        .bind(cid)
        .execute(&mut *tx)
        .await?;
    }
    let add_lbs = req
        .add_labels
        .as_deref()
        .map(normalize_labels)
        .unwrap_or_default();
    let rem_lbs = req
        .remove_labels
        .as_deref()
        .map(normalize_labels)
        .unwrap_or_default();
    if !add_lbs.is_empty() || !rem_lbs.is_empty() {
        if !add_lbs.is_empty() {
            ensure_workspace_labels_for_names(&mut tx, workspace_id, &add_lbs).await?;
        }
        let branch_cfg = load_workspace_git_branch_config(&state.db, workspace_id).await?;
        let rows = sqlx::query(
            "SELECT i.id, i.issue_key, i.title, i.labels_json, i.git_branch, i.git_branch_custom,
                    COALESCE(u.display_name, '') AS creator_name
             FROM issues i
             LEFT JOIN users u ON u.id = i.creator_id
             WHERE i.workspace_id = $1 AND i.id = ANY($2) AND i.deleted_at IS NULL",
        )
        .bind(workspace_id)
        .bind(&accessible_ids)
        .fetch_all(&mut *tx)
        .await?;
        for r in rows {
            let iid: Uuid = r.get("id");
            let ikey: String = r.get("issue_key");
            let ititle: String = r.get("title");
            let cur_val: Value = r.get("labels_json");
            let cur_lbs: Vec<String> = serde_json::from_value(cur_val).unwrap_or_default();
            let next_lbs = apply_batch_label_delta(&cur_lbs, &add_lbs, &rem_lbs);
            if next_lbs != cur_lbs {
                let custom_branch: bool = r.get("git_branch_custom");
                let old_branch: String = r.get("git_branch");
                let creator_name: String = r.get("creator_name");
                let next_branch = if custom_branch {
                    old_branch
                } else {
                    let hint = (!creator_name.trim().is_empty()).then_some(creator_name.as_str());
                    generate_issue_git_branch(&branch_cfg, &ikey, &ititle, &next_lbs, hint)
                };
                sqlx::query(
                    "UPDATE issues SET labels_json = $2, git_branch = $3, updated_at = now()
                     WHERE id = $1 AND deleted_at IS NULL",
                )
                .bind(iid)
                .bind(json!(next_lbs))
                .bind(&next_branch)
                .execute(&mut *tx)
                .await?;
            }
        }
    }
    tx.commit().await?;

    let updated = hydrate_issues_by_ids(&state.db, &accessible_ids).await?;
    for iss in &updated {
        sync_linked_channel_card(&state, iss).await;
        broadcast_issue_upserted(&state, iss).await;
    }
    Ok(Json(BatchUpdateIssuesResponse { updated }))
}

pub async fn batch_delete_issues(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<BatchDeleteIssuesRequest>,
) -> ApiResult<Json<BatchDeleteIssuesResponse>> {
    let (user_id, role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;
    if req.issue_ids.is_empty() || req.issue_ids.len() > MAX_BATCH_IDS {
        return Err(ApiError::bad_request(
            "invalid_batch_size",
            "Batch size must be between 1 and 100 issues",
        ));
    }
    // Snapshot accessible issues before soft-delete so any linked channel cards can be synced to canceled.
    let pre_delete_ids: Vec<Uuid> = sqlx::query_scalar(
        "SELECT i.id
         FROM issues i
         LEFT JOIN channels c ON c.id = i.channel_id
         WHERE i.workspace_id = $1
           AND i.id = ANY($2)
           AND i.deleted_at IS NULL
           AND (
               i.channel_id IS NULL
               OR c.kind = 'public'
               OR $3 IN ('owner', 'admin')
               OR EXISTS (
                   SELECT 1 FROM channel_members cm
                   WHERE cm.channel_id = i.channel_id AND cm.user_id = $4
               )
           )",
    )
    .bind(workspace_id)
    .bind(&req.issue_ids)
    .bind(&role)
    .bind(user_id)
    .fetch_all(&state.db)
    .await?;
    if pre_delete_ids.is_empty() {
        return Ok(Json(BatchDeleteIssuesResponse {
            deleted_ids: Vec::new(),
        }));
    }
    let snapshot_cards: Vec<IssueDto> = hydrate_issues_by_ids(&state.db, &pre_delete_ids)
        .await?
        .into_iter()
        .filter(|i| i.card_message_id.is_some())
        .collect();

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let rows = sqlx::query(
        "UPDATE issues
         SET deleted_at = now(), updated_at = now()
         WHERE workspace_id = $1
           AND id = ANY($2)
           AND deleted_at IS NULL
         RETURNING id, channel_id",
    )
    .bind(workspace_id)
    .bind(&pre_delete_ids)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;

    let mut deleted_ids = Vec::with_capacity(rows.len());
    for r in rows {
        let id: Uuid = r.get("id");
        let ch: Option<Uuid> = r.get("channel_id");
        deleted_ids.push(id);
        broadcast_issue_deleted(&state, workspace_id, ch, id).await;
    }
    for card_iss in snapshot_cards {
        if deleted_ids.contains(&card_iss.id) {
            let canceled_view = canceled_card_snapshot_for_deleted_issue(&card_iss);
            sync_linked_channel_card(&state, &canceled_view).await;
        }
    }
    Ok(Json(BatchDeleteIssuesResponse { deleted_ids }))
}

pub async fn decide_triage(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
    Json(req): Json<TriageDecisionRequest>,
) -> ApiResult<Json<TriageDecisionResponse>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" {
        return Err(ApiError::forbidden(
            "guest_issues_forbidden",
            "Guests cannot process workspace triage",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;
    let actor_name = user_display_name(&state.db, user_id).await;

    let action = req.action.trim().to_ascii_lowercase();
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;

    match action.as_str() {
        "decline" => {
            sqlx::query("UPDATE issues SET deleted_at = now(), updated_at = now() WHERE id = $1")
                .bind(issue_id)
                .execute(&mut *tx)
                .await?;
            tx.commit().await?;
            if current.card_message_id.is_some() {
                let mut canceled_view = current.clone();
                canceled_view.status = oarchat_protocol::ISSUE_STATUS_CANCELED.to_string();
                sync_linked_channel_card(&state, &canceled_view).await;
            }
            broadcast_issue_deleted(&state, current.workspace_id, current.channel_id, issue_id)
                .await;
            Ok(Json(TriageDecisionResponse {
                deleted: true,
                issue: None,
                target_issue: None,
            }))
        }
        "cancel" => {
            let reason = req
                .reason
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.chars().take(500).collect::<String>());
            sqlx::query(
                "UPDATE issues
                 SET status = $2, snoozed_until = NULL, updated_at = now()
                 WHERE id = $1",
            )
            .bind(issue_id)
            .bind(oarchat_protocol::ISSUE_STATUS_CANCELED)
            .execute(&mut *tx)
            .await?;
            let note = match reason {
                Some(r) => format!("Declined from Triage: {r}"),
                None => "Declined and archived from Triage".to_string(),
            };
            record_activity_in_tx(
                &mut tx,
                issue_id,
                Some(user_id),
                &actor_name,
                "system",
                &note,
            )
            .await?;
            tx.commit().await?;
            let updated = load_single_issue(&state.db, issue_id).await?;
            sync_linked_channel_card(&state, &updated).await;
            broadcast_issue_upserted(&state, &updated).await;
            Ok(Json(TriageDecisionResponse {
                deleted: false,
                issue: Some(updated),
                target_issue: None,
            }))
        }
        "snooze" => {
            let now = Utc::now();
            let until = req
                .snoozed_until
                .unwrap_or_else(|| now + Duration::hours(24));
            if until <= now || until > now + Duration::days(180) {
                return Err(ApiError::bad_request(
                    "invalid_snooze_until",
                    "Snooze time must be between now and 180 days in the future",
                ));
            }
            sqlx::query(
                "UPDATE issues
                 SET status = $2, snoozed_until = $3, updated_at = now()
                 WHERE id = $1",
            )
            .bind(issue_id)
            .bind(ISSUE_STATUS_TRIAGE)
            .bind(until)
            .execute(&mut *tx)
            .await?;
            let note = format!(
                "Snoozed in Triage until {}",
                until.format("%Y-%m-%d %H:%M UTC")
            );
            record_activity_in_tx(
                &mut tx,
                issue_id,
                Some(user_id),
                &actor_name,
                "system",
                &note,
            )
            .await?;
            tx.commit().await?;
            let updated = load_single_issue(&state.db, issue_id).await?;
            sync_linked_channel_card(&state, &updated).await;
            broadcast_issue_upserted(&state, &updated).await;
            Ok(Json(TriageDecisionResponse {
                deleted: false,
                issue: Some(updated),
                target_issue: None,
            }))
        }
        "merge_duplicate" => {
            let target_id = req.duplicate_of_issue_id.ok_or_else(|| {
                ApiError::bad_request(
                    "missing_duplicate_target",
                    "duplicate_of_issue_id is required for merge_duplicate",
                )
            })?;
            if target_id == issue_id {
                return Err(ApiError::bad_request(
                    "invalid_duplicate_target",
                    "Cannot merge an issue into itself",
                ));
            }
            let target_row = sqlx::query(
                "SELECT issue_key, channel_id FROM issues
                 WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
            )
            .bind(target_id)
            .bind(current.workspace_id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(|| {
                ApiError::bad_request(
                    "invalid_duplicate_target",
                    "Target issue not found in workspace",
                )
            })?;
            let target_key: String = target_row.get("issue_key");
            let target_channel_id: Option<Uuid> = target_row.get("channel_id");
            if let Some(tcid) = target_channel_id {
                verify_channel_access_in_ws(&state.db, current.workspace_id, tcid, user_id, &role)
                    .await?;
            }

            sqlx::query(
                "UPDATE issues
                 SET status = $2, snoozed_until = NULL, updated_at = now()
                 WHERE id = $1",
            )
            .bind(issue_id)
            .bind(oarchat_protocol::ISSUE_STATUS_CANCELED)
            .execute(&mut *tx)
            .await?;
            sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
                .bind(target_id)
                .execute(&mut *tx)
                .await?;

            let mut merge_summary = format!(
                "Merged duplicate {} ({}) from Triage",
                current.key, current.title
            );
            if let Some(ref lbl) = current.source_label
                && !lbl.trim().is_empty()
            {
                merge_summary.push_str(&format!(" · Source: {}", lbl.trim()));
            }
            if let Some(ref q) = current.source_quote
                && !q.trim().is_empty()
            {
                let snippet: String = q.trim().chars().take(240).collect();
                merge_summary.push_str(&format!(" · \"{snippet}\""));
            }
            record_activity_in_tx(
                &mut tx,
                target_id,
                Some(user_id),
                &actor_name,
                "system",
                &merge_summary,
            )
            .await?;
            let src_note = format!("Marked as duplicate and merged into {target_key}");
            record_activity_in_tx(
                &mut tx,
                issue_id,
                Some(user_id),
                &actor_name,
                "system",
                &src_note,
            )
            .await?;
            tx.commit().await?;

            let updated = load_single_issue(&state.db, issue_id).await?;
            let target_updated = load_single_issue(&state.db, target_id).await?;
            sync_linked_channel_card(&state, &updated).await;
            sync_linked_channel_card(&state, &target_updated).await;
            broadcast_issue_upserted(&state, &updated).await;
            broadcast_issue_upserted(&state, &target_updated).await;
            Ok(Json(TriageDecisionResponse {
                deleted: false,
                issue: Some(updated),
                target_issue: Some(target_updated),
            }))
        }
        "restore_triage" => {
            verify_workspace_issue_refs(
                &state.db,
                current.workspace_id,
                user_id,
                &role,
                None,
                None,
                req.cycle_id,
            )
            .await?;
            sqlx::query(
                "UPDATE issues
                 SET status = $2, cycle_id = $3, snoozed_until = NULL, updated_at = now()
                 WHERE id = $1",
            )
            .bind(issue_id)
            .bind(ISSUE_STATUS_TRIAGE)
            .bind(req.cycle_id)
            .execute(&mut *tx)
            .await?;
            record_activity_in_tx(
                &mut tx,
                issue_id,
                Some(user_id),
                &actor_name,
                "system",
                "Restored to Triage (undo)",
            )
            .await?;
            tx.commit().await?;
            let updated = load_single_issue(&state.db, issue_id).await?;
            sync_linked_channel_card(&state, &updated).await;
            broadcast_issue_upserted(&state, &updated).await;
            Ok(Json(TriageDecisionResponse {
                deleted: false,
                issue: Some(updated),
                target_issue: None,
            }))
        }
        "accept_cycle" | "accept_progress" | "move_backlog" => {
            let next_status = match action.as_str() {
                "accept_cycle" => ISSUE_STATUS_TODO,
                "accept_progress" => ISSUE_STATUS_IN_PROGRESS,
                _ => ISSUE_STATUS_BACKLOG,
            };
            let target_cycle = if action == "accept_cycle" || action == "accept_progress" {
                if let Some(cid) = req.cycle_id {
                    Some(cid)
                } else {
                    sqlx::query_scalar::<_, Uuid>(
                        "SELECT id FROM issue_cycles
                         WHERE workspace_id = $1 AND status = 'active'
                         ORDER BY starts_at DESC LIMIT 1",
                    )
                    .bind(current.workspace_id)
                    .fetch_optional(&mut *tx)
                    .await?
                }
            } else {
                None
            };
            verify_workspace_issue_refs(
                &state.db,
                current.workspace_id,
                user_id,
                &role,
                req.assignee_id,
                None,
                req.cycle_id,
            )
            .await?;
            let next_priority = match req.priority.as_deref() {
                Some(p) => normalize_priority(Some(p), &current.priority)?,
                None => current.priority.clone(),
            };
            let next_assignee = req.assignee_id.or(current.assignee_id);
            sqlx::query(
                "UPDATE issues
                 SET status = $2, cycle_id = $3, priority = $4, assignee_id = $5, snoozed_until = NULL, updated_at = now()
                 WHERE id = $1",
            )
            .bind(issue_id)
            .bind(next_status)
            .bind(target_cycle)
            .bind(&next_priority)
            .bind(next_assignee)
            .execute(&mut *tx)
            .await?;

            let note = match action.as_str() {
                "accept_cycle" => "Accepted from Triage into active cycle",
                "accept_progress" => "Accepted from Triage directly into In Progress",
                _ => "Moved from Triage to Backlog",
            };
            record_activity_in_tx(
                &mut tx,
                issue_id,
                Some(user_id),
                &actor_name,
                "system",
                note,
            )
            .await?;
            tx.commit().await?;

            let updated = load_single_issue(&state.db, issue_id).await?;
            sync_linked_channel_card(&state, &updated).await;
            broadcast_issue_upserted(&state, &updated).await;
            Ok(Json(TriageDecisionResponse {
                deleted: false,
                issue: Some(updated),
                target_issue: None,
            }))
        }
        _ => Err(ApiError::bad_request(
            "invalid_triage_action",
            "Expected accept_cycle, accept_progress, move_backlog, merge_duplicate, snooze, cancel, decline, or restore_triage",
        )),
    }
}

pub async fn create_subtask(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
    Json(req): Json<CreateIssueSubtaskRequest>,
) -> ApiResult<Json<IssueDto>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" && current.creator_id != Some(user_id) {
        return Err(ApiError::forbidden(
            "guest_modify_issue_forbidden",
            "Guests can only modify subtasks on issues they created",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;
    let title = normalize_title(&req.title)?;
    let cnt: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM issue_subtasks WHERE issue_id = $1")
        .bind(issue_id)
        .fetch_one(&state.db)
        .await?;
    if cnt >= MAX_SUBTASKS_PER_ISSUE {
        return Err(ApiError::bad_request(
            "subtask_limit_exceeded",
            "Maximum subtasks reached for this issue",
        ));
    }
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    sqlx::query(
        "INSERT INTO issue_subtasks (id, issue_id, title, done, sort_order)
         VALUES ($1, $2, $3, FALSE, $4)",
    )
    .bind(Uuid::new_v4())
    .bind(issue_id)
    .bind(&title)
    .bind(cnt as i32)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    sync_linked_channel_card(&state, &updated).await;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

pub async fn update_subtask(
    State(state): St,
    headers: HeaderMap,
    Path(subtask_id): Path<Uuid>,
    Json(req): Json<UpdateIssueSubtaskRequest>,
) -> ApiResult<Json<IssueDto>> {
    let issue_id: Uuid = sqlx::query_scalar("SELECT issue_id FROM issue_subtasks WHERE id = $1")
        .bind(subtask_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" && current.creator_id != Some(user_id) {
        return Err(ApiError::forbidden(
            "guest_modify_issue_forbidden",
            "Guests can only modify subtasks on issues they created",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    if let Some(ref t) = req.title {
        let clean = normalize_title(t)?;
        sqlx::query("UPDATE issue_subtasks SET title = $2 WHERE id = $1")
            .bind(subtask_id)
            .bind(&clean)
            .execute(&mut *tx)
            .await?;
    }
    if let Some(done) = req.done {
        sqlx::query("UPDATE issue_subtasks SET done = $2 WHERE id = $1")
            .bind(subtask_id)
            .bind(done)
            .execute(&mut *tx)
            .await?;
    }
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    sync_linked_channel_card(&state, &updated).await;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

pub async fn delete_subtask(
    State(state): St,
    headers: HeaderMap,
    Path(subtask_id): Path<Uuid>,
) -> ApiResult<Json<IssueDto>> {
    let issue_id: Uuid = sqlx::query_scalar("SELECT issue_id FROM issue_subtasks WHERE id = $1")
        .bind(subtask_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    if role == "guest" && current.creator_id != Some(user_id) {
        return Err(ApiError::forbidden(
            "guest_modify_issue_forbidden",
            "Guests can only delete subtasks on issues they created",
        ));
    }
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    sqlx::query("DELETE FROM issue_subtasks WHERE id = $1")
        .bind(subtask_id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    sync_linked_channel_card(&state, &updated).await;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

pub async fn create_comment(
    State(state): St,
    headers: HeaderMap,
    Path(issue_id): Path<Uuid>,
    Json(req): Json<CreateIssueCommentRequest>,
) -> ApiResult<Json<IssueDto>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;
    let body = req.body.trim();
    if body.is_empty() || body.chars().count() > 4000 {
        return Err(ApiError::bad_request(
            "invalid_issue_comment",
            "Comment must be between 1 and 4000 characters",
        ));
    }
    let actor_name = user_display_name(&state.db, user_id).await;
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    record_activity_in_tx(
        &mut tx,
        issue_id,
        Some(user_id),
        &actor_name,
        "comment",
        body,
    )
    .await?;
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

pub async fn delete_comment(
    State(state): St,
    headers: HeaderMap,
    Path((issue_id, activity_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<IssueDto>> {
    let (user_id, role, current) = load_issue_with_access(&state, &headers, issue_id).await?;
    enforce_issue_write_rate(&state, current.workspace_id, user_id).await?;

    let row = sqlx::query(
        "SELECT actor_id, kind
         FROM issue_activities
         WHERE id = $1 AND issue_id = $2",
    )
    .bind(activity_id)
    .bind(issue_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let kind: String = row.get("kind");
    if kind != "comment" {
        return Err(ApiError::forbidden(
            "system_activity_immutable",
            "System audit entries cannot be deleted",
        ));
    }
    let actor_id: Option<Uuid> = row.get("actor_id");
    let is_privileged = role == "owner" || role == "admin";
    if actor_id != Some(user_id) && !is_privileged {
        return Err(ApiError::forbidden(
            "delete_comment_forbidden",
            "Only the comment author or workspace admins can delete a comment",
        ));
    }

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, current.workspace_id).await?;
    sqlx::query(
        "DELETE FROM issue_activities WHERE id = $1 AND issue_id = $2 AND kind = 'comment'",
    )
    .bind(activity_id)
    .bind(issue_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE issues SET updated_at = now() WHERE id = $1")
        .bind(issue_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;

    let mut updated = load_single_issue(&state.db, issue_id).await?;
    broadcast_issue_upserted(&state, &updated).await;
    if role == "guest" {
        scrub_issue_for_guest(&mut updated);
    }
    Ok(Json(updated))
}

fn format_assignee_activity(old_name: Option<&str>, new_name: Option<&str>) -> String {
    match (
        old_name.map(str::trim).filter(|s| !s.is_empty()),
        new_name.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(old), Some(new)) => format!("Changed assignee from {old} to {new}"),
        (None, Some(new)) => format!("Assigned to {new}"),
        (Some(old), None) => format!("Unassigned {old}"),
        (None, None) => "Cleared assignee".to_string(),
    }
}

fn format_named_field_activity(
    field: &str,
    old_name: Option<&str>,
    new_name: Option<&str>,
) -> String {
    match (
        old_name.map(str::trim).filter(|s| !s.is_empty()),
        new_name.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(old), Some(new)) => format!("Changed {field} from {old} to {new}"),
        (None, Some(new)) => format!("Added to {field} {new}"),
        (Some(old), None) => format!("Removed from {field} {old}"),
        (None, None) => format!("Cleared {field}"),
    }
}

fn format_channel_activity(old_name: Option<&str>, new_name: Option<&str>) -> String {
    match (
        old_name.map(str::trim).filter(|s| !s.is_empty()),
        new_name.map(str::trim).filter(|s| !s.is_empty()),
    ) {
        (Some(old), Some(new)) => format!("Changed channel from #{old} to #{new}"),
        (None, Some(new)) => format!("Linked channel #{new}"),
        (Some(old), None) => format!("Unlinked channel #{old}"),
        (None, None) => "Unlinked channel".to_string(),
    }
}

/// Enforces Zero-Peek & tenant isolation when linking an E2EE Notebook note to a workspace project:
/// only non-trashed, unlocked, channel-scoped notes in the same workspace whose channel the caller
/// can access may be linked. Private notes are strictly rejected.
async fn verify_shared_notebook_note_in_ws(
    pool: &PgPool,
    workspace_id: Uuid,
    note_id: Uuid,
    user_id: Uuid,
    role: &str,
) -> ApiResult<()> {
    let row = sqlx::query(
        "SELECT scope, channel_id, is_locked
         FROM notebook_notes
         WHERE id = $1 AND workspace_id = $2 AND trashed_at IS NULL",
    )
    .bind(note_id)
    .bind(workspace_id)
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| {
        ApiError::bad_request(
            "invalid_notebook_note_id",
            "Linked notebook note was not found in this workspace",
        )
    })?;
    let scope: String = row.get("scope");
    let channel_id: Option<Uuid> = row.get("channel_id");
    let is_locked: bool = row.get("is_locked");
    if scope != "channel" || is_locked {
        return Err(ApiError::forbidden(
            "private_notebook_note_not_linkable",
            "Private or locked E2EE notes cannot be linked to shared workspace projects",
        ));
    }
    let cid = channel_id.ok_or_else(|| {
        ApiError::forbidden(
            "private_notebook_note_not_linkable",
            "Private or locked E2EE notes cannot be linked to shared workspace projects",
        )
    })?;
    let _ = verify_channel_access_in_ws(pool, workspace_id, cid, user_id, role).await?;
    Ok(())
}

pub async fn create_project(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<CreateIssueProjectRequest>,
) -> ApiResult<Json<IssueProjectDto>> {
    let (user_id, role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;
    let name = normalize_title(&req.name)?;
    let desc = normalize_description(&req.description)?;
    let status = normalize_project_status(req.status.as_deref())?;
    let start_date = normalize_project_date_opt(req.start_date.as_deref())?;
    let target_date = normalize_project_date_opt(req.target_date.as_deref())?;
    validate_project_date_range(start_date.as_deref(), target_date.as_deref())?;
    verify_workspace_issue_refs(
        &state.db,
        workspace_id,
        user_id,
        &role,
        req.lead_id,
        None,
        None,
    )
    .await?;
    let channel_name = match req.channel_id {
        Some(cid) => {
            Some(verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?)
        }
        None => None,
    };
    if let Some(nid) = req.notebook_note_id {
        verify_shared_notebook_note_in_ws(&state.db, workspace_id, nid, user_id, &role).await?;
    }
    let notebook_title = req
        .notebook_title
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());
    let pid = Uuid::new_v4();
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO issue_projects (
            id, workspace_id, name, description, status, lead_id, start_date, target_date,
            channel_id, notebook_note_id, notebook_title, created_by
         ) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)
         RETURNING created_at",
    )
    .bind(pid)
    .bind(workspace_id)
    .bind(&name)
    .bind(&desc)
    .bind(&status)
    .bind(req.lead_id)
    .bind(start_date.as_deref())
    .bind(target_date.as_deref())
    .bind(req.channel_id)
    .bind(req.notebook_note_id)
    .bind(notebook_title.as_deref())
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let lead_id = req.lead_id;
    let lead_name = match lead_id {
        Some(uid) => Some(user_display_name(&state.db, uid).await),
        None => None,
    };
    Ok(Json(IssueProjectDto {
        id: pid,
        workspace_id,
        name,
        description: desc,
        status,
        lead_id,
        lead_name,
        start_date,
        target_date,
        channel_id: req.channel_id,
        channel_name,
        notebook_note_id: req.notebook_note_id,
        notebook_title,
        issue_count: 0,
        done_count: 0,
        created_at,
    }))
}

pub async fn update_project(
    State(state): St,
    headers: HeaderMap,
    Path(project_id): Path<Uuid>,
    Json(req): Json<UpdateIssueProjectRequest>,
) -> ApiResult<Json<IssueProjectDto>> {
    let existing = sqlx::query(
        "SELECT id, workspace_id, name, description, status, lead_id, start_date, target_date,
                channel_id, notebook_note_id, notebook_title, created_at
         FROM issue_projects
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(project_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = existing.get("workspace_id");
    let (user_id, role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;

    let cur_name: String = existing.get("name");
    let cur_desc: String = existing.get("description");
    let cur_status: String = existing.get("status");
    let cur_lead: Option<Uuid> = existing.get("lead_id");
    let cur_start: Option<String> = existing.get("start_date");
    let cur_target: Option<String> = existing.get("target_date");
    let cur_channel: Option<Uuid> = existing.get("channel_id");
    let cur_nb_id: Option<Uuid> = existing.get("notebook_note_id");
    let cur_nb_title: Option<String> = existing.get("notebook_title");
    let created_at: DateTime<Utc> = existing.get("created_at");

    // Enforce access to the existing private channel before allowing any project mutation
    // (prevents non-members from hijacking or unbinding a private-channel project).
    if let Some(cid) = cur_channel {
        verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?;
    }

    let name = match req.name.as_deref() {
        Some(n) => normalize_title(n)?,
        None => cur_name,
    };
    let description = match req.description.as_deref() {
        Some(d) => normalize_description(d)?,
        None => cur_desc,
    };
    let status = match req.status.as_deref() {
        Some(s) => normalize_project_status(Some(s))?,
        None => cur_status,
    };
    let lead_id = match req.lead_id {
        Some(v) => v,
        None => cur_lead,
    };
    let start_date = match req.start_date {
        Some(v) => normalize_project_date_opt(v.as_deref())?,
        None => cur_start,
    };
    let target_date = match req.target_date {
        Some(v) => normalize_project_date_opt(v.as_deref())?,
        None => cur_target,
    };
    validate_project_date_range(start_date.as_deref(), target_date.as_deref())?;
    verify_workspace_issue_refs(&state.db, workspace_id, user_id, &role, lead_id, None, None)
        .await?;

    let channel_id = match req.channel_id {
        Some(v) => v,
        None => cur_channel,
    };
    let channel_name = match channel_id {
        Some(cid) => {
            Some(verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?)
        }
        None => None,
    };
    let notebook_note_id = match req.notebook_note_id {
        Some(v) => v,
        None => cur_nb_id,
    };
    if let Some(nid) = notebook_note_id
        && req.notebook_note_id.is_some()
    {
        verify_shared_notebook_note_in_ws(&state.db, workspace_id, nid, user_id, &role).await?;
    }
    let notebook_title = match req.notebook_title {
        Some(v) => v
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(120).collect::<String>()),
        None => cur_nb_title,
    };

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        "UPDATE issue_projects
         SET name = $2, description = $3, status = $4, lead_id = $5,
             start_date = $6, target_date = $7, channel_id = $8,
             notebook_note_id = $9, notebook_title = $10, updated_at = now()
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(project_id)
    .bind(&name)
    .bind(&description)
    .bind(&status)
    .bind(lead_id)
    .bind(start_date.as_deref())
    .bind(target_date.as_deref())
    .bind(channel_id)
    .bind(notebook_note_id)
    .bind(notebook_title.as_deref())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let lead_name = match lead_id {
        Some(uid) => Some(user_display_name(&state.db, uid).await),
        None => None,
    };
    let counts = sqlx::query(
        "SELECT COUNT(*)::bigint AS total,
                COUNT(*) FILTER (WHERE status = $2)::bigint AS done
         FROM issues
         WHERE workspace_id = $1 AND project_id = $3 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(ISSUE_STATUS_DONE)
    .bind(project_id)
    .fetch_one(&state.db)
    .await?;
    let issue_count = counts.get::<i64, _>("total").max(0) as u32;
    let done_count = counts.get::<i64, _>("done").max(0) as u32;

    Ok(Json(IssueProjectDto {
        id: project_id,
        workspace_id,
        name,
        description,
        status,
        lead_id,
        lead_name,
        start_date,
        target_date,
        channel_id,
        channel_name,
        notebook_note_id,
        notebook_title,
        issue_count,
        done_count,
        created_at,
    }))
}

pub async fn delete_project(
    State(state): St,
    headers: HeaderMap,
    Path(project_id): Path<Uuid>,
) -> ApiResult<Json<DeleteIssueProjectResponse>> {
    let row = sqlx::query(
        "SELECT workspace_id, channel_id FROM issue_projects WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(project_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    let workspace_id: Uuid = row.get("workspace_id");
    let cur_channel: Option<Uuid> = row.get("channel_id");

    let (user_id, role) = require_non_guest(&state, &headers, workspace_id).await?;
    if let Some(cid) = cur_channel {
        verify_channel_access_in_ws(&state.db, workspace_id, cid, user_id, &role).await?;
    }
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        "UPDATE issue_projects
         SET deleted_at = now(), updated_at = now()
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(project_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "UPDATE issues
         SET project_id = NULL, updated_at = now()
         WHERE workspace_id = $1 AND project_id = $2 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(project_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(DeleteIssueProjectResponse {
        deleted: true,
        project_id,
    }))
}

pub async fn create_cycle(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<CreateIssueCycleRequest>,
) -> ApiResult<Json<IssueCycleDto>> {
    let (user_id, _role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;
    let name = normalize_title(&req.name)?;
    if req.ends_at <= req.starts_at || req.ends_at - req.starts_at > Duration::days(90) {
        return Err(ApiError::bad_request(
            "invalid_cycle_range",
            "Cycle duration must be between 1 and 90 days",
        ));
    }
    let status = normalize_cycle_status(req.status.as_deref())?;
    let cid = Uuid::new_v4();
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    if status == "active" {
        sqlx::query(
            "UPDATE issue_cycles SET status = 'completed', updated_at = now()
             WHERE workspace_id = $1 AND status = 'active'",
        )
        .bind(workspace_id)
        .execute(&mut *tx)
        .await?;
    }
    sqlx::query(
        "INSERT INTO issue_cycles (id, workspace_id, name, status, starts_at, ends_at, created_by)
         VALUES ($1,$2,$3,$4,$5,$6,$7)",
    )
    .bind(cid)
    .bind(workspace_id)
    .bind(&name)
    .bind(&status)
    .bind(req.starts_at)
    .bind(req.ends_at)
    .bind(user_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(IssueCycleDto {
        id: cid,
        workspace_id,
        name,
        status,
        starts_at: req.starts_at,
        ends_at: req.ends_at,
        total_count: 0,
        done_count: 0,
        in_progress_count: 0,
        burnup_points: build_cycle_burnup(0, 0, 0),
    }))
}

async fn require_workspace_admin(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<Uuid> {
    let (user_id, role) = require_workspace_member(state, headers, workspace_id).await?;
    if role != "owner" && role != "admin" {
        return Err(ApiError::forbidden(
            "issue_webhook_admin_required",
            "Only workspace owners and admins can manage Git issue webhooks",
        ));
    }
    Ok(user_id)
}

fn generate_git_webhook_token() -> (String, String) {
    let mut raw = [0u8; 24];
    rand::RngCore::fill_bytes(&mut rand::thread_rng(), &mut raw);
    let token = format!("oarchat_git_{}", hex::encode(raw));
    let hash = hex::encode(Sha256::digest(token.as_bytes()));
    (token, hash)
}

pub async fn get_git_branch_config(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<IssueGitBranchConfigDto>> {
    let (_uid, _role) = require_non_guest(&state, &headers, workspace_id).await?;
    let cfg = load_workspace_git_branch_config(&state.db, workspace_id).await?;
    Ok(Json(cfg))
}

pub async fn update_git_branch_config(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<UpdateIssueGitBranchConfigRequest>,
) -> ApiResult<Json<IssueGitBranchConfigDto>> {
    let admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, admin_id).await?;

    let current = load_workspace_git_branch_config(&state.db, workspace_id).await?;
    let key_prefix = match req.key_prefix.as_deref() {
        Some(raw) => normalize_issue_key_prefix(raw).map_err(|code| {
            ApiError::bad_request(code, "Issue key prefix must be 2 to 6 uppercase letters")
        })?,
        None => current.key_prefix,
    };
    let branch_format = match req.branch_format.as_deref() {
        Some(raw) => {
            let norm = raw.trim().to_ascii_lowercase();
            if ALL_ISSUE_BRANCH_FORMATS.contains(&norm.as_str()) {
                norm
            } else {
                return Err(ApiError::bad_request(
                    "invalid_issue_branch_format",
                    "Unsupported Git branch format template",
                ));
            }
        }
        None => current.branch_format,
    };
    let default_prefix = match req.default_prefix.as_deref() {
        Some(raw) => normalize_issue_branch_prefix(raw).map_err(|code| {
            ApiError::bad_request(
                code,
                "Branch prefix must be 1 to 16 lowercase alphanumeric/dash characters",
            )
        })?,
        None => current.default_prefix,
    };
    let auto_fix_for_bug = req.auto_fix_for_bug.unwrap_or(current.auto_fix_for_bug);
    let cjk_key_only = req.cjk_key_only.unwrap_or(current.cjk_key_only);

    let saved_cfg = IssueGitBranchConfigDto {
        key_prefix,
        branch_format,
        default_prefix,
        auto_fix_for_bug,
        cjk_key_only,
    };

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        "INSERT INTO workspace_issue_counters (
            workspace_id, prefix, next_number,
            branch_format, branch_default_prefix,
            branch_auto_fix_for_bug, branch_cjk_key_only
         ) VALUES ($1, $2, 1, $3, $4, $5, $6)
         ON CONFLICT (workspace_id) DO UPDATE SET
            prefix = EXCLUDED.prefix,
            branch_format = EXCLUDED.branch_format,
            branch_default_prefix = EXCLUDED.branch_default_prefix,
            branch_auto_fix_for_bug = EXCLUDED.branch_auto_fix_for_bug,
            branch_cjk_key_only = EXCLUDED.branch_cjk_key_only,
            updated_at = now()",
    )
    .bind(workspace_id)
    .bind(&saved_cfg.key_prefix)
    .bind(&saved_cfg.branch_format)
    .bind(&saved_cfg.default_prefix)
    .bind(saved_cfg.auto_fix_for_bug)
    .bind(saved_cfg.cjk_key_only)
    .execute(&mut *tx)
    .await?;

    // Recompute auto-generated branches for existing non-custom workspace issues so rule changes
    // immediately reflect on screen without disturbing manually customized branches.
    let auto_rows = sqlx::query(
        "SELECT i.id, i.issue_key, i.title, i.labels_json, i.git_branch,
                COALESCE(u.display_name, '') AS creator_name
         FROM issues i
         LEFT JOIN users u ON u.id = i.creator_id
         WHERE i.workspace_id = $1
           AND i.deleted_at IS NULL
           AND i.git_branch_custom = FALSE",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut updated_ids: Vec<Uuid> = Vec::new();
    let mut updated_branches: Vec<String> = Vec::new();
    for r in auto_rows {
        let iid: Uuid = r.get("id");
        let ikey: String = r.get("issue_key");
        let ititle: String = r.get("title");
        let labels_val: Value = r.get("labels_json");
        let labels: Vec<String> = serde_json::from_value(labels_val).unwrap_or_default();
        let old_branch: String = r.get("git_branch");
        let creator_name: String = r.get("creator_name");
        let author_hint = if !creator_name.trim().is_empty() {
            Some(creator_name.as_str())
        } else {
            None
        };
        let next_branch =
            generate_issue_git_branch(&saved_cfg, &ikey, &ititle, &labels, author_hint);
        if next_branch != old_branch {
            updated_ids.push(iid);
            updated_branches.push(next_branch);
        }
    }
    if !updated_ids.is_empty() {
        sqlx::query(
            "UPDATE issues i
             SET git_branch = t.branch, updated_at = now()
             FROM UNNEST($1::uuid[], $2::text[]) AS t(id, branch)
             WHERE i.id = t.id AND i.deleted_at IS NULL",
        )
        .bind(&updated_ids)
        .bind(&updated_branches)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    broadcast_issues_upserted_bulk(&state, updated_ids).await;

    Ok(Json(saved_cfg))
}

pub async fn list_git_webhooks(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<Vec<IssueGitWebhookDto>>> {
    let _admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    let rows = sqlx::query(
        "SELECT id, workspace_id, name, created_at
         FROM issue_git_webhooks
         WHERE workspace_id = $1 AND revoked_at IS NULL
         ORDER BY created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(
        rows.into_iter()
            .map(|r| IssueGitWebhookDto {
                id: r.get("id"),
                workspace_id: r.get("workspace_id"),
                name: r.get("name"),
                created_at: r.get("created_at"),
            })
            .collect(),
    ))
}

pub async fn create_git_webhook(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<CreateIssueGitWebhookRequest>,
) -> ApiResult<Json<CreateIssueGitWebhookResponse>> {
    let admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, admin_id).await?;
    let name = if req.name.trim().is_empty() {
        "Git Auto-State".to_string()
    } else {
        normalize_title(&req.name)?
    };
    let (token, token_hash) = generate_git_webhook_token();
    let id = Uuid::new_v4();
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let created_at: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO issue_git_webhooks (id, workspace_id, name, token_hash, created_by)
         VALUES ($1, $2, $3, $4, $5)
         RETURNING created_at",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&token_hash)
    .bind(admin_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let webhook_path = format!("/v1/issues/git-webhook/{token}");
    Ok(Json(CreateIssueGitWebhookResponse {
        webhook: IssueGitWebhookDto {
            id,
            workspace_id,
            name,
            created_at,
        },
        token,
        webhook_path,
    }))
}

pub async fn revoke_git_webhook(
    State(state): St,
    headers: HeaderMap,
    Path((workspace_id, webhook_id)): Path<(Uuid, Uuid)>,
) -> ApiResult<Json<Value>> {
    let admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, admin_id).await?;
    let res = sqlx::query(
        "UPDATE issue_git_webhooks SET revoked_at = now()
         WHERE id = $1 AND workspace_id = $2 AND revoked_at IS NULL",
    )
    .bind(webhook_id)
    .bind(workspace_id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    Ok(Json(json!({ "ok": true, "revoked_id": webhook_id })))
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedGitWebhook {
    action: String,
    branch: String,
    title: String,
    body: String,
    pr_ref: Option<String>,
}

fn strip_git_ref_prefix(raw: &str) -> &str {
    raw.trim()
        .strip_prefix("refs/heads/")
        .or_else(|| raw.trim().strip_prefix("refs/tags/"))
        .unwrap_or(raw.trim())
}

fn collect_commit_messages(commits: Option<&Vec<Value>>) -> String {
    let Some(arr) = commits else {
        return String::new();
    };
    let mut parts = Vec::new();
    for item in arr.iter().take(20) {
        if let Some(msg) = item.get("message").and_then(Value::as_str) {
            let trimmed = msg.trim();
            if !trimmed.is_empty() {
                parts.push(trimmed.chars().take(400).collect::<String>());
            }
        }
    }
    parts.join("\n")
}

/// Parses inbound webhooks from GitHub (`pull_request` / `push`), GitLab
/// (`merge_request` / `push`), and OarChat's flat `IssueGitWebhookPayload` schema.
fn parse_git_webhook_payload(headers: &HeaderMap, raw: &Value) -> ParsedGitWebhook {
    let gh_event = headers
        .get("x-github-event")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase());
    let gl_event = headers
        .get("x-gitlab-event")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase());
    let obj_kind = raw
        .get("object_kind")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase());

    // 1. GitLab Merge Request Hook
    if (obj_kind.as_deref() == Some("merge_request")
        || gl_event.as_deref() == Some("merge request hook"))
        && let Some(attrs) = raw.get("object_attributes").and_then(Value::as_object)
    {
        let gl_action = attrs
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let gl_state = attrs
            .get("state")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let is_draft = attrs.get("draft").and_then(Value::as_bool).unwrap_or(false)
            || attrs
                .get("work_in_progress")
                .and_then(Value::as_bool)
                .unwrap_or(false);
        let action = if gl_action == "merge" || gl_state == "merged" {
            "merged"
        } else if matches!(gl_action.as_str(), "open" | "reopen") && !is_draft {
            "opened"
        } else if gl_action == "open" && is_draft {
            "push"
        } else {
            ""
        };
        let pr_ref = attrs
            .get("iid")
            .and_then(Value::as_u64)
            .map(|n| format!("MR !{n}"));
        return ParsedGitWebhook {
            action: action.to_string(),
            branch: attrs
                .get("source_branch")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .trim()
                .to_string(),
            title: attrs
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            body: attrs
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            pr_ref,
        };
    }

    // 2. GitLab Push Hook
    if obj_kind.as_deref() == Some("push") || gl_event.as_deref() == Some("push hook") {
        let deleted = raw
            .get("after")
            .and_then(Value::as_str)
            .is_some_and(|s| s.chars().all(|c| c == '0') && !s.is_empty());
        if deleted {
            return ParsedGitWebhook::default();
        }
        return ParsedGitWebhook {
            action: "push".to_string(),
            branch: raw
                .get("ref")
                .and_then(Value::as_str)
                .map(strip_git_ref_prefix)
                .unwrap_or_default()
                .to_string(),
            title: String::new(),
            body: collect_commit_messages(raw.get("commits").and_then(Value::as_array)),
            pr_ref: None,
        };
    }

    // 3. GitHub Pull Request event
    if (gh_event.as_deref() == Some("pull_request") || raw.get("pull_request").is_some())
        && let Some(pr) = raw.get("pull_request").and_then(Value::as_object)
    {
        let gh_action = raw
            .get("action")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        let merged = pr.get("merged").and_then(Value::as_bool).unwrap_or(false);
        let draft = pr.get("draft").and_then(Value::as_bool).unwrap_or(false);
        let action = if gh_action == "closed" && merged {
            "merged"
        } else if gh_action == "ready_for_review" {
            "ready_for_review"
        } else if matches!(gh_action.as_str(), "opened" | "reopened") && !draft {
            "opened"
        } else if gh_action == "opened" && draft {
            "push"
        } else {
            ""
        };
        let branch = pr
            .get("head")
            .and_then(|h| h.get("ref"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let pr_ref = pr
            .get("number")
            .or_else(|| raw.get("number"))
            .and_then(Value::as_u64)
            .map(|n| format!("PR #{n}"));
        return ParsedGitWebhook {
            action: action.to_string(),
            branch,
            title: pr
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            body: pr
                .get("body")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            pr_ref,
        };
    }

    // 4. GitHub Push event
    if gh_event.as_deref() == Some("push")
        || (raw.get("ref").and_then(Value::as_str).is_some()
            && (raw.get("head_commit").is_some() || raw.get("commits").is_some()))
    {
        if raw.get("deleted").and_then(Value::as_bool) == Some(true) {
            return ParsedGitWebhook::default();
        }
        return ParsedGitWebhook {
            action: "push".to_string(),
            branch: raw
                .get("ref")
                .and_then(Value::as_str)
                .map(strip_git_ref_prefix)
                .unwrap_or_default()
                .to_string(),
            title: raw
                .get("head_commit")
                .and_then(|hc| hc.get("message"))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            body: collect_commit_messages(raw.get("commits").and_then(Value::as_array)),
            pr_ref: None,
        };
    }

    // 5. Native OarChat flat payload fallback
    let flat: IssueGitWebhookPayload = serde_json::from_value(raw.clone()).unwrap_or_default();
    let pr_ref = flat
        .pr_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect());
    ParsedGitWebhook {
        action: flat.action.trim().to_ascii_lowercase(),
        branch: flat.branch,
        title: flat.title,
        body: flat.body,
        pr_ref,
    }
}

/// Inbound GitHub/GitLab webhook for automated PR/branch state transitions (`in_progress` / `in_review` / `done`).
pub async fn ingest_git_webhook(
    State(state): St,
    headers: HeaderMap,
    Path(token): Path<String>,
    Json(raw_payload): Json<Value>,
) -> ApiResult<Json<IssueGitWebhookResponse>> {
    let token_hash = hex::encode(Sha256::digest(token.trim().as_bytes()));
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT gw.workspace_id
         FROM issue_git_webhooks gw
         JOIN workspaces w ON w.id = gw.workspace_id
         WHERE gw.token_hash = $1
           AND gw.revoked_at IS NULL
           AND w.suspended_at IS NULL",
    )
    .bind(&token_hash)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::Unauthorized)?;

    crate::api::enforce_rate(
        &state,
        "issues_git_webhook",
        &workspace_id.to_string(),
        120,
        60,
    )
    .await?;

    let payload = parse_git_webhook_payload(&headers, &raw_payload);
    let combined = format!("{} {} {}", payload.branch, payload.title, payload.body);
    let keys = extract_issue_keys(&combined);
    if keys.is_empty() {
        return Ok(Json(IssueGitWebhookResponse {
            updated_keys: Vec::new(),
        }));
    }

    let action = payload.action.trim().to_ascii_lowercase();
    let target_status = match action.as_str() {
        "merged" => Some(ISSUE_STATUS_DONE),
        "opened" | "ready_for_review" => Some(ISSUE_STATUS_IN_REVIEW),
        "push" => Some(ISSUE_STATUS_IN_PROGRESS),
        _ => None,
    };
    let Some(next_status) = target_status else {
        return Ok(Json(IssueGitWebhookResponse {
            updated_keys: Vec::new(),
        }));
    };

    let pr_ref = payload
        .pr_ref
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.chars().take(120).collect::<String>());

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    // Guard against terminal/forward status regression:
    // - `push` only advances early states (`triage`/`backlog`/`todo`) -> `in_progress`, never regressing `in_review`/`done`/`canceled`.
    // - `opened`/`ready_for_review` never regresses `done`/`canceled`.
    // - `merged` advances any non-`done` issue to `done`.
    let rows = sqlx::query(
        "UPDATE issues
         SET status = $3,
             pr_ref = COALESCE($4, pr_ref),
             snoozed_until = NULL,
             updated_at = now()
         WHERE workspace_id = $1
           AND issue_key = ANY($2)
           AND deleted_at IS NULL
           AND (
               ($3 = 'done' AND (status <> 'done' OR ($4 IS NOT NULL AND pr_ref IS DISTINCT FROM $4)))
               OR ($3 = 'in_review' AND status NOT IN ('done', 'canceled') AND (status <> 'in_review' OR ($4 IS NOT NULL AND pr_ref IS DISTINCT FROM $4)))
               OR ($3 = 'in_progress' AND status IN ('triage', 'backlog', 'todo'))
           )
         RETURNING id, issue_key",
    )
    .bind(workspace_id)
    .bind(&keys)
    .bind(next_status)
    .bind(pr_ref.as_deref())
    .fetch_all(&mut *tx)
    .await?;
    let mut updated_keys = Vec::with_capacity(rows.len());
    let mut updated_ids = Vec::with_capacity(rows.len());
    let act_body = match pr_ref.as_deref() {
        Some(pr) => format!("Git {action} ({pr}) -> moved to {next_status}"),
        None => format!("Git {action} -> moved to {next_status}"),
    };
    for r in rows {
        let id: Uuid = r.get("id");
        let k: String = r.get("issue_key");
        record_activity_in_tx(&mut tx, id, None, "Git Webhook", "system", &act_body).await?;
        updated_ids.push(id);
        updated_keys.push(k);
    }
    tx.commit().await?;

    let hydrated = hydrate_issues_by_ids(&state.db, &updated_ids).await?;
    for iss in &hydrated {
        sync_linked_channel_card(&state, iss).await;
        broadcast_issue_upserted(&state, iss).await;
    }
    Ok(Json(IssueGitWebhookResponse { updated_keys }))
}

pub async fn list_labels(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
) -> ApiResult<Json<Vec<IssueLabelDto>>> {
    let (user_id, role) = require_workspace_member(&state, &headers, workspace_id).await?;
    let is_guest = role == "guest";
    let issue_ids: Vec<Uuid> = if is_guest {
        sqlx::query_scalar(
            "SELECT i.id
             FROM issues i
             JOIN channel_members cm ON cm.channel_id = i.channel_id AND cm.user_id = $2
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND i.status <> 'triage'
               AND COALESCE(i.source_type, '') <> 'beacon'
             LIMIT 500",
        )
        .bind(workspace_id)
        .bind(user_id)
        .fetch_all(&state.db)
        .await?
    } else {
        sqlx::query_scalar(
            "SELECT i.id
             FROM issues i
             LEFT JOIN channels c ON c.id = i.channel_id
             WHERE i.workspace_id = $1
               AND i.deleted_at IS NULL
               AND (
                   i.channel_id IS NULL
                   OR c.kind = 'public'
                   OR $2 IN ('owner', 'admin')
                   OR EXISTS (
                       SELECT 1 FROM channel_members cm
                       WHERE cm.channel_id = i.channel_id AND cm.user_id = $3
                   )
               )
             LIMIT 500",
        )
        .bind(workspace_id)
        .bind(&role)
        .bind(user_id)
        .fetch_all(&state.db)
        .await?
    };
    let issues = hydrate_issues_by_ids(&state.db, &issue_ids).await?;
    let labels = load_workspace_labels(&state.db, workspace_id, &issues).await?;
    Ok(Json(labels))
}

pub async fn create_label(
    State(state): St,
    headers: HeaderMap,
    Path(workspace_id): Path<Uuid>,
    Json(req): Json<CreateIssueLabelRequest>,
) -> ApiResult<Json<IssueLabelDto>> {
    let (user_id, _role) = require_non_guest(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, user_id).await?;

    let name = normalize_label_name(&req.name)?;
    let name_lower = name.to_ascii_lowercase();
    let color_token = normalize_label_color(req.color_token.as_deref(), &name)?;
    let description = normalize_label_description(&req.description)?;

    let count: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM issue_labels WHERE workspace_id = $1")
            .bind(workspace_id)
            .fetch_one(&state.db)
            .await?;
    if count >= MAX_WORKSPACE_LABELS {
        return Err(ApiError::bad_request(
            "issue_label_limit_reached",
            "Workspace label limit reached",
        ));
    }

    let id = Uuid::new_v4();
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let row = sqlx::query(
        "INSERT INTO issue_labels (id, workspace_id, name, name_lower, color_token, description)
         VALUES ($1, $2, $3, $4, $5, $6)
         ON CONFLICT (workspace_id, name_lower) DO NOTHING
         RETURNING created_at, updated_at",
    )
    .bind(id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&name_lower)
    .bind(&color_token)
    .bind(&description)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(|| {
        ApiError::conflict(
            "issue_label_exists",
            "A label with this name already exists in the workspace",
        )
    })?;
    tx.commit().await?;

    Ok(Json(IssueLabelDto {
        id,
        workspace_id,
        name,
        color_token,
        description,
        issue_count: 0,
        created_at: row.get("created_at"),
        updated_at: row.get("updated_at"),
    }))
}

pub async fn update_label(
    State(state): St,
    headers: HeaderMap,
    Path(label_id): Path<Uuid>,
    Json(req): Json<UpdateIssueLabelRequest>,
) -> ApiResult<Json<IssueLabelDto>> {
    let existing = sqlx::query(
        "SELECT id, workspace_id, name, name_lower, color_token, description, created_at
         FROM issue_labels
         WHERE id = $1",
    )
    .bind(label_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = existing.get("workspace_id");
    let admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, admin_id).await?;

    let old_name: String = existing.get("name");
    let old_lower: String = existing.get("name_lower");
    let cur_color: String = existing.get("color_token");
    let cur_desc: String = existing.get("description");
    let created_at: DateTime<Utc> = existing.get("created_at");

    let name = match req.name.as_deref() {
        Some(n) => normalize_label_name(n)?,
        None => old_name.clone(),
    };
    let name_lower = name.to_ascii_lowercase();
    let color_token = match req.color_token.as_deref() {
        Some(c) => normalize_label_color(Some(c), &name)?,
        None => cur_color,
    };
    let description = match req.description.as_deref() {
        Some(d) => normalize_label_description(d)?,
        None => cur_desc,
    };

    if name_lower != old_lower {
        let dup: bool = sqlx::query_scalar(
            "SELECT EXISTS(
                SELECT 1 FROM issue_labels
                WHERE workspace_id = $1 AND name_lower = $2 AND id <> $3
             )",
        )
        .bind(workspace_id)
        .bind(&name_lower)
        .bind(label_id)
        .fetch_one(&state.db)
        .await?;
        if dup {
            return Err(ApiError::conflict(
                "issue_label_exists",
                "Another label with this name already exists in the workspace",
            ));
        }
    }

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let updated_at: DateTime<Utc> = sqlx::query_scalar(
        "UPDATE issue_labels
         SET name = $2, name_lower = $3, color_token = $4, description = $5, updated_at = now()
         WHERE id = $1
         RETURNING updated_at",
    )
    .bind(label_id)
    .bind(&name)
    .bind(&name_lower)
    .bind(&color_token)
    .bind(&description)
    .fetch_one(&mut *tx)
    .await?;

    let mut updated_issue_ids: Vec<Uuid> = Vec::new();
    let mut updated_labels_json: Vec<Value> = Vec::new();
    let mut updated_branches: Vec<String> = Vec::new();
    let mut issue_count = 0u32;
    let branch_cfg = load_workspace_git_branch_config(&state.db, workspace_id).await?;
    let issue_rows = sqlx::query(
        "SELECT i.id, i.issue_key, i.title, i.labels_json, i.git_branch, i.git_branch_custom,
                COALESCE(u.display_name, '') AS creator_name
         FROM issues i
         LEFT JOIN users u ON u.id = i.creator_id
         WHERE i.workspace_id = $1 AND i.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await?;

    for r in issue_rows {
        let iid: Uuid = r.get("id");
        let cur_val: Value = r.get("labels_json");
        let cur_lbs: Vec<String> = serde_json::from_value(cur_val).unwrap_or_default();
        let has_old = cur_lbs
            .iter()
            .any(|lb| lb.trim().to_ascii_lowercase() == old_lower);
        if !has_old {
            continue;
        }
        issue_count += 1;
        if name != old_name {
            let replaced: Vec<String> = cur_lbs
                .iter()
                .map(|lb| {
                    if lb.trim().to_ascii_lowercase() == old_lower {
                        name.clone()
                    } else {
                        lb.clone()
                    }
                })
                .collect();
            let next_lbs = normalize_labels(&replaced);
            let custom_branch: bool = r.get("git_branch_custom");
            let old_branch: String = r.get("git_branch");
            let next_branch = if custom_branch {
                old_branch
            } else {
                let ikey: String = r.get("issue_key");
                let ititle: String = r.get("title");
                let creator_name: String = r.get("creator_name");
                let hint = (!creator_name.trim().is_empty()).then_some(creator_name.as_str());
                generate_issue_git_branch(&branch_cfg, &ikey, &ititle, &next_lbs, hint)
            };
            updated_issue_ids.push(iid);
            updated_labels_json.push(json!(next_lbs));
            updated_branches.push(next_branch);
        }
    }
    if !updated_issue_ids.is_empty() {
        sqlx::query(
            "UPDATE issues i
             SET labels_json = t.labels, git_branch = t.branch, updated_at = now()
             FROM UNNEST($1::uuid[], $2::jsonb[], $3::text[]) AS t(id, labels, branch)
             WHERE i.id = t.id AND i.deleted_at IS NULL",
        )
        .bind(&updated_issue_ids)
        .bind(&updated_labels_json)
        .bind(&updated_branches)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    broadcast_issues_upserted_bulk(&state, updated_issue_ids).await;

    Ok(Json(IssueLabelDto {
        id: label_id,
        workspace_id,
        name,
        color_token,
        description,
        issue_count,
        created_at,
        updated_at,
    }))
}

pub async fn delete_label(
    State(state): St,
    headers: HeaderMap,
    Path(label_id): Path<Uuid>,
) -> ApiResult<Json<DeleteIssueLabelResponse>> {
    let existing = sqlx::query(
        "SELECT id, workspace_id, name_lower
         FROM issue_labels
         WHERE id = $1",
    )
    .bind(label_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    let workspace_id: Uuid = existing.get("workspace_id");
    let target_lower: String = existing.get("name_lower");
    let admin_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_issue_write_rate(&state, workspace_id, admin_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    sqlx::query("DELETE FROM issue_labels WHERE id = $1")
        .bind(label_id)
        .execute(&mut *tx)
        .await?;

    let branch_cfg = load_workspace_git_branch_config(&state.db, workspace_id).await?;
    let issue_rows = sqlx::query(
        "SELECT i.id, i.issue_key, i.title, i.labels_json, i.git_branch, i.git_branch_custom,
                COALESCE(u.display_name, '') AS creator_name
         FROM issues i
         LEFT JOIN users u ON u.id = i.creator_id
         WHERE i.workspace_id = $1 AND i.deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_all(&mut *tx)
    .await?;

    let mut affected_ids: Vec<Uuid> = Vec::new();
    let mut updated_labels_json: Vec<Value> = Vec::new();
    let mut updated_branches: Vec<String> = Vec::new();
    for r in issue_rows {
        let iid: Uuid = r.get("id");
        let cur_val: Value = r.get("labels_json");
        let cur_lbs: Vec<String> = serde_json::from_value(cur_val).unwrap_or_default();
        if !cur_lbs
            .iter()
            .any(|lb| lb.trim().to_ascii_lowercase() == target_lower)
        {
            continue;
        }
        let next_lbs: Vec<String> = cur_lbs
            .into_iter()
            .filter(|lb| lb.trim().to_ascii_lowercase() != target_lower)
            .collect();
        let custom_branch: bool = r.get("git_branch_custom");
        let old_branch: String = r.get("git_branch");
        let next_branch = if custom_branch {
            old_branch
        } else {
            let ikey: String = r.get("issue_key");
            let ititle: String = r.get("title");
            let creator_name: String = r.get("creator_name");
            let hint = (!creator_name.trim().is_empty()).then_some(creator_name.as_str());
            generate_issue_git_branch(&branch_cfg, &ikey, &ititle, &next_lbs, hint)
        };
        affected_ids.push(iid);
        updated_labels_json.push(json!(next_lbs));
        updated_branches.push(next_branch);
    }
    if !affected_ids.is_empty() {
        sqlx::query(
            "UPDATE issues i
             SET labels_json = t.labels, git_branch = t.branch, updated_at = now()
             FROM UNNEST($1::uuid[], $2::jsonb[], $3::text[]) AS t(id, labels, branch)
             WHERE i.id = t.id AND i.deleted_at IS NULL",
        )
        .bind(&affected_ids)
        .bind(&updated_labels_json)
        .bind(&updated_branches)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;

    let affected_count = affected_ids.len() as u32;
    broadcast_issues_upserted_bulk(&state, affected_ids).await;

    Ok(Json(DeleteIssueLabelResponse {
        deleted: true,
        label_id,
        affected_issues: affected_count,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_linear_style_issue_keys_from_branch_and_pr_text() {
        let keys = extract_issue_keys(
            "fix/oar-142-wal-reconnect-race fixes OAR-142 and relates to ENG-9 (ignore foo_bar-1)",
        );
        assert_eq!(keys, vec!["OAR-142".to_string(), "ENG-9".to_string()]);
    }

    #[test]
    fn slugifies_branch_names_cleanly() {
        assert_eq!(
            slugify_branch("OAR-142", "Fix SQLite WAL reconnect race!"),
            "feat/oar-142-fix-sqlite-wal-reconnect-race"
        );
        assert_eq!(slugify_branch("OAR-145", "修复中文标题"), "feat/oar-145");
    }

    #[test]
    fn validates_issue_status_and_priority_allowlists() {
        assert_eq!(
            normalize_status(Some("IN_REVIEW"), ISSUE_STATUS_TODO).unwrap(),
            "in_review"
        );
        assert_eq!(
            normalize_status(Some("invalid_state"), ISSUE_STATUS_TODO)
                .unwrap_err()
                .code(),
            "invalid_issue_status"
        );
        assert_eq!(
            normalize_priority(Some("urgent"), ISSUE_PRIORITY_MEDIUM).unwrap(),
            "urgent"
        );
        assert_eq!(
            normalize_priority(Some("p0"), ISSUE_PRIORITY_MEDIUM)
                .unwrap_err()
                .code(),
            "invalid_issue_priority"
        );
        assert_eq!(
            normalize_project_status(Some("near_launch")).unwrap(),
            "near_launch"
        );
        assert_eq!(
            normalize_project_status(Some("bogus")).unwrap_err().code(),
            "invalid_project_status"
        );
        assert_eq!(
            normalize_project_date_opt(Some("2027-01-18"))
                .unwrap()
                .as_deref(),
            Some("2027-01-18")
        );
        assert_eq!(
            normalize_project_date_opt(Some("2027-99-01"))
                .unwrap_err()
                .code(),
            "invalid_project_date"
        );
        assert!(validate_project_date_range(Some("2026-12-01"), Some("2027-01-18")).is_ok());
        assert_eq!(
            validate_project_date_range(Some("2027-02-01"), Some("2027-01-18"))
                .unwrap_err()
                .code(),
            "invalid_project_date_range"
        );
        assert_eq!(
            normalize_cycle_status(Some("upcoming")).unwrap(),
            "upcoming"
        );
        assert_eq!(
            normalize_cycle_status(Some("bogus")).unwrap_err().code(),
            "invalid_cycle_status"
        );
        assert_eq!(
            normalize_source_type(Some("Beacon")).unwrap().as_deref(),
            Some("beacon")
        );
        assert_eq!(
            normalize_source_type(Some("bogus")).unwrap_err().code(),
            "invalid_source_type"
        );
        let (tok, hash) = generate_git_webhook_token();
        assert!(tok.starts_with("oarchat_git_"));
        assert_eq!(hash, hex::encode(Sha256::digest(tok.as_bytes())));
    }

    #[test]
    fn formats_structured_field_change_activity_strings() {
        assert_eq!(
            format_assignee_activity(None, Some("苏眠")),
            "Assigned to 苏眠"
        );
        assert_eq!(
            format_assignee_activity(Some("苏眠"), Some("林一")),
            "Changed assignee from 苏眠 to 林一"
        );
        assert_eq!(
            format_assignee_activity(Some("林一"), None),
            "Unassigned 林一"
        );
        assert_eq!(
            format_named_field_activity("cycle", Some("Cycle 11"), Some("Cycle 12")),
            "Changed cycle from Cycle 11 to Cycle 12"
        );
        assert_eq!(
            format_named_field_activity("project", None, Some("OarChat Core")),
            "Added to project OarChat Core"
        );
        assert_eq!(
            format_channel_activity(Some("产品设计"), Some("研发")),
            "Changed channel from #产品设计 to #研发"
        );
        assert_eq!(
            format_channel_activity(None, Some("产品设计")),
            "Linked channel #产品设计"
        );
    }

    #[test]
    fn normalizes_workspace_labels_and_batch_deltas() {
        assert_eq!(normalize_label_name("  客户  反馈 ").unwrap(), "客户 反馈");
        assert_eq!(
            normalize_label_name("   ").unwrap_err().code(),
            "issue_label_name_empty"
        );
        assert_eq!(
            normalize_label_name(&"a".repeat(33)).unwrap_err().code(),
            "issue_label_name_too_long"
        );
        assert_eq!(normalize_label_color(None, "bug").unwrap(), "red");
        assert_eq!(
            normalize_label_color(Some("Purple"), "x").unwrap(),
            "purple"
        );
        assert_eq!(
            normalize_label_color(Some("#ff00ff"), "x")
                .unwrap_err()
                .code(),
            "invalid_issue_label_color"
        );
        // Case-insensitive batch delta + MAX_LABELS_PER_ISSUE cap
        let merged = apply_batch_label_delta(
            &["bug".into(), "Security".into(), "ux".into()],
            &["security".into(), "iOS".into()],
            &["BUG".into()],
        );
        assert_eq!(
            merged,
            vec!["Security".to_string(), "ux".to_string(), "iOS".to_string()]
        );
        let capped = apply_batch_label_delta(
            &[
                "l1".into(),
                "l2".into(),
                "l3".into(),
                "l4".into(),
                "l5".into(),
                "l6".into(),
                "l7".into(),
            ],
            &["l8".into(), "l9".into(), "l10".into()],
            &[],
        );
        assert_eq!(capped.len(), MAX_LABELS_PER_ISSUE);
        assert_eq!(capped.last().map(String::as_str), Some("l8"));
    }

    #[test]
    fn parses_github_gitlab_and_flat_git_webhook_payloads() {
        // GitHub pull_request merged
        let mut gh_headers = HeaderMap::new();
        gh_headers.insert("x-github-event", "pull_request".parse().unwrap());
        let gh_merged = parse_git_webhook_payload(
            &gh_headers,
            &json!({
                "action": "closed",
                "number": 418,
                "pull_request": {
                    "number": 418,
                    "merged": true,
                    "draft": false,
                    "title": "Fix WAL stall (OAR-142)",
                    "body": "Closes OAR-142",
                    "head": { "ref": "fix/oar-142-wal-stall" }
                }
            }),
        );
        assert_eq!(gh_merged.action, "merged");
        assert_eq!(gh_merged.branch, "fix/oar-142-wal-stall");
        assert_eq!(gh_merged.pr_ref.as_deref(), Some("PR #418"));

        // GitHub push
        let mut gh_push_headers = HeaderMap::new();
        gh_push_headers.insert("x-github-event", "push".parse().unwrap());
        let gh_push = parse_git_webhook_payload(
            &gh_push_headers,
            &json!({
                "ref": "refs/heads/feat/oar-99-sync",
                "deleted": false,
                "head_commit": { "message": "wip OAR-99" },
                "commits": [{ "message": "implement OAR-99" }]
            }),
        );
        assert_eq!(gh_push.action, "push");
        assert_eq!(gh_push.branch, "feat/oar-99-sync");
        assert_eq!(extract_issue_keys(&gh_push.branch), vec!["OAR-99"]);

        // GitLab merge_request opened + merged
        let gl_mr = parse_git_webhook_payload(
            &HeaderMap::new(),
            &json!({
                "object_kind": "merge_request",
                "object_attributes": {
                    "iid": 77,
                    "action": "open",
                    "state": "opened",
                    "draft": false,
                    "source_branch": "feat/eng-12-cache",
                    "title": "ENG-12 fix cache",
                    "description": "Resolves ENG-12"
                }
            }),
        );
        assert_eq!(gl_mr.action, "opened");
        assert_eq!(gl_mr.pr_ref.as_deref(), Some("MR !77"));
        assert_eq!(gl_mr.branch, "feat/eng-12-cache");

        // Flat native OarChat payload still works
        let flat = parse_git_webhook_payload(
            &HeaderMap::new(),
            &json!({
                "action": "ready_for_review",
                "branch": "fix/oar-7",
                "title": "Fix OAR-7",
                "body": "",
                "pr_ref": "PR #7"
            }),
        );
        assert_eq!(flat.action, "ready_for_review");
        assert_eq!(flat.pr_ref.as_deref(), Some("PR #7"));
    }
}
