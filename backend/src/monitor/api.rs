//! Workspace REST API, Outbound Agent Telemetry Ingest, and Install Script Handlers for Beacon.

use crate::auth;
use crate::db;
use crate::error::{ApiError, ApiResult};
use crate::models::{attach_monitor_card, normalize_body_full_with_limits_and_card};
use crate::monitor::{
    AGENT_TOKEN_PREFIX, DEFAULT_REPORT_INTERVAL_SECS, clamp_nonneg, clamp_pct,
    clamp_report_interval, compute_live_status_with_probes, effective_offline_grace_secs,
    ensure_alert_channel_bindable_in_tx, ensure_default_rules, generate_prefixed_id,
    group_label_for, is_rule_in_cooldown, jobs::evaluate_probe_rules_for_node,
    mask_inaccessible_node_alert_channels, node_summary_from_row,
    node_summary_from_row_with_probes, normalize_group_key, post_system_monitor_card_to_channel,
    probes::validate_probe_target, random_token, rule_dedup_key, severity_badge_label, sha256_hex,
    truncate_clean, unmute_expired_incidents_for_workspace,
};
use crate::state::AppState;
use axum::Json;
use axum::extract::{ConnectInfo, Extension, Path, Query, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Duration, Utc};
use oarchat_protocol::{
    BatchAckMonitorIncidentsRequest, BatchAckMonitorIncidentsResponse,
    CreateMonitorAlertRuleRequest, CreateMonitorNodeRequest, CreateMonitorNodeResponse,
    CreateMonitorProbeRequest, MessageDto, MonitorAgentIngestRequest, MonitorAgentIngestResponse,
    MonitorAlertRuleDto, MonitorAlertsResponse, MonitorCardDto, MonitorContainerDto,
    MonitorDiskPartitionDto, MonitorFleetOverviewResponse, MonitorIncidentActionRequest,
    MonitorIncidentDto, MonitorMetricPointDto, MonitorNodeDetailResponse, MonitorNodeSummaryDto,
    MonitorProbeDto, MonitorProcessDto, RotateMonitorNodeTokenResponse, ShareMonitorCardRequest,
    UpdateMonitorAlertRuleRequest, UpdateMonitorNodeRequest,
};
use serde::Deserialize;
use sqlx::Row;
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use uuid::Uuid;

type St = State<AppState>;

const MONITOR_ADMIN_WRITE_LIMIT_PER_MIN: u32 = 60;
const MONITOR_INGEST_IP_LIMIT_PER_MIN: u32 = 240;
const MONITOR_INGEST_NODE_LIMIT_PER_MIN: u32 = 30;
const MONITOR_INGEST_AUTH_FAIL_IP_LIMIT_PER_MIN: u32 = 30;
const MONITOR_MAX_NODES_PER_WORKSPACE: i64 = 100;
const MONITOR_MAX_PROBES_PER_WORKSPACE: i64 = 32;
const MONITOR_MAX_PROBES_PER_NODE: i64 = 16;
const MONITOR_MAX_ALERT_RULES_PER_WORKSPACE: i64 = 64;

async fn authenticate_user_session(state: &AppState, headers: &HeaderMap) -> ApiResult<Uuid> {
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
    if raw.starts_with(AGENT_TOKEN_PREFIX) || raw.starts_with("oca_live_") {
        return Err(ApiError::forbidden(
            "monitor_agent_token_not_user_session",
            "Agent tokens cannot access workspace user endpoints",
        ));
    }
    let (user_id, _, _) = auth::require_ws_session(raw, state).await?;
    Ok(user_id)
}

async fn require_workspace_non_guest_for_user(
    state: &AppState,
    user_id: Uuid,
    workspace_id: Uuid,
) -> ApiResult<String> {
    let role = db::workspace_role(&state.db, workspace_id, user_id)
        .await?
        .ok_or(ApiError::NotFound)?;
    if role == "guest" {
        return Err(ApiError::forbidden(
            "guest_monitor_forbidden",
            "External guests cannot access server monitoring",
        ));
    }
    Ok(role)
}

async fn require_workspace_admin_for_user(
    state: &AppState,
    user_id: Uuid,
    workspace_id: Uuid,
) -> ApiResult<()> {
    let role = require_workspace_non_guest_for_user(state, user_id, workspace_id).await?;
    if role != "owner" && role != "admin" {
        return Err(ApiError::forbidden(
            "monitor_admin_required",
            "Only workspace owners and admins can manage server monitoring resources",
        ));
    }
    Ok(())
}

async fn require_workspace_non_guest(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<(Uuid, String)> {
    let user_id = authenticate_user_session(state, headers).await?;
    let role = require_workspace_non_guest_for_user(state, user_id, workspace_id).await?;
    Ok((user_id, role))
}

async fn require_workspace_admin(
    state: &AppState,
    headers: &HeaderMap,
    workspace_id: Uuid,
) -> ApiResult<Uuid> {
    let user_id = authenticate_user_session(state, headers).await?;
    require_workspace_admin_for_user(state, user_id, workspace_id).await?;
    Ok(user_id)
}

async fn enforce_monitor_write_rate(
    state: &AppState,
    workspace_id: Uuid,
    user_id: Uuid,
) -> ApiResult<()> {
    crate::api::enforce_rate(
        state,
        "monitor_write",
        &format!("{workspace_id}:{user_id}"),
        MONITOR_ADMIN_WRITE_LIMIT_PER_MIN,
        60,
    )
    .await
}

async fn load_sparklines_for_workspace(
    state: &AppState,
    workspace_id: Uuid,
) -> ApiResult<HashMap<String, Vec<f64>>> {
    let rows = sqlx::query(
        "SELECT n.id AS node_id, s.cpu_pct
         FROM monitor_nodes n
         CROSS JOIN LATERAL (
             SELECT recorded_at, cpu_pct
             FROM monitor_samples s
             WHERE s.node_id = n.id AND s.granularity = 'raw'
             ORDER BY s.recorded_at DESC
             LIMIT 12
         ) s
         WHERE n.workspace_id = $1 AND n.deleted_at IS NULL
         ORDER BY n.id, s.recorded_at ASC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;

    let mut map: HashMap<String, Vec<f64>> = HashMap::new();
    for r in rows {
        let nid: String = r.get("node_id");
        let cpu: f64 = r.get("cpu_pct");
        map.entry(nid)
            .or_default()
            .push((cpu * 10.0).round() / 10.0);
    }
    Ok(map)
}

async fn load_sparkline_for_node(state: &AppState, node_id: &str) -> ApiResult<Vec<f64>> {
    let rows = sqlx::query(
        "SELECT cpu_pct FROM (
            SELECT cpu_pct, recorded_at
            FROM monitor_samples
            WHERE node_id = $1 AND granularity = 'raw'
            ORDER BY recorded_at DESC
            LIMIT 12
         ) t
         ORDER BY recorded_at ASC",
    )
    .bind(node_id)
    .fetch_all(&state.db)
    .await?;
    Ok(rows
        .into_iter()
        .map(|r| (r.get::<f64, _>("cpu_pct") * 10.0).round() / 10.0)
        .collect())
}

fn ingest_base_url(state: &AppState) -> String {
    let base = state.public_api_base_url.trim_end_matches('/');
    if base.is_empty() {
        state.app_base_url.trim_end_matches('/').to_string()
    } else {
        base.to_string()
    }
}

async fn load_down_probe_nodes_for_workspace(
    pool: &sqlx::PgPool,
    workspace_id: Uuid,
) -> ApiResult<HashSet<String>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT DISTINCT node_id
         FROM monitor_probes
         WHERE workspace_id = $1 AND status = 'down'",
    )
    .bind(workspace_id)
    .fetch_all(pool)
    .await?;
    Ok(ids.into_iter().collect())
}

async fn node_has_down_probe(pool: &sqlx::PgPool, node_id: &str) -> ApiResult<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM monitor_probes WHERE node_id = $1 AND status = 'down')",
    )
    .bind(node_id)
    .fetch_one(pool)
    .await?)
}

fn validate_rule_threshold(metric_kind: &str, raw_threshold: f64) -> ApiResult<f64> {
    if !raw_threshold.is_finite() {
        return Err(ApiError::bad_request(
            "monitor_rule_threshold_invalid",
            "Alert rule threshold must be a finite number",
        ));
    }
    match metric_kind {
        "cpu" | "ram" | "disk" => {
            if !(0.1..=100.0).contains(&raw_threshold) {
                return Err(ApiError::bad_request(
                    "monitor_rule_threshold_invalid",
                    "Percentage alert threshold must be between 0.1 and 100",
                ));
            }
            Ok(raw_threshold)
        }
        "offline" => {
            if !(1.0..=86_400.0).contains(&raw_threshold) {
                return Err(ApiError::bad_request(
                    "monitor_rule_threshold_invalid",
                    "Offline alert threshold must be between 1 and 86400 seconds",
                ));
            }
            Ok(raw_threshold)
        }
        "probe_down" => {
            if !(1.0..=24.0).contains(&raw_threshold) || raw_threshold.round() > 24.0 {
                return Err(ApiError::bad_request(
                    "monitor_rule_threshold_invalid",
                    "Probe down alert threshold must be between 1 and 24 consecutive failures",
                ));
            }
            Ok(raw_threshold)
        }
        "container_restart" => {
            if !(1.0..=500.0).contains(&raw_threshold) {
                return Err(ApiError::bad_request(
                    "monitor_rule_threshold_invalid",
                    "Container restart alert threshold must be between 1 and 500",
                ));
            }
            Ok(raw_threshold)
        }
        "ssl_expiry" => {
            if !(0.0..=3650.0).contains(&raw_threshold) {
                return Err(ApiError::bad_request(
                    "monitor_rule_threshold_invalid",
                    "SSL expiry threshold days must be between 0 and 3650",
                ));
            }
            Ok(raw_threshold)
        }
        _ => Ok(clamp_nonneg(raw_threshold)),
    }
}

// ---------------------------------------------------------------------------
// 1. Fleet Overview & Node CRUD
// ---------------------------------------------------------------------------

pub async fn get_fleet_overview(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<Json<MonitorFleetOverviewResponse>> {
    let (caller_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    ensure_default_rules(&state.db, workspace_id).await?;

    let rows = sqlx::query(
        "SELECT * FROM monitor_nodes
         WHERE workspace_id = $1 AND deleted_at IS NULL
         ORDER BY created_at DESC",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;

    let mut sparks = load_sparklines_for_workspace(&state, workspace_id).await?;
    let down_probe_nodes = load_down_probe_nodes_for_workspace(&state.db, workspace_id).await?;
    let mut nodes: Vec<MonitorNodeSummaryDto> = rows
        .iter()
        .map(|r| {
            let id: String = r.get("id");
            let sp = sparks.remove(&id).unwrap_or_default();
            let has_down = down_probe_nodes.contains(&id);
            node_summary_from_row_with_probes(r, sp, has_down)
        })
        .collect();
    mask_inaccessible_node_alert_channels(&state.db, caller_id, &mut nodes).await?;

    // Status-first default ordering: offline -> warn -> online -> pending
    nodes.sort_by(|a, b| {
        let rank = |s: &str| match s {
            "offline" => 0,
            "warn" => 1,
            "online" => 2,
            _ => 3,
        };
        rank(&a.status)
            .cmp(&rank(&b.status))
            .then_with(|| {
                b.cpu_pct
                    .partial_cmp(&a.cpu_pct)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| a.name.cmp(&b.name))
    });

    let _ = unmute_expired_incidents_for_workspace(&state.db, workspace_id, Utc::now()).await;

    let active_incident_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM monitor_incidents i
         JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
         WHERE i.workspace_id = $1 AND i.status = 'open'",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;

    let total_count = nodes.len() as u32;
    let mut online_count = 0u32;
    let mut warn_count = 0u32;
    let mut offline_count = 0u32;
    let mut cpu_sum = 0.0f64;
    let mut ram_sum = 0.0f64;
    let mut active_nodes = 0u32;
    let mut max_disk_pct = 0.0f64;
    let mut total_ram_gb = 0.0f64;
    let mut used_ram_gb = 0.0f64;
    let mut total_net_in = 0.0f64;
    let mut total_net_out = 0.0f64;
    let mut total_containers = 0u32;
    let mut lat_sum = 0.0f64;
    let mut lat_cnt = 0u32;

    for n in &nodes {
        total_ram_gb += n.ram_total_gb;
        if n.disk_pct > max_disk_pct {
            max_disk_pct = n.disk_pct;
        }
        match n.status.as_str() {
            "online" => {
                online_count += 1;
                active_nodes += 1;
                cpu_sum += n.cpu_pct;
                ram_sum += n.ram_pct;
                used_ram_gb += n.ram_used_gb;
                total_net_in += n.net_in_mbps;
                total_net_out += n.net_out_mbps;
                total_containers += n.container_count;
                if let Some(lat) = n.latency_ms {
                    lat_sum += lat;
                    lat_cnt += 1;
                }
            }
            "warn" => {
                online_count += 1;
                warn_count += 1;
                active_nodes += 1;
                cpu_sum += n.cpu_pct;
                ram_sum += n.ram_pct;
                used_ram_gb += n.ram_used_gb;
                total_net_in += n.net_in_mbps;
                total_net_out += n.net_out_mbps;
                total_containers += n.container_count;
                if let Some(lat) = n.latency_ms {
                    lat_sum += lat;
                    lat_cnt += 1;
                }
            }
            "offline" => {
                offline_count += 1;
            }
            _ => {}
        }
    }

    let avg_cpu_pct = if active_nodes > 0 {
        (cpu_sum / active_nodes as f64 * 10.0).round() / 10.0
    } else {
        0.0
    };
    let avg_ram_pct = if active_nodes > 0 {
        (ram_sum / active_nodes as f64 * 10.0).round() / 10.0
    } else {
        0.0
    };
    let avg_latency_ms = if lat_cnt > 0 {
        Some((lat_sum / lat_cnt as f64 * 10.0).round() / 10.0)
    } else {
        None
    };

    Ok(Json(MonitorFleetOverviewResponse {
        nodes,
        online_count,
        warn_count,
        offline_count,
        total_count,
        avg_cpu_pct,
        avg_ram_pct,
        max_disk_pct: (max_disk_pct * 10.0).round() / 10.0,
        total_ram_gb: (total_ram_gb * 10.0).round() / 10.0,
        used_ram_gb: (used_ram_gb * 10.0).round() / 10.0,
        total_net_in_mbps: (total_net_in * 10.0).round() / 10.0,
        total_net_out_mbps: (total_net_out * 10.0).round() / 10.0,
        total_containers,
        avg_latency_ms,
        active_incident_count: active_incident_count.max(0) as u32,
        ingest_base_url: ingest_base_url(&state),
        synced_at: Utc::now(),
    }))
}

pub async fn create_node(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<CreateMonitorNodeRequest>,
) -> ApiResult<Json<CreateMonitorNodeResponse>> {
    let user_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;
    ensure_default_rules(&state.db, workspace_id).await?;

    let name = truncate_clean(&req.name, 80);
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "monitor_node_name_required",
            "Server node name is required",
        ));
    }
    let region = truncate_clean(&req.region, 64);
    let group_key = normalize_group_key(&req.group_key);

    let node_id = generate_prefixed_id("node", &name);
    let agent_token = random_token(AGENT_TOKEN_PREFIX, 32);
    let token_hash = sha256_hex(&agent_token);

    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT id FROM workspaces WHERE id = $1 AND suspended_at IS NULL FOR UPDATE")
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let active_nodes: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM monitor_nodes WHERE workspace_id = $1 AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if active_nodes >= MONITOR_MAX_NODES_PER_WORKSPACE {
        return Err(ApiError::conflict(
            "monitor_node_quota_reached",
            format!(
                "Workspace has reached the maximum of {MONITOR_MAX_NODES_PER_WORKSPACE} active monitored nodes"
            ),
        ));
    }

    if let Some(ch_id) = req.alert_channel_id {
        ensure_alert_channel_bindable_in_tx(&mut tx, workspace_id, ch_id, user_id).await?;
    }

    let row = sqlx::query(
        "INSERT INTO monitor_nodes
         (id, workspace_id, name, region, group_key, token_hash, status, alert_channel_id, created_by)
         VALUES ($1, $2, $3, $4, $5, $6, 'pending', $7, $8)
         RETURNING *",
    )
    .bind(&node_id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&region)
    .bind(group_key)
    .bind(&token_hash)
    .bind(req.alert_channel_id)
    .bind(user_id)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let node = node_summary_from_row(&row, Vec::new());
    Ok(Json(CreateMonitorNodeResponse {
        node,
        agent_token,
        ingest_base_url: ingest_base_url(&state),
    }))
}

#[derive(Debug, Deserialize)]
pub struct NodeDetailQuery {
    pub period: Option<String>,
}

pub async fn get_node_detail(
    State(state): St,
    Path(node_id): Path<String>,
    Query(q): Query<NodeDetailQuery>,
    headers: HeaderMap,
) -> ApiResult<Json<MonitorNodeDetailResponse>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let row = sqlx::query("SELECT * FROM monitor_nodes WHERE id = $1 AND deleted_at IS NULL")
        .bind(&node_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
    let workspace_id: Uuid = row.get("workspace_id");
    require_workspace_non_guest_for_user(&state, user_id, workspace_id).await?;

    let period = match q.period.as_deref().unwrap_or("1h") {
        "6h" => "6h",
        "24h" => "24h",
        "7d" => "7d",
        "30d" => "30d",
        _ => "1h",
    };

    let (lookback_secs, bucket_secs, preferred_gran): (i64, f64, &str) = match period {
        "6h" => (6 * 3600, 180.0, "1m"),
        "24h" => (24 * 3600, 720.0, "1m"),
        "7d" => (7 * 86400, 5400.0, "15m"),
        "30d" => (30 * 86400, 21600.0, "15m"),
        _ => (3600, 30.0, "raw"),
    };
    let since = Utc::now() - Duration::seconds(lookback_secs);
    let raw_interval_secs: i32 = row
        .try_get("report_interval_secs")
        .unwrap_or(DEFAULT_REPORT_INTERVAL_SECS);
    let raw_weight_secs = raw_sample_weight_secs(raw_interval_secs);

    let sample_rows = load_node_series_rows(
        &state.db,
        &node_id,
        preferred_gran,
        since,
        bucket_secs,
        raw_weight_secs,
    )
    .await?;

    let series: Vec<MonitorMetricPointDto> = sample_rows
        .into_iter()
        .map(|r| {
            let ts: DateTime<Utc> = r.get("recorded_at");
            let label = match period {
                "7d" | "30d" => ts.format("%m-%d %H:%M").to_string(),
                _ => ts.format("%H:%M").to_string(),
            };
            MonitorMetricPointDto {
                ts,
                label,
                cpu_pct: r.get("cpu_pct"),
                load_1: r.get("load_1"),
                ram_pct: r.get("ram_pct"),
                swap_pct: r.get("swap_pct"),
                net_in_mbps: r.get("net_in_mbps"),
                net_out_mbps: r.get("net_out_mbps"),
                disk_read_mbps: r.get("disk_read_mbps"),
                disk_write_mbps: r.get("disk_write_mbps"),
            }
        })
        .collect();

    let spark_cpu = load_sparkline_for_node(&state, &node_id).await?;

    let partitions: Vec<MonitorDiskPartitionDto> =
        serde_json::from_value(row.get("partitions_json")).unwrap_or_default();
    let mut containers: Vec<MonitorContainerDto> =
        serde_json::from_value(row.get("containers_json")).unwrap_or_default();
    let mut processes: Vec<MonitorProcessDto> =
        serde_json::from_value(row.get("processes_json")).unwrap_or_default();

    let probe_rows = sqlx::query(
        "SELECT id, name, target, probe_kind, latency_ms, uptime_pct, ssl_days_left, status, bars_json
         FROM monitor_probes
         WHERE node_id = $1
         ORDER BY created_at ASC",
    )
    .bind(&node_id)
    .fetch_all(&state.db)
    .await?;

    let probes: Vec<MonitorProbeDto> = probe_rows
        .into_iter()
        .map(|p| MonitorProbeDto {
            id: p.get("id"),
            name: p.get("name"),
            target: p.get("target"),
            probe_kind: p.get("probe_kind"),
            latency_ms: p.get("latency_ms"),
            uptime_pct: p.get("uptime_pct"),
            ssl_days_left: p.get("ssl_days_left"),
            status: p.get("status"),
            bars: serde_json::from_value(p.get("bars_json")).unwrap_or_default(),
        })
        .collect();
    let has_down_probe = probes.iter().any(|p| p.status == "down");
    let mut node = node_summary_from_row_with_probes(&row, spark_cpu, has_down_probe);
    mask_inaccessible_node_alert_channels(&state.db, user_id, std::slice::from_mut(&mut node))
        .await?;
    if node.status == "offline" {
        for c in &mut containers {
            c.status = "unreachable".to_string();
            c.cpu_pct = 0.0;
            c.mem_used_mb = 0.0;
            c.net_in_mbps = 0.0;
            c.net_out_mbps = 0.0;
        }
        processes.clear();
    }

    Ok(Json(MonitorNodeDetailResponse {
        node,
        period: period.to_string(),
        series,
        partitions,
        containers,
        processes,
        probes,
    }))
}

pub async fn update_node(
    State(state): St,
    Path(node_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateMonitorNodeRequest>,
) -> ApiResult<Json<MonitorNodeSummaryDto>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM monitor_nodes WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    // Lock target channel `FOR UPDATE` BEFORE locking `monitor_nodes` to obey global lock order
    // (`workspaces -> memberships -> channels -> monitor_nodes`) and serialize concurrent guest joins.
    if let Some(Some(ch_id)) = req.alert_channel_id {
        ensure_alert_channel_bindable_in_tx(&mut tx, workspace_id, ch_id, user_id).await?;
    }

    let existing = sqlx::query(
        "SELECT * FROM monitor_nodes WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL FOR UPDATE",
    )
    .bind(&node_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let mut name: String = existing.get("name");
    let mut region: String = existing.get("region");
    let mut group_key: String = existing.get("group_key");
    let mut alert_channel_id: Option<Uuid> = existing.get("alert_channel_id");
    let mut muted_until: Option<DateTime<Utc>> = existing.get("muted_until");

    if let Some(n) = req.name {
        let clean = truncate_clean(&n, 80);
        if !clean.is_empty() {
            name = clean;
        }
    }
    if let Some(r) = req.region {
        region = truncate_clean(&r, 64);
    }
    if let Some(g) = req.group_key {
        group_key = normalize_group_key(&g).to_string();
    }
    if let Some(ch_opt) = req.alert_channel_id {
        alert_channel_id = ch_opt;
    }
    if let Some(mins) = req.mute_minutes {
        if mins <= 0 {
            muted_until = None;
        } else {
            let clamped = mins.clamp(1, 24 * 60 * 7);
            muted_until = Some(Utc::now() + Duration::minutes(clamped));
        }
    }

    let row = sqlx::query(
        "UPDATE monitor_nodes
         SET name = $2, region = $3, group_key = $4, alert_channel_id = $5,
             muted_until = $6, updated_at = now()
         WHERE id = $1 AND deleted_at IS NULL
         RETURNING *",
    )
    .bind(&node_id)
    .bind(&name)
    .bind(&region)
    .bind(&group_key)
    .bind(alert_channel_id)
    .bind(muted_until)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let spark = load_sparkline_for_node(&state, &node_id).await?;
    let has_down = node_has_down_probe(&state.db, &node_id).await?;
    let mut node = node_summary_from_row_with_probes(&row, spark, has_down);
    mask_inaccessible_node_alert_channels(&state.db, user_id, std::slice::from_mut(&mut node))
        .await?;
    Ok(Json(node))
}

pub async fn delete_node(
    State(state): St,
    Path(node_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM monitor_nodes WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;

    // Soft delete + scrub token_hash so old agent credentials are instantly revoked.
    let revoked_hash = sha256_hex(&format!("revoked:{node_id}:{}", Uuid::new_v4()));
    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    let res = sqlx::query(
        "UPDATE monitor_nodes
         SET deleted_at = now(), updated_at = now(), token_hash = $2, status = 'offline'
         WHERE id = $1 AND workspace_id = $3 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .bind(&revoked_hash)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }

    sqlx::query(
        "UPDATE monitor_incidents
         SET status = 'resolved', resolved_at = now()
         WHERE node_id = $1 AND status <> 'resolved'",
    )
    .bind(&node_id)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(StatusCode::NO_CONTENT)
}

pub async fn rotate_node_token(
    State(state): St,
    Path(node_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<Json<RotateMonitorNodeTokenResponse>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM monitor_nodes WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;

    let agent_token = random_token(AGENT_TOKEN_PREFIX, 32);
    let token_hash = sha256_hex(&agent_token);
    let res = sqlx::query(
        "UPDATE monitor_nodes
         SET token_hash = $2, updated_at = now()
         WHERE id = $1 AND workspace_id = $3 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .bind(&token_hash)
    .bind(workspace_id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }

    Ok(Json(RotateMonitorNodeTokenResponse {
        node_id,
        agent_token,
        ingest_base_url: ingest_base_url(&state),
    }))
}

// ---------------------------------------------------------------------------
// 2. Network Probes CRUD
// ---------------------------------------------------------------------------

pub async fn create_probe(
    State(state): St,
    Path(node_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<CreateMonitorProbeRequest>,
) -> ApiResult<Json<MonitorProbeDto>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT workspace_id FROM monitor_nodes WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;

    let name = truncate_clean(&req.name, 80);
    let raw_target = truncate_clean(&req.target, 256);
    if name.is_empty() || raw_target.is_empty() {
        return Err(ApiError::bad_request(
            "monitor_probe_invalid",
            "Probe name and target are required",
        ));
    }
    let (kind, target) =
        validate_probe_target(&req.probe_kind, &raw_target, !state.is_deployed_env())?;

    let id = generate_prefixed_id("probe", &name);
    let empty_bars: Vec<u8> = Vec::new();
    let bars_json = serde_json::json!([]);

    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT id FROM workspaces WHERE id = $1 AND suspended_at IS NULL FOR UPDATE")
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;
    sqlx::query(
        "SELECT id FROM monitor_nodes WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL FOR SHARE",
    )
    .bind(&node_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let (ws_probe_count, node_probe_count): (i64, i64) = sqlx::query_as(
        "SELECT COUNT(*)::bigint, COUNT(*) FILTER (WHERE p.node_id = $2)::bigint
         FROM monitor_probes p
         JOIN monitor_nodes n ON n.id = p.node_id AND n.deleted_at IS NULL
         WHERE p.workspace_id = $1",
    )
    .bind(workspace_id)
    .bind(&node_id)
    .fetch_one(&mut *tx)
    .await?;
    if ws_probe_count >= MONITOR_MAX_PROBES_PER_WORKSPACE {
        return Err(ApiError::conflict(
            "monitor_probe_quota_reached",
            format!(
                "Workspace has reached the maximum of {MONITOR_MAX_PROBES_PER_WORKSPACE} network probes"
            ),
        ));
    }
    if node_probe_count >= MONITOR_MAX_PROBES_PER_NODE {
        return Err(ApiError::conflict(
            "monitor_node_probe_quota_reached",
            format!("Node has reached the maximum of {MONITOR_MAX_PROBES_PER_NODE} network probes"),
        ));
    }

    sqlx::query(
        "INSERT INTO monitor_probes
         (id, workspace_id, node_id, name, target, probe_kind, latency_ms, uptime_pct, ssl_days_left, status, bars_json, last_checked_at)
         VALUES ($1, $2, $3, $4, $5, $6, NULL, 0.0, NULL, 'pending', $7, NULL)",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&node_id)
    .bind(&name)
    .bind(&target)
    .bind(kind)
    .bind(&bars_json)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    Ok(Json(MonitorProbeDto {
        id,
        name,
        target,
        probe_kind: kind.to_string(),
        latency_ms: None,
        uptime_pct: 0.0,
        ssl_days_left: None,
        status: "pending".to_string(),
        bars: empty_bars,
    }))
}

pub async fn delete_probe(
    State(state): St,
    Path(probe_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let (workspace_id, node_id): (Uuid, String) =
        sqlx::query_as("SELECT workspace_id, node_id FROM monitor_probes WHERE id = $1")
            .bind(&probe_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;

    sqlx::query("DELETE FROM monitor_probes WHERE id = $1 AND workspace_id = $2")
        .bind(&probe_id)
        .bind(workspace_id)
        .execute(&state.db)
        .await?;

    // Re-evaluate active probe & SSL rules so deleting a broken/expiring probe immediately
    // resolves any incident that no longer has any breaching probe on this node.
    let _ = evaluate_probe_rules_for_node(&state, workspace_id, &node_id).await;
    Ok(StatusCode::NO_CONTENT)
}

// ---------------------------------------------------------------------------
// 3. Alerts, Rules & Incident Triage
// ---------------------------------------------------------------------------

pub async fn list_alerts(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
) -> ApiResult<Json<MonitorAlertsResponse>> {
    let (caller_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    ensure_default_rules(&state.db, workspace_id).await?;
    let _ = unmute_expired_incidents_for_workspace(&state.db, workspace_id, Utc::now()).await;

    // Mask private channel id/name when the calling workspace member is not in that private channel.
    let inc_rows = sqlx::query(
        "SELECT i.*, n.name AS node_name, n.region AS node_region,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE i.channel_id END AS visible_channel_id,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE c.name END AS visible_channel_name,
                u.display_name AS acked_by_name
         FROM monitor_incidents i
         JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
         LEFT JOIN channels c ON c.id = i.channel_id
         LEFT JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
         LEFT JOIN users u ON u.id = i.acked_by
         WHERE i.workspace_id = $1 AND i.status <> 'resolved'
         ORDER BY CASE i.severity WHEN 'crit' THEN 0 WHEN 'warn' THEN 1 ELSE 2 END, i.triggered_at DESC
         LIMIT 100",
    )
    .bind(workspace_id)
    .bind(caller_id)
    .fetch_all(&state.db)
    .await?;

    let incidents: Vec<MonitorIncidentDto> = inc_rows
        .into_iter()
        .map(|r| MonitorIncidentDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            node_id: r.get("node_id"),
            node_name: r.get("node_name"),
            region: r.get("node_region"),
            rule_id: r.get("rule_id"),
            severity: r.get("severity"),
            status: r.get("status"),
            title: r.get("title"),
            detail: r.get("detail"),
            channel_id: r.get("visible_channel_id"),
            channel_name: r.get("visible_channel_name"),
            acked_by: r.get("acked_by"),
            acked_by_name: r.get("acked_by_name"),
            acked_at: r.get("acked_at"),
            muted_until: r.get("muted_until"),
            triggered_at: r.get("triggered_at"),
            resolved_at: r.get("resolved_at"),
        })
        .collect();

    let rule_rows = sqlx::query(
        "SELECT r.*,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE r.channel_id END AS visible_channel_id,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE c.name END AS visible_channel_name,
                COALESCE(c.kind = 'private' AND cm.user_id IS NULL, FALSE) AS channel_redacted
         FROM monitor_alert_rules r
         LEFT JOIN channels c ON c.id = r.channel_id
         LEFT JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
         WHERE r.workspace_id = $1
         ORDER BY r.created_at ASC",
    )
    .bind(workspace_id)
    .bind(caller_id)
    .fetch_all(&state.db)
    .await?;

    let rules: Vec<MonitorAlertRuleDto> = rule_rows
        .into_iter()
        .map(|r| MonitorAlertRuleDto {
            id: r.get("id"),
            workspace_id: r.get("workspace_id"),
            name: r.get("name"),
            metric_kind: r.get("metric_kind"),
            threshold: r.get("threshold"),
            duration_secs: r.get("duration_secs"),
            severity: r.get("severity"),
            channel_id: r.get("visible_channel_id"),
            channel_name: r.get("visible_channel_name"),
            channel_redacted: r.get("channel_redacted"),
            enabled: r.get("enabled"),
            cooldown_secs: r.get("cooldown_secs"),
        })
        .collect();

    Ok(Json(MonitorAlertsResponse { incidents, rules }))
}

pub async fn create_alert_rule(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<CreateMonitorAlertRuleRequest>,
) -> ApiResult<Json<MonitorAlertRuleDto>> {
    let user_id = require_workspace_admin(&state, &headers, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    let name = truncate_clean(&req.name, 80);
    if name.is_empty() {
        return Err(ApiError::bad_request(
            "monitor_rule_name_required",
            "Alert rule name is required",
        ));
    }
    let metric_kind = match req.metric_kind.trim().to_ascii_lowercase().as_str() {
        "offline" | "cpu" | "ram" | "disk" | "container_restart" | "ssl_expiry" | "probe_down" => {
            req.metric_kind.trim().to_ascii_lowercase()
        }
        _ => {
            return Err(ApiError::bad_request(
                "monitor_rule_metric_invalid",
                "Unsupported alert rule metric kind",
            ));
        }
    };
    let severity = match req.severity.trim().to_ascii_lowercase().as_str() {
        "crit" => "crit",
        "info" => "info",
        _ => "warn",
    };
    let threshold = validate_rule_threshold(&metric_kind, req.threshold)?;
    let duration_secs = req.duration_secs.clamp(0, 86400);
    let cooldown_secs = req.cooldown_secs.unwrap_or(900).clamp(0, 86400);
    let enabled = req.enabled.unwrap_or(true);
    let id = generate_prefixed_id("mrule", &metric_kind);

    let mut tx = state.db.begin().await?;
    sqlx::query("SELECT id FROM workspaces WHERE id = $1 AND suspended_at IS NULL FOR UPDATE")
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let rule_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::bigint FROM monitor_alert_rules WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if rule_count >= MONITOR_MAX_ALERT_RULES_PER_WORKSPACE {
        return Err(ApiError::conflict(
            "monitor_rule_quota_reached",
            format!(
                "Workspace has reached the maximum of {MONITOR_MAX_ALERT_RULES_PER_WORKSPACE} alert rules"
            ),
        ));
    }

    if let Some(ch_id) = req.channel_id {
        ensure_alert_channel_bindable_in_tx(&mut tx, workspace_id, ch_id, user_id).await?;
    }

    sqlx::query(
        "INSERT INTO monitor_alert_rules
         (id, workspace_id, name, metric_kind, threshold, duration_secs, severity, channel_id, enabled, cooldown_secs)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
    )
    .bind(&id)
    .bind(workspace_id)
    .bind(&name)
    .bind(&metric_kind)
    .bind(threshold)
    .bind(duration_secs)
    .bind(severity)
    .bind(req.channel_id)
    .bind(enabled)
    .bind(cooldown_secs)
    .execute(&mut *tx)
    .await?;

    let channel_name = if let Some(ch_id) = req.channel_id {
        sqlx::query_scalar::<_, String>("SELECT name FROM channels WHERE id = $1")
            .bind(ch_id)
            .fetch_optional(&mut *tx)
            .await?
    } else {
        None
    };
    tx.commit().await?;

    Ok(Json(MonitorAlertRuleDto {
        id,
        workspace_id,
        name,
        metric_kind,
        threshold,
        duration_secs,
        severity: severity.to_string(),
        channel_id: req.channel_id,
        channel_name,
        channel_redacted: false,
        enabled,
        cooldown_secs,
    }))
}

pub async fn update_alert_rule(
    State(state): St,
    Path(rule_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<UpdateMonitorAlertRuleRequest>,
) -> ApiResult<Json<MonitorAlertRuleDto>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid =
        sqlx::query_scalar("SELECT workspace_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    // Lock target channel `FOR UPDATE` BEFORE locking `monitor_alert_rules` to obey global lock
    // order (`workspaces -> memberships -> channels -> monitor_alert_rules`).
    if let Some(Some(ch_id)) = req.channel_id {
        ensure_alert_channel_bindable_in_tx(&mut tx, workspace_id, ch_id, user_id).await?;
    }

    let existing = sqlx::query(
        "SELECT * FROM monitor_alert_rules WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(&rule_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or(ApiError::NotFound)?;

    let metric_kind: String = existing.get("metric_kind");
    let mut name: String = existing.get("name");
    let mut threshold: f64 = existing.get("threshold");
    let mut duration_secs: i32 = existing.get("duration_secs");
    let mut severity: String = existing.get("severity");
    let mut channel_id: Option<Uuid> = existing.get("channel_id");
    let mut enabled: bool = existing.get("enabled");
    let mut cooldown_secs: i32 = existing.get("cooldown_secs");

    if let Some(n) = req.name {
        let clean = truncate_clean(&n, 80);
        if !clean.is_empty() {
            name = clean;
        }
    }
    if let Some(th) = req.threshold {
        threshold = validate_rule_threshold(&metric_kind, th)?;
    }
    if let Some(dur) = req.duration_secs {
        duration_secs = dur.clamp(0, 86400);
    }
    if let Some(sev) = req.severity {
        severity = match sev.trim().to_ascii_lowercase().as_str() {
            "crit" => "crit".to_string(),
            "info" => "info".to_string(),
            _ => "warn".to_string(),
        };
    }
    if let Some(ch_opt) = req.channel_id {
        channel_id = ch_opt;
    }
    if let Some(en) = req.enabled {
        enabled = en;
    }
    if let Some(cd) = req.cooldown_secs {
        cooldown_secs = cd.clamp(0, 86400);
    }

    let row = sqlx::query(
        "UPDATE monitor_alert_rules
         SET name = $2, threshold = $3, duration_secs = $4, severity = $5,
             channel_id = $6, enabled = $7, cooldown_secs = $8, updated_at = now()
         WHERE id = $1
         RETURNING *",
    )
    .bind(&rule_id)
    .bind(&name)
    .bind(threshold)
    .bind(duration_secs)
    .bind(&severity)
    .bind(channel_id)
    .bind(enabled)
    .bind(cooldown_secs)
    .fetch_one(&mut *tx)
    .await?;

    if !enabled {
        let dedup_key = rule_dedup_key(&rule_id);
        sqlx::query(
            "UPDATE monitor_incidents
             SET status = 'resolved', resolved_at = COALESCE(resolved_at, now())
             WHERE workspace_id = $1
               AND (rule_id = $2 OR dedup_key = $3)
               AND status <> 'resolved'",
        )
        .bind(workspace_id)
        .bind(&rule_id)
        .bind(&dedup_key)
        .execute(&mut *tx)
        .await?;
    }

    let (visible_channel_id, channel_name, channel_redacted) = if let Some(ch_id) = channel_id {
        match sqlx::query_as::<_, (String, bool)>(
            "SELECT c.name,
                    COALESCE(c.kind = 'private' AND cm.user_id IS NULL, FALSE) AS channel_redacted
             FROM channels c
             LEFT JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
             WHERE c.id = $1",
        )
        .bind(ch_id)
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await?
        {
            Some((_, true)) => (None, None, true),
            Some((ch_name, false)) => (Some(ch_id), Some(ch_name), false),
            None => (Some(ch_id), None, false),
        }
    } else {
        (None, None, false)
    };
    tx.commit().await?;

    Ok(Json(MonitorAlertRuleDto {
        id: row.get("id"),
        workspace_id,
        name: row.get("name"),
        metric_kind: row.get("metric_kind"),
        threshold: row.get("threshold"),
        duration_secs: row.get("duration_secs"),
        severity: row.get("severity"),
        channel_id: visible_channel_id,
        channel_name,
        channel_redacted,
        enabled: row.get("enabled"),
        cooldown_secs: row.get("cooldown_secs"),
    }))
}

pub async fn delete_alert_rule(
    State(state): St,
    Path(rule_id): Path<String>,
    headers: HeaderMap,
) -> ApiResult<StatusCode> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid =
        sqlx::query_scalar("SELECT workspace_id FROM monitor_alert_rules WHERE id = $1")
            .bind(&rule_id)
            .fetch_optional(&state.db)
            .await?
            .ok_or(ApiError::NotFound)?;
    require_workspace_admin_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;

    let mut tx = state.db.begin().await?;
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let dedup_key = rule_dedup_key(&rule_id);
    sqlx::query(
        "UPDATE monitor_incidents
         SET status = 'resolved', resolved_at = COALESCE(resolved_at, now())
         WHERE workspace_id = $1
           AND (rule_id = $2 OR dedup_key = $3)
           AND status <> 'resolved'",
    )
    .bind(workspace_id)
    .bind(&rule_id)
    .bind(&dedup_key)
    .execute(&mut *tx)
    .await?;

    sqlx::query("DELETE FROM monitor_alert_rules WHERE id = $1 AND workspace_id = $2")
        .bind(&rule_id)
        .bind(workspace_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn act_on_incident(
    State(state): St,
    Path(incident_id): Path<String>,
    headers: HeaderMap,
    Json(req): Json<MonitorIncidentActionRequest>,
) -> ApiResult<Json<MonitorIncidentDto>> {
    let user_id = authenticate_user_session(&state, &headers).await?;
    let workspace_id: Uuid = sqlx::query_scalar(
        "SELECT i.workspace_id
         FROM monitor_incidents i
         JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
         WHERE i.id = $1",
    )
    .bind(&incident_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;
    require_workspace_non_guest_for_user(&state, user_id, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;

    let action = req.action.trim().to_ascii_lowercase();
    let affected = match action.as_str() {
        "ack" => sqlx::query(
            "UPDATE monitor_incidents i
                 SET status = 'acked', acked_by = $2, acked_at = now(), muted_until = NULL
                 FROM monitor_nodes n
                 WHERE i.id = $1
                   AND n.id = i.node_id
                   AND n.deleted_at IS NULL
                   AND i.status <> 'resolved'",
        )
        .bind(&incident_id)
        .bind(user_id)
        .execute(&state.db)
        .await?
        .rows_affected(),
        "unack" => sqlx::query(
            "UPDATE monitor_incidents i
                 SET status = 'open', acked_by = NULL, acked_at = NULL, muted_until = NULL
                 FROM monitor_nodes n
                 WHERE i.id = $1
                   AND n.id = i.node_id
                   AND n.deleted_at IS NULL
                   AND i.status <> 'resolved'",
        )
        .bind(&incident_id)
        .execute(&state.db)
        .await?
        .rows_affected(),
        "mute" => {
            let mins = req.mute_minutes.unwrap_or(60).clamp(5, 24 * 60 * 7);
            let until = Utc::now() + Duration::minutes(mins);
            sqlx::query(
                "UPDATE monitor_incidents i
                 SET status = 'muted', muted_until = $2
                 FROM monitor_nodes n
                 WHERE i.id = $1
                   AND n.id = i.node_id
                   AND n.deleted_at IS NULL
                   AND i.status <> 'resolved'",
            )
            .bind(&incident_id)
            .bind(until)
            .execute(&state.db)
            .await?
            .rows_affected()
        }
        "unmute" => sqlx::query(
            "UPDATE monitor_incidents i
                 SET status = 'open', acked_by = NULL, acked_at = NULL, muted_until = NULL
                 FROM monitor_nodes n
                 WHERE i.id = $1
                   AND n.id = i.node_id
                   AND n.deleted_at IS NULL
                   AND i.status <> 'resolved'",
        )
        .bind(&incident_id)
        .execute(&state.db)
        .await?
        .rows_affected(),
        "resolve" => sqlx::query(
            "UPDATE monitor_incidents i
                 SET status = 'resolved', resolved_at = COALESCE(i.resolved_at, now())
                 FROM monitor_nodes n
                 WHERE i.id = $1
                   AND n.id = i.node_id
                   AND n.deleted_at IS NULL",
        )
        .bind(&incident_id)
        .execute(&state.db)
        .await?
        .rows_affected(),
        _ => {
            return Err(ApiError::bad_request(
                "invalid_incident_action",
                "Action must be one of ack, unack, mute, unmute, resolve",
            ));
        }
    };

    if affected == 0 {
        let current_status: Option<String> = sqlx::query_scalar(
            "SELECT i.status
             FROM monitor_incidents i
             JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
             WHERE i.id = $1",
        )
        .bind(&incident_id)
        .fetch_optional(&state.db)
        .await?;
        if current_status.as_deref() == Some("resolved") {
            return Err(ApiError::conflict(
                "incident_already_resolved",
                "Resolved incidents cannot be acknowledged, muted, or reopened",
            ));
        }
        return Err(ApiError::NotFound);
    }

    let r = sqlx::query(
        "SELECT i.*, n.name AS node_name, n.region AS node_region,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE i.channel_id END AS visible_channel_id,
                CASE WHEN c.kind = 'private' AND cm.user_id IS NULL THEN NULL ELSE c.name END AS visible_channel_name,
                u.display_name AS acked_by_name
         FROM monitor_incidents i
         JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
         LEFT JOIN channels c ON c.id = i.channel_id
         LEFT JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
         LEFT JOIN users u ON u.id = i.acked_by
         WHERE i.id = $1",
    )
    .bind(&incident_id)
    .bind(user_id)
    .fetch_optional(&state.db)
    .await?
    .ok_or(ApiError::NotFound)?;

    Ok(Json(MonitorIncidentDto {
        id: r.get("id"),
        workspace_id: r.get("workspace_id"),
        node_id: r.get("node_id"),
        node_name: r.get("node_name"),
        region: r.get("node_region"),
        rule_id: r.get("rule_id"),
        severity: r.get("severity"),
        status: r.get("status"),
        title: r.get("title"),
        detail: r.get("detail"),
        channel_id: r.get("visible_channel_id"),
        channel_name: r.get("visible_channel_name"),
        acked_by: r.get("acked_by"),
        acked_by_name: r.get("acked_by_name"),
        acked_at: r.get("acked_at"),
        muted_until: r.get("muted_until"),
        triggered_at: r.get("triggered_at"),
        resolved_at: r.get("resolved_at"),
    }))
}

pub async fn ack_all_incidents(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<BatchAckMonitorIncidentsRequest>,
) -> ApiResult<Json<BatchAckMonitorIncidentsResponse>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    enforce_monitor_write_rate(&state, workspace_id, user_id).await?;
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;
    let _ = unmute_expired_incidents_for_workspace(&state.db, workspace_id, Utc::now()).await;

    let node_filter = req
        .node_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let res = sqlx::query(
        "UPDATE monitor_incidents i
         SET status = 'acked', acked_by = $2, acked_at = now(), muted_until = NULL
         FROM monitor_nodes n
         WHERE i.workspace_id = $1
           AND n.id = i.node_id
           AND n.deleted_at IS NULL
           AND i.status = 'open'
           AND ($3::text IS NULL OR i.node_id = $3)",
    )
    .bind(workspace_id)
    .bind(user_id)
    .bind(node_filter)
    .execute(&state.db)
    .await?;
    let acked_count = res.rows_affected() as u32;

    let open_cnt: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)
         FROM monitor_incidents i
         JOIN monitor_nodes n ON n.id = i.node_id AND n.deleted_at IS NULL
         WHERE i.workspace_id = $1 AND i.status = 'open'",
    )
    .bind(workspace_id)
    .fetch_one(&state.db)
    .await?;

    Ok(Json(BatchAckMonitorIncidentsResponse {
        acked_count,
        active_incident_count: open_cnt.max(0) as u32,
    }))
}

// ---------------------------------------------------------------------------
// 4. Server-Controlled Channel Snapshot / Alert Card (P0-1 Anti-Forgery + Guest Redaction)
// ---------------------------------------------------------------------------

pub async fn share_monitor_card_to_channel(
    State(state): St,
    Path(workspace_id): Path<Uuid>,
    headers: HeaderMap,
    Json(req): Json<ShareMonitorCardRequest>,
) -> ApiResult<Json<MessageDto>> {
    let (user_id, _) = require_workspace_non_guest(&state, &headers, workspace_id).await?;
    crate::api::enforce_message_rate(&state, user_id, req.channel_id).await?;

    // Verify target channel belongs to the same workspace and caller is a member.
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

    let is_en = crate::analytics::api::prefers_english(&headers, req.lang.as_deref());
    let card = if let Some(ref node_id) = req.node_id {
        let row = sqlx::query(
            "SELECT * FROM monitor_nodes
             WHERE id = $1 AND workspace_id = $2 AND deleted_at IS NULL",
        )
        .bind(node_id)
        .bind(workspace_id)
        .fetch_optional(&state.db)
        .await?
        .ok_or(ApiError::NotFound)?;
        let has_down = node_has_down_probe(&state.db, node_id).await?;
        let summary_dto = node_summary_from_row_with_probes(&row, Vec::new(), has_down);
        let sev = match summary_dto.status.as_str() {
            "offline" => "crit",
            "warn" => "warn",
            "pending" => "info",
            _ => "ok",
        };
        let card_kind = match req.card_kind.as_deref() {
            Some("alert") => "alert",
            _ => "snapshot",
        };
        let (title, badge, summary) = if is_en {
            (
                format!(
                    "{} · {}",
                    summary_dto.name,
                    group_label_for(&summary_dto.group_key)
                ),
                Some(summary_dto.status.to_uppercase()),
                format!(
                    "CPU {:.0}% · RAM {:.0}% ({:.1}/{:.0} GB) · Disk {:.0}% · Net ↓{:.0}/↑{:.0} Mbps · {} {}",
                    summary_dto.cpu_pct,
                    summary_dto.ram_pct,
                    summary_dto.ram_used_gb,
                    summary_dto.ram_total_gb,
                    summary_dto.disk_pct,
                    summary_dto.net_in_mbps,
                    summary_dto.net_out_mbps,
                    summary_dto.container_count,
                    if summary_dto.container_count == 1 {
                        "container"
                    } else {
                        "containers"
                    },
                ),
            )
        } else {
            let group_zh = match summary_dto.group_key.as_str() {
                "prod" => "生产组",
                "db" => "数据库组",
                "edge" => "边缘组",
                _ => "其他分组",
            };
            let status_zh = match summary_dto.status.as_str() {
                "offline" => "已离线",
                "warn" => "负载偏高",
                "pending" => "等待上报",
                _ => "运行正常",
            };
            (
                format!("{} · {}", summary_dto.name, group_zh),
                Some(status_zh.to_string()),
                format!(
                    "CPU {:.0}% · 内存 {:.0}% ({:.1}/{:.0} GB) · 磁盘 {:.0}% · 网络 ↓{:.0}/↑{:.0} Mbps · {} 个容器",
                    summary_dto.cpu_pct,
                    summary_dto.ram_pct,
                    summary_dto.ram_used_gb,
                    summary_dto.ram_total_gb,
                    summary_dto.disk_pct,
                    summary_dto.net_in_mbps,
                    summary_dto.net_out_mbps,
                    summary_dto.container_count,
                ),
            )
        };
        MonitorCardDto {
            redacted: false,
            node_id: Some(summary_dto.id.clone()),
            node_name: Some(summary_dto.name.clone()),
            region: (!summary_dto.region.is_empty()).then_some(summary_dto.region.clone()),
            card_kind: card_kind.to_string(),
            severity: sev.to_string(),
            title,
            badge,
            summary,
            cpu_pct: Some(summary_dto.cpu_pct),
            ram_pct: Some(summary_dto.ram_pct),
            disk_pct: Some(summary_dto.disk_pct),
            net_in_mbps: Some(summary_dto.net_in_mbps),
            online_count: None,
            warn_count: None,
            offline_count: None,
            total_count: None,
            group_key: Some(summary_dto.group_key.clone()),
            container_count: Some(summary_dto.container_count),
            incident_id: None,
            target_tab: Some("node".to_string()),
            generated_at: Some(Utc::now()),
        }
    } else {
        let rows = sqlx::query(
            "SELECT * FROM monitor_nodes WHERE workspace_id = $1 AND deleted_at IS NULL",
        )
        .bind(workspace_id)
        .fetch_all(&state.db)
        .await?;
        let down_probe_nodes = load_down_probe_nodes_for_workspace(&state.db, workspace_id).await?;
        let nodes: Vec<MonitorNodeSummaryDto> = rows
            .iter()
            .map(|r| {
                let id: String = r.get("id");
                node_summary_from_row_with_probes(r, Vec::new(), down_probe_nodes.contains(&id))
            })
            .collect();
        let total = nodes.len();
        let online = nodes
            .iter()
            .filter(|n| n.status != "offline" && n.status != "pending")
            .count();
        let offline = nodes.iter().filter(|n| n.status == "offline").count();
        let warn = nodes.iter().filter(|n| n.status == "warn").count();
        let all_pending = total > 0 && online == 0 && offline == 0;
        let sev = if offline > 0 {
            "crit"
        } else if warn > 0 {
            "warn"
        } else if all_pending {
            "info"
        } else {
            "ok"
        };
        let (title, badge, summary) = if is_en {
            let server_word = if total == 1 { "server" } else { "servers" };
            (
                format!("Beacon Fleet Status ({online}/{total} online)"),
                Some(if offline > 0 {
                    format!("{offline} OFFLINE")
                } else if warn > 0 {
                    format!("{warn} WARN")
                } else if all_pending {
                    "PENDING".to_string()
                } else {
                    "HEALTHY".to_string()
                }),
                format!(
                    "{online} online · {warn} elevated load · {offline} offline across {total} monitored {server_word}"
                ),
            )
        } else {
            (
                format!("Beacon 节点概览（{online}/{total} 在线）"),
                Some(if offline > 0 {
                    format!("{offline} 台离线")
                } else if warn > 0 {
                    format!("{warn} 台高负载")
                } else if all_pending {
                    "等待上报".to_string()
                } else {
                    "运行正常".to_string()
                }),
                format!(
                    "在线 {online} · 高负载 {warn} · 离线 {offline}（共监控 {total} 台服务器）"
                ),
            )
        };
        MonitorCardDto {
            redacted: false,
            node_id: None,
            node_name: None,
            region: None,
            card_kind: "fleet_summary".to_string(),
            severity: sev.to_string(),
            title,
            badge,
            summary,
            cpu_pct: None,
            ram_pct: None,
            disk_pct: None,
            net_in_mbps: None,
            online_count: Some(online.min(u32::MAX as usize) as u32),
            warn_count: Some(warn.min(u32::MAX as usize) as u32),
            offline_count: Some(offline.min(u32::MAX as usize) as u32),
            total_count: Some(total.min(u32::MAX as usize) as u32),
            group_key: None,
            container_count: None,
            incident_id: None,
            target_tab: Some("fleet".to_string()),
            generated_at: Some(Utc::now()),
        }
    };

    let note_text = req
        .note
        .as_deref()
        .map(|s| truncate_clean(s, 500))
        .unwrap_or_default();
    let mut body = normalize_body_full_with_limits_and_card(
        &note_text,
        &[],
        None,
        true,
        crate::models::DEFAULT_MAX_MESSAGE_CHARS,
        10,
    )?;
    attach_monitor_card(&mut body, &card);

    let created = crate::messages::create_message_detailed(
        &state.db,
        req.channel_id,
        user_id,
        Uuid::new_v4(),
        body,
        None,
    )
    .await?;

    // WS projection automatically redacts `monitor_card` for external Guests (P0-1).
    crate::api::broadcast_server_message(&state, &created).await;
    Ok(Json(created.message))
}

// ---------------------------------------------------------------------------
// 5. Outbound Agent Telemetry Ingest (Zero Inbound Ports!)
// ---------------------------------------------------------------------------

pub async fn ingest_agent_telemetry(
    State(state): St,
    headers: HeaderMap,
    connect_info: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(req): Json<MonitorAgentIngestRequest>,
) -> ApiResult<Json<MonitorAgentIngestResponse>> {
    let client_ip = crate::audit::client_ip(&headers)
        .or_else(|| connect_info.map(|Extension(ConnectInfo(addr))| addr.ip().to_string()))
        .unwrap_or_else(|| "unknown".to_string());
    let ip_key = format!("ip:{client_ip}");
    crate::api::enforce_rate(
        &state,
        "monitor_ingest_ip",
        &ip_key,
        MONITOR_INGEST_IP_LIMIT_PER_MIN,
        60,
    )
    .await?;

    let raw_token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|s| {
            s.strip_prefix("Bearer ")
                .or_else(|| s.strip_prefix("bearer "))
        })
        .or_else(|| headers.get("x-beacon-token").and_then(|v| v.to_str().ok()))
        .map(str::trim)
        .filter(|s| s.starts_with(AGENT_TOKEN_PREFIX));
    let Some(raw_token) = raw_token else {
        crate::api::enforce_rate(
            &state,
            "monitor_ingest_auth_fail",
            &ip_key,
            MONITOR_INGEST_AUTH_FAIL_IP_LIMIT_PER_MIN,
            60,
        )
        .await?;
        return Err(ApiError::Unauthorized);
    };

    let thash = sha256_hex(raw_token);
    let auth_row: Option<(String, Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
        "SELECT n.id, n.workspace_id, w.suspended_at
         FROM monitor_nodes n
         JOIN workspaces w ON w.id = n.workspace_id
         WHERE n.token_hash = $1 AND n.deleted_at IS NULL",
    )
    .bind(&thash)
    .fetch_optional(&state.db)
    .await?;
    let Some((node_id, workspace_id, suspended_at)) = auth_row else {
        crate::api::enforce_rate(
            &state,
            "monitor_ingest_auth_fail",
            &ip_key,
            MONITOR_INGEST_AUTH_FAIL_IP_LIMIT_PER_MIN,
            60,
        )
        .await?;
        return Err(ApiError::Unauthorized);
    };

    crate::api::enforce_rate(
        &state,
        "monitor_ingest_node",
        &node_id,
        MONITOR_INGEST_NODE_LIMIT_PER_MIN,
        60,
    )
    .await?;

    if suspended_at.is_some() {
        return Err(ApiError::forbidden(
            "workspace_suspended",
            "Workspace is suspended",
        ));
    }
    crate::billing::ensure_workspace_writable(&state.db, workspace_id).await?;

    let cpu_pct = clamp_pct(req.cpu_pct);
    let ram_pct = clamp_pct(req.ram_pct);
    let ram_used_gb = clamp_nonneg(req.ram_used_gb);
    let swap_pct = clamp_pct(req.swap_pct);
    let raw_disk_pct = clamp_pct(req.disk_pct);
    let raw_disk_used_gb = clamp_nonneg(req.disk_used_gb);
    let raw_disk_total_gb = req.disk_total_gb.map(clamp_nonneg);
    let net_in_mbps = clamp_nonneg(req.net_in_mbps);
    let net_out_mbps = clamp_nonneg(req.net_out_mbps);
    let disk_read_mbps = clamp_nonneg(req.disk_read_mbps);
    let disk_write_mbps = clamp_nonneg(req.disk_write_mbps);
    let load_1 = clamp_nonneg(req.load_1);
    let load_5 = clamp_nonneg(req.load_5);
    let load_15 = clamp_nonneg(req.load_15);
    let temp_c = req
        .temp_c
        .filter(|t| t.is_finite() && *t > -50.0 && *t < 150.0);
    let latency_ms = req
        .latency_ms
        .filter(|l| l.is_finite() && *l >= 0.0 && *l < 60_000.0);
    let uptime_secs_i64 = req.uptime_secs.min(i64::MAX as u64) as i64;
    let vcpu_count_i32 = req.vcpu_count.map(|v| v.min(i32::MAX as u32) as i32);

    let partitions: Vec<MonitorDiskPartitionDto> = req
        .partitions
        .into_iter()
        .take(24)
        .map(|p| MonitorDiskPartitionDto {
            mount: truncate_clean(&p.mount, 256),
            fs: truncate_clean(&p.fs, 64),
            used_gb: clamp_nonneg(p.used_gb),
            total_gb: clamp_nonneg(p.total_gb),
            pct: clamp_pct(p.pct),
        })
        .collect();
    let has_disk_sample = !partitions.is_empty()
        || raw_disk_total_gb.is_some_and(|t| t > 0.0)
        || raw_disk_pct > 0.0
        || raw_disk_used_gb > 0.0;

    let containers: Vec<MonitorContainerDto> = req
        .containers
        .into_iter()
        .take(64)
        .map(|c| MonitorContainerDto {
            container_id: truncate_clean(&c.container_id, 64),
            name: truncate_clean(&c.name, 128),
            image: truncate_clean(&c.image, 256),
            status: truncate_clean(&c.status, 32),
            cpu_pct: clamp_nonneg(c.cpu_pct).min(100_000.0),
            mem_used_mb: clamp_nonneg(c.mem_used_mb),
            mem_limit_mb: clamp_nonneg(c.mem_limit_mb),
            net_in_mbps: clamp_nonneg(c.net_in_mbps),
            net_out_mbps: clamp_nonneg(c.net_out_mbps),
            uptime_text: truncate_clean(&c.uptime_text, 64),
            restart_count: c.restart_count,
        })
        .collect();
    let processes: Vec<MonitorProcessDto> = req
        .processes
        .into_iter()
        .take(25)
        .map(|p| MonitorProcessDto {
            pid: p.pid,
            user: truncate_clean(&p.user, 64),
            command: truncate_clean(&p.command, 256),
            cpu_pct: clamp_nonneg(p.cpu_pct).min(100_000.0),
            mem_pct: clamp_pct(p.mem_pct),
            rss_mb: clamp_nonneg(p.rss_mb),
            state: truncate_clean(&p.state, 16),
        })
        .collect();
    let container_count = containers.len() as i32;

    let ctrs_json = serde_json::to_value(&containers).unwrap_or_else(|_| serde_json::json!([]));
    let procs_json = serde_json::to_value(&processes).unwrap_or_else(|_| serde_json::json!([]));
    let os_name = req
        .os_name
        .as_deref()
        .map(|s| truncate_clean(s, 80))
        .filter(|s| !s.is_empty());
    let ip_addr = req
        .ip_addr
        .as_deref()
        .map(|s| truncate_clean(s, 64))
        .filter(|s| !s.is_empty());
    let cpu_model = req
        .cpu_model
        .as_deref()
        .map(|s| truncate_clean(s, 96))
        .filter(|s| !s.is_empty());
    let agent_ver = truncate_clean(&req.agent_version, 32);

    // Serialize concurrent ingests & concurrent node soft-deletion/token-rotation inside a
    // transaction obeying global lock order (`workspaces -> monitor_nodes`).
    let mut tx = state.db.begin().await?;
    let ws_suspended: Option<Option<DateTime<Utc>>> =
        sqlx::query_scalar("SELECT suspended_at FROM workspaces WHERE id = $1 FOR SHARE")
            .bind(workspace_id)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(ws_susp) = ws_suspended else {
        return Err(ApiError::Unauthorized);
    };
    if ws_susp.is_some() {
        return Err(ApiError::forbidden(
            "workspace_suspended",
            "Workspace is suspended",
        ));
    }
    crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id).await?;

    let locked_node = sqlx::query(
        "SELECT name, region, alert_channel_id, muted_until, report_interval_secs,
                disk_pct, disk_used_gb, disk_total_gb, partitions_json,
                containers_json, container_events_json
         FROM monitor_nodes
         WHERE id = $1 AND workspace_id = $2 AND token_hash = $3 AND deleted_at IS NULL
         FOR NO KEY UPDATE",
    )
    .bind(&node_id)
    .bind(workspace_id)
    .bind(&thash)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(node_row) = locked_node else {
        return Err(ApiError::Unauthorized);
    };

    let node_name: String = node_row.get("name");
    let region: String = node_row.get("region");
    let node_alert_channel: Option<Uuid> = node_row.get("alert_channel_id");
    let node_muted_until: Option<DateTime<Utc>> = node_row.get("muted_until");
    let existing_interval: i32 = node_row
        .try_get("report_interval_secs")
        .unwrap_or(DEFAULT_REPORT_INTERVAL_SECS);
    let prev_disk_pct: f64 = node_row.get("disk_pct");
    let prev_disk_used_gb: f64 = node_row.get("disk_used_gb");
    let prev_disk_total_gb: f64 = node_row.get("disk_total_gb");
    let prev_parts_json: serde_json::Value = node_row.get("partitions_json");
    let prev_containers: Vec<MonitorContainerDto> =
        serde_json::from_value(node_row.get("containers_json")).unwrap_or_default();
    let mut container_events: Vec<DateTime<Utc>> =
        serde_json::from_value(node_row.get("container_events_json")).unwrap_or_default();

    let effective_interval = req
        .report_interval_secs
        .map(|v| clamp_report_interval(v.min(i32::MAX as u32) as i32))
        .unwrap_or_else(|| clamp_report_interval(existing_interval));

    // Preserve previous disk telemetry if `df` timed out on the agent (`!has_disk_sample`)
    // so transient NFS/IO stalls never wipe node disk capacity to 0 GB or falsely resolve alerts.
    let (disk_pct, disk_used_gb, disk_total_gb_opt, parts_json) = if has_disk_sample {
        (
            raw_disk_pct,
            raw_disk_used_gb,
            raw_disk_total_gb.filter(|&t| t > 0.0),
            serde_json::to_value(&partitions).unwrap_or_else(|_| serde_json::json!([])),
        )
    } else {
        (
            prev_disk_pct,
            prev_disk_used_gb,
            Some(prev_disk_total_gb),
            prev_parts_json,
        )
    };

    let now = Utc::now();
    let has_down_probe: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM monitor_probes WHERE node_id = $1 AND status = 'down')",
    )
    .bind(&node_id)
    .fetch_one(&mut *tx)
    .await?;
    let status = compute_live_status_with_probes(
        "online",
        Some(now),
        effective_interval,
        cpu_pct,
        ram_pct,
        disk_pct,
        has_down_probe,
    );

    // Detect container restarts / OOM / abnormal exits compared to previous snapshot (M3).
    record_container_restart_events(&prev_containers, &containers, &mut container_events, now);
    let ctr_events_json =
        serde_json::to_value(&container_events).unwrap_or_else(|_| serde_json::json!([]));

    let updated_rows = sqlx::query(
        "UPDATE monitor_nodes
         SET status = $2,
             cpu_pct = $3, ram_pct = $4, ram_used_gb = $5, swap_pct = $6,
             disk_pct = $7, disk_used_gb = $8,
             net_in_mbps = $9, net_out_mbps = $10,
             disk_read_mbps = $11, disk_write_mbps = $12,
             load_1 = $13, load_5 = $14, load_15 = $15,
             temp_c = $16, uptime_secs = $17, latency_ms = $18,
             container_count = $19,
             agent_version = CASE WHEN $20 <> '' THEN $20 ELSE agent_version END,
             os_name = COALESCE($21, os_name),
             ip_addr = COALESCE($22, ip_addr),
             cpu_model = COALESCE($23, cpu_model),
             vcpu_count = COALESCE($24, vcpu_count),
             ram_total_gb = COALESCE($25, ram_total_gb),
             disk_total_gb = COALESCE($26, disk_total_gb),
             partitions_json = $27,
             containers_json = $28,
             processes_json = $29,
             last_seen_at = $30,
             updated_at = $30,
             report_interval_secs = $31,
             container_events_json = $32
         WHERE id = $1 AND deleted_at IS NULL",
    )
    .bind(&node_id)
    .bind(&status)
    .bind(cpu_pct)
    .bind(ram_pct)
    .bind(ram_used_gb)
    .bind(swap_pct)
    .bind(disk_pct)
    .bind(disk_used_gb)
    .bind(net_in_mbps)
    .bind(net_out_mbps)
    .bind(disk_read_mbps)
    .bind(disk_write_mbps)
    .bind(load_1)
    .bind(load_5)
    .bind(load_15)
    .bind(temp_c)
    .bind(uptime_secs_i64)
    .bind(latency_ms)
    .bind(container_count)
    .bind(&agent_ver)
    .bind(os_name)
    .bind(ip_addr)
    .bind(cpu_model)
    .bind(vcpu_count_i32.filter(|&v| v > 0))
    .bind(req.ram_total_gb.map(clamp_nonneg).filter(|&v| v > 0.0))
    .bind(disk_total_gb_opt)
    .bind(&parts_json)
    .bind(&ctrs_json)
    .bind(&procs_json)
    .bind(now)
    .bind(effective_interval)
    .bind(&ctr_events_json)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if updated_rows == 0 {
        return Err(ApiError::Unauthorized);
    }

    // Append raw sample point
    sqlx::query(
        "INSERT INTO monitor_samples
         (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
          disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
         VALUES ($1, $2, 'raw', $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)",
    )
    .bind(&node_id)
    .bind(workspace_id)
    .bind(now)
    .bind(cpu_pct)
    .bind(load_1)
    .bind(ram_pct)
    .bind(swap_pct)
    .bind(disk_pct)
    .bind(net_in_mbps)
    .bind(net_out_mbps)
    .bind(disk_read_mbps)
    .bind(disk_write_mbps)
    .execute(&mut *tx)
    .await?;

    // Auto-resolve any open offline incidents (legacy, per-rule, or orphaned after rule deletion) on heartbeat recovery.
    sqlx::query(
        "UPDATE monitor_incidents
         SET status = 'resolved', resolved_at = $2
         WHERE node_id = $1
           AND status <> 'resolved'
           AND (
               dedup_key = 'offline'
               OR id LIKE 'inc-offline-%'
               OR rule_id IN (
                   SELECT id FROM monitor_alert_rules
                   WHERE workspace_id = $3 AND metric_kind = 'offline'
               )
           )",
    )
    .bind(&node_id)
    .bind(now)
    .bind(workspace_id)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    // Evaluate enabled threshold & container restart rules.
    // Even while muted, still evaluate auto-resolution for already-open incidents whose
    // underlying metric has recovered, while suppressing new incident triggers.
    let is_node_muted = node_muted_until.is_some_and(|m| m > now);
    evaluate_threshold_rules(
        &state,
        workspace_id,
        &node_id,
        &node_name,
        &region,
        node_alert_channel,
        is_node_muted,
        cpu_pct,
        ram_pct,
        disk_pct,
        has_disk_sample,
        net_in_mbps,
        effective_interval,
        &containers,
        &container_events,
        now,
    )
    .await;

    Ok(Json(MonitorAgentIngestResponse {
        ok: true,
        node_id,
        server_time: now,
        next_interval_secs: effective_interval as u32,
    }))
}

fn is_container_unhealthy(status: &str) -> bool {
    matches!(
        status.trim().to_ascii_lowercase().as_str(),
        "restarting" | "exited" | "oomkilled" | "dead"
    )
}

fn record_container_restart_events(
    prev: &[MonitorContainerDto],
    curr: &[MonitorContainerDto],
    events: &mut Vec<DateTime<Utc>>,
    now: DateTime<Utc>,
) {
    let mut prev_by_name: HashMap<&str, &MonitorContainerDto> = HashMap::new();
    for c in prev {
        if !c.name.is_empty() {
            prev_by_name.insert(c.name.as_str(), c);
        }
    }
    for c in curr {
        let unhealthy_now = is_container_unhealthy(&c.status);
        if let Some(old) = prev_by_name.get(c.name.as_str()) {
            let id_changed = !old.container_id.is_empty()
                && !c.container_id.is_empty()
                && old.container_id != c.container_id;
            let restart_delta = c.restart_count.saturating_sub(old.restart_count).min(20);
            let became_unhealthy = unhealthy_now && !is_container_unhealthy(&old.status);
            let restarted_again = c.status.eq_ignore_ascii_case("restarting")
                && old.status.eq_ignore_ascii_case("restarting")
                && events.last().is_none_or(|t| (now - *t).num_seconds() >= 30);
            if restart_delta > 0 {
                for _ in 0..restart_delta {
                    events.push(now);
                }
            } else if id_changed || became_unhealthy || restarted_again {
                events.push(now);
            }
        } else if unhealthy_now {
            events.push(now);
        }
    }
    let cutoff = now - Duration::hours(24);
    events.retain(|t| *t >= cutoff);
    if events.len() > 500 {
        let excess = events.len() - 500;
        events.drain(0..excess);
    }
}

/// Checks whether a gauge metric (`cpu`, `ram`, `disk`) has continuously remained `>= threshold`
/// across a gap-free sample run spanning at least `duration_secs` ending at `now`.
async fn is_metric_sustained(
    pool: &sqlx::PgPool,
    node_id: &str,
    metric_kind: &str,
    threshold: f64,
    duration_secs: i32,
    max_gap_secs: i64,
    now: DateTime<Utc>,
) -> bool {
    if duration_secs <= 0 {
        return true;
    }
    let col = match metric_kind {
        "cpu" => "cpu_pct",
        "ram" => "ram_pct",
        "disk" => "disk_pct",
        _ => return false,
    };
    let lookback_secs = i64::from(duration_secs) + max_gap_secs.max(60) + 60;
    let since = now - Duration::seconds(lookback_secs);

    let sql = format!(
        "WITH recent AS (
             SELECT recorded_at,
                    {col} AS val,
                    LAG(recorded_at) OVER (ORDER BY recorded_at ASC) AS prev_at
             FROM monitor_samples
             WHERE node_id = $1
               AND granularity = 'raw'
               AND recorded_at >= $2
               AND recorded_at <= $3
         ),
         breakers AS (
             SELECT MAX(
                 CASE
                     WHEN val < $4 THEN recorded_at
                     WHEN prev_at IS NOT NULL
                          AND EXTRACT(EPOCH FROM (recorded_at - prev_at)) > $5 THEN prev_at
                     ELSE NULL
                 END
             ) AS last_break
             FROM recent
         )
         SELECT MIN(r.recorded_at) AS breach_since, COUNT(*)::bigint AS sample_count
         FROM recent r
         CROSS JOIN breakers b
         WHERE r.val >= $4
           AND (b.last_break IS NULL OR r.recorded_at > b.last_break)"
    );

    let Ok(row) = sqlx::query(sqlx::AssertSqlSafe(sql))
        .bind(node_id)
        .bind(since)
        .bind(now)
        .bind(threshold)
        .bind(max_gap_secs as f64)
        .fetch_one(pool)
        .await
    else {
        return false;
    };

    let breach_since: Option<DateTime<Utc>> = row.get("breach_since");
    let sample_count: i64 = row.get("sample_count");
    let Some(since_ts) = breach_since else {
        return false;
    };
    sample_count >= 2 && (now - since_ts).num_seconds() >= i64::from(duration_secs)
}

fn raw_sample_weight_secs(raw_interval_secs: i32) -> f64 {
    f64::from(clamp_report_interval(raw_interval_secs.max(1)))
}

fn series_combined_cte(preferred_gran: &str) -> &'static str {
    match preferred_gran {
        "1m" => {
            "WITH m1 AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        60.0::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = '1m' AND recorded_at >= $2
             ),
             raw_tail AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        $3::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = 'raw' AND recorded_at >= $2
                   AND recorded_at >= COALESCE((SELECT MAX(recorded_at) + interval '1 minute' FROM m1), '-infinity'::timestamptz)
             ),
             src AS (
                 SELECT * FROM m1
                 UNION ALL
                 SELECT * FROM raw_tail
             )"
        }
        "15m" => {
            "WITH m15 AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        900.0::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = '15m' AND recorded_at >= $2
             ),
             m1_tail AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        60.0::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = '1m' AND recorded_at >= $2
                   AND recorded_at >= COALESCE((SELECT MAX(recorded_at) + interval '15 minutes' FROM m15), '-infinity'::timestamptz)
             ),
             raw_tail AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        $3::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = 'raw' AND recorded_at >= $2
                   AND recorded_at >= GREATEST(
                       COALESCE((SELECT MAX(recorded_at) + interval '15 minutes' FROM m15), '-infinity'::timestamptz),
                       COALESCE((SELECT MAX(recorded_at) + interval '1 minute' FROM m1_tail), '-infinity'::timestamptz)
                   )
             ),
             src AS (
                 SELECT * FROM m15
                 UNION ALL
                 SELECT * FROM m1_tail
                 UNION ALL
                 SELECT * FROM raw_tail
             )"
        }
        _ => {
            "WITH src AS (
                 SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                        net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps,
                        $3::double precision AS w
                 FROM monitor_samples
                 WHERE node_id = $1 AND granularity = 'raw' AND recorded_at >= $2
             )"
        }
    }
}

async fn load_node_series_rows(
    pool: &sqlx::PgPool,
    node_id: &str,
    preferred_gran: &str,
    since: DateTime<Utc>,
    bucket_secs: f64,
    raw_weight_secs: f64,
) -> ApiResult<Vec<sqlx::postgres::PgRow>> {
    // Combine rolled-up data with fresher finer-granularity tail points so charts never lose
    // recent minutes while waiting for background rollups, and return <= 120 points spanning
    // the full requested period right up to the latest sample (H6).
    // Weight each point by the wall-clock seconds it represents (`60.0` for `1m`, `900.0` for
    // `15m`, and `raw_weight_secs` for `raw`) so custom agent intervals weight accurately.
    let combined_cte = series_combined_cte(preferred_gran);

    let count_sql = format!("{combined_cte} SELECT COUNT(*)::bigint FROM src");
    let total_rows: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(count_sql))
        .bind(node_id)
        .bind(since)
        .bind(raw_weight_secs)
        .fetch_one(pool)
        .await?;

    if total_rows <= 120 {
        let direct_sql = format!(
            "{combined_cte}
             SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                    net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps
             FROM src
             ORDER BY recorded_at ASC"
        );
        return Ok(sqlx::query(sqlx::AssertSqlSafe(direct_sql))
            .bind(node_id)
            .bind(since)
            .bind(raw_weight_secs)
            .fetch_all(pool)
            .await?);
    }

    let bucketed_sql = format!(
        "{combined_cte},
         bucketed AS (
             SELECT MAX(recorded_at) AS recorded_at,
                    SUM(cpu_pct * w) / NULLIF(SUM(w), 0) AS cpu_pct,
                    SUM(load_1 * w) / NULLIF(SUM(w), 0) AS load_1,
                    SUM(ram_pct * w) / NULLIF(SUM(w), 0) AS ram_pct,
                    SUM(swap_pct * w) / NULLIF(SUM(w), 0) AS swap_pct,
                    SUM(net_in_mbps * w) / NULLIF(SUM(w), 0) AS net_in_mbps,
                    SUM(net_out_mbps * w) / NULLIF(SUM(w), 0) AS net_out_mbps,
                    SUM(disk_read_mbps * w) / NULLIF(SUM(w), 0) AS disk_read_mbps,
                    SUM(disk_write_mbps * w) / NULLIF(SUM(w), 0) AS disk_write_mbps,
                    to_timestamp(floor(extract(epoch FROM recorded_at) / $4) * $4) AS bucket_ts
             FROM src
             GROUP BY bucket_ts
             ORDER BY bucket_ts DESC
             LIMIT 120
         )
         SELECT recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
                net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps
         FROM bucketed
         ORDER BY recorded_at ASC"
    );
    Ok(sqlx::query(sqlx::AssertSqlSafe(bucketed_sql))
        .bind(node_id)
        .bind(since)
        .bind(raw_weight_secs)
        .bind(bucket_secs.max(1.0))
        .fetch_all(pool)
        .await?)
}

#[allow(clippy::too_many_arguments)]
async fn evaluate_threshold_rules(
    state: &AppState,
    workspace_id: Uuid,
    node_id: &str,
    node_name: &str,
    region: &str,
    node_alert_channel: Option<Uuid>,
    is_node_muted: bool,
    cpu_pct: f64,
    ram_pct: f64,
    disk_pct: f64,
    has_disk_sample: bool,
    net_in_mbps: f64,
    report_interval_secs: i32,
    containers: &[MonitorContainerDto],
    container_events: &[DateTime<Utc>],
    now: DateTime<Utc>,
) {
    let Ok(rules) = sqlx::query(
        "SELECT id, name, metric_kind, threshold, duration_secs, severity, channel_id, cooldown_secs
         FROM monitor_alert_rules
         WHERE workspace_id = $1
           AND enabled = TRUE
           AND metric_kind IN ('cpu', 'ram', 'disk', 'container_restart')",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await
    else {
        return;
    };

    let max_gap_secs = effective_offline_grace_secs(report_interval_secs);

    for rule in rules {
        let rule_id: String = rule.get("id");
        let kind: String = rule.get("metric_kind");
        let threshold: f64 = rule.get("threshold");
        let duration_secs: i32 = rule.get("duration_secs");
        let severity: String = rule.get("severity");
        let rule_ch: Option<Uuid> = rule.get("channel_id");
        let cooldown_secs: i32 = rule.get("cooldown_secs");
        let target_ch = rule_ch.or(node_alert_channel);
        let dedup_key = rule_dedup_key(&rule_id);

        if kind == "container_restart" {
            let window_secs = i64::from(duration_secs.max(60));
            let window_start = now - Duration::seconds(window_secs);
            let events_in_window = container_events
                .iter()
                .filter(|ts| **ts >= window_start)
                .count();
            let unhealthy_names: Vec<&str> = containers
                .iter()
                .filter(|c| is_container_unhealthy(&c.status))
                .map(|c| c.name.as_str())
                .collect();
            let observed = events_in_window.max(unhealthy_names.len()) as f64;
            let effective_threshold = threshold.max(1.0);

            if observed >= effective_threshold {
                if is_node_muted {
                    continue;
                }
                let existing: Option<(String,)> = sqlx::query_as(
                    "SELECT id FROM monitor_incidents
                     WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'
                     LIMIT 1",
                )
                .bind(node_id)
                .bind(&dedup_key)
                .fetch_optional(&state.db)
                .await
                .unwrap_or(None);

                if existing.is_none()
                    && !is_rule_in_cooldown(&state.db, node_id, &dedup_key, cooldown_secs, now)
                        .await
                {
                    let inc_id = generate_prefixed_id("inc", "container");
                    let title = format!(
                        "Container restarts / abnormal exits reached {observed:.0} (threshold {effective_threshold:.0})"
                    );
                    let detail = if unhealthy_names.is_empty() {
                        format!(
                            "Node {node_name} recorded {events_in_window} container restart event(s) within {window_secs}s."
                        )
                    } else {
                        format!(
                            "Node {node_name} unhealthy containers: {} ({events_in_window} restart event(s) in {window_secs}s).",
                            unhealthy_names
                                .into_iter()
                                .take(5)
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let inserted_id: Option<String> = sqlx::query_scalar(
                        "INSERT INTO monitor_incidents
                         (id, workspace_id, node_id, rule_id, dedup_key, severity, status, title, detail, channel_id, last_notified_at, triggered_at)
                         SELECT $1, $2, n.id, $4, $5, $6, 'open', $7, $8, $9, $10, $10
                         FROM monitor_nodes n
                         WHERE n.id = $3 AND n.deleted_at IS NULL
                         ON CONFLICT (node_id, dedup_key) WHERE status <> 'resolved' DO NOTHING
                         RETURNING id",
                    )
                    .bind(&inc_id)
                    .bind(workspace_id)
                    .bind(node_id)
                    .bind(&rule_id)
                    .bind(&dedup_key)
                    .bind(&severity)
                    .bind(&title)
                    .bind(&detail)
                    .bind(target_ch)
                    .bind(now)
                    .fetch_optional(&state.db)
                    .await
                    .ok()
                    .flatten();

                    if let (Some(created_inc_id), Some(ch_id)) = (inserted_id, target_ch) {
                        let card = MonitorCardDto {
                            redacted: false,
                            node_id: Some(node_id.to_string()),
                            node_name: Some(node_name.to_string()),
                            region: (!region.is_empty()).then_some(region.to_string()),
                            card_kind: "alert".to_string(),
                            severity: severity.clone(),
                            title,
                            badge: Some("CONTAINER".to_string()),
                            summary: detail,
                            cpu_pct: Some(cpu_pct),
                            ram_pct: Some(ram_pct),
                            disk_pct: Some(disk_pct),
                            net_in_mbps: Some(net_in_mbps),
                            online_count: None,
                            warn_count: None,
                            offline_count: None,
                            total_count: None,
                            group_key: None,
                            container_count: None,
                            incident_id: Some(created_inc_id),
                            target_tab: Some("alerts".to_string()),
                            generated_at: Some(now),
                        };
                        let _ =
                            post_system_monitor_card_to_channel(state, workspace_id, ch_id, &card)
                                .await;
                    }
                }
            } else if unhealthy_names.is_empty() && events_in_window == 0 {
                let _ = sqlx::query(
                    "UPDATE monitor_incidents
                     SET status = 'resolved', resolved_at = $3
                     WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'",
                )
                .bind(node_id)
                .bind(&dedup_key)
                .bind(now)
                .execute(&state.db)
                .await;
            }
            continue;
        }

        let (current, label) = match kind.as_str() {
            "cpu" => (cpu_pct, "CPU"),
            "ram" => (ram_pct, "Memory"),
            "disk" => {
                if !has_disk_sample {
                    continue;
                }
                (disk_pct, "Disk")
            }
            _ => continue,
        };

        let resolve_below = if threshold > 5.0 {
            threshold - 5.0
        } else {
            (threshold * 0.8).max(0.05)
        };

        if current >= threshold {
            if is_node_muted {
                continue;
            }
            let sustained = is_metric_sustained(
                &state.db,
                node_id,
                &kind,
                threshold,
                duration_secs,
                max_gap_secs,
                now,
            )
            .await;
            if !sustained {
                continue;
            }

            let existing: Option<(String,)> = sqlx::query_as(
                "SELECT id FROM monitor_incidents
                 WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'
                 LIMIT 1",
            )
            .bind(node_id)
            .bind(&dedup_key)
            .fetch_optional(&state.db)
            .await
            .unwrap_or(None);

            if existing.is_none()
                && !is_rule_in_cooldown(&state.db, node_id, &dedup_key, cooldown_secs, now).await
            {
                let inc_id = generate_prefixed_id("inc", &kind);
                let title =
                    format!("{label} usage reached {current:.0}% (threshold {threshold:.0}%)");
                let detail = format!(
                    "Node {node_name} reported CPU {cpu_pct:.0}% · RAM {ram_pct:.0}% · Disk {disk_pct:.0}%."
                );
                let inserted_id: Option<String> = sqlx::query_scalar(
                    "INSERT INTO monitor_incidents
                     (id, workspace_id, node_id, rule_id, dedup_key, severity, status, title, detail, channel_id, last_notified_at, triggered_at)
                     SELECT $1, $2, n.id, $4, $5, $6, 'open', $7, $8, $9, $10, $10
                     FROM monitor_nodes n
                     WHERE n.id = $3 AND n.deleted_at IS NULL
                     ON CONFLICT (node_id, dedup_key) WHERE status <> 'resolved' DO NOTHING
                     RETURNING id",
                )
                .bind(&inc_id)
                .bind(workspace_id)
                .bind(node_id)
                .bind(&rule_id)
                .bind(&dedup_key)
                .bind(&severity)
                .bind(&title)
                .bind(&detail)
                .bind(target_ch)
                .bind(now)
                .fetch_optional(&state.db)
                .await
                .ok()
                .flatten();

                if let (Some(created_inc_id), Some(ch_id)) = (inserted_id, target_ch) {
                    let card = MonitorCardDto {
                        redacted: false,
                        node_id: Some(node_id.to_string()),
                        node_name: Some(node_name.to_string()),
                        region: (!region.is_empty()).then_some(region.to_string()),
                        card_kind: "alert".to_string(),
                        severity: severity.clone(),
                        title,
                        badge: Some(severity_badge_label(&severity).to_string()),
                        summary: detail,
                        cpu_pct: Some(cpu_pct),
                        ram_pct: Some(ram_pct),
                        disk_pct: Some(disk_pct),
                        net_in_mbps: Some(net_in_mbps),
                        online_count: None,
                        warn_count: None,
                        offline_count: None,
                        total_count: None,
                        group_key: None,
                        container_count: None,
                        incident_id: Some(created_inc_id),
                        target_tab: Some("alerts".to_string()),
                        generated_at: Some(now),
                    };
                    let _ = post_system_monitor_card_to_channel(state, workspace_id, ch_id, &card)
                        .await;
                }
            }
        } else if current < resolve_below {
            // Auto-resolve ONLY this rule's incident once metric falls below its hysteresis floor.
            let _ = sqlx::query(
                "UPDATE monitor_incidents
                 SET status = 'resolved', resolved_at = $3
                 WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'",
            )
            .bind(node_id)
            .bind(&dedup_key)
            .bind(now)
            .execute(&state.db)
            .await;
        }
    }
}

// ---------------------------------------------------------------------------
// 6. Lightweight POSIX Install Script Endpoint
// ---------------------------------------------------------------------------

pub(crate) fn render_agent_install_script(
    raw_base: &str,
    raw_download_base: Option<&str>,
) -> String {
    let base = raw_base
        .trim_end_matches('/')
        .replace(['\'', '\r', '\n'], "");
    let download_base = raw_download_base
        .map(|s| {
            s.trim()
                .trim_end_matches('/')
                .replace(['\'', '\r', '\n'], "")
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| {
            "https://github.com/OarChat/OarChat/releases/latest/download".to_string()
        });
    format!(
        r#"#!/usr/bin/env sh
# OarChat Beacon Agent Installer (Zero Inbound Ports · Pure Rust Outbound Telemetry)
set -eu

DEFAULT_SERVER='{base}'
SERVER="${{OARCHAT_SERVER:-$DEFAULT_SERVER}}"
TOKEN="${{OARCHAT_AGENT_TOKEN:-}}"
INTERVAL="${{OARCHAT_INTERVAL:-10}}"
BIN_URL="${{OARCHAT_AGENT_BIN_URL:-}}"
EXPECTED_SHA256="${{OARCHAT_AGENT_SHA256:-}}"
ALLOW_UNVERIFIED="${{OARCHAT_AGENT_ALLOW_UNVERIFIED:-0}}"
SKIP_DOWNLOAD="${{OARCHAT_AGENT_SKIP_DOWNLOAD:-0}}"
DEFAULT_DOWNLOAD_BASE='{download_base}'
INSTALL_BIN="${{OARCHAT_AGENT_INSTALL_BIN:-/usr/local/bin/oarchat-agent}}"
CONFIG_DIR="${{OARCHAT_AGENT_CONFIG_DIR:-/etc/oarchat-agent}}"
ENV_FILE="$CONFIG_DIR/agent.env"
PID_FILE="$CONFIG_DIR/oarchat-agent.pid"
SERVICE_FILE="/etc/systemd/system/oarchat-agent.service"
LAUNCHD_PLIST="/Library/LaunchDaemons/com.oarchat.agent.plist"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --server)
      [ "$#" -ge 2 ] || {{ echo "Error: --server requires a value" >&2; exit 1; }}
      SERVER="$2"; shift 2 ;;
    --token)
      [ "$#" -ge 2 ] || {{ echo "Error: --token requires a value" >&2; exit 1; }}
      TOKEN="$2"; shift 2 ;;
    --interval)
      [ "$#" -ge 2 ] || {{ echo "Error: --interval requires a value" >&2; exit 1; }}
      INTERVAL="$2"; shift 2 ;;
    --bin-url)
      [ "$#" -ge 2 ] || {{ echo "Error: --bin-url requires a value" >&2; exit 1; }}
      BIN_URL="$2"; shift 2 ;;
    --sha256)
      [ "$#" -ge 2 ] || {{ echo "Error: --sha256 requires a value" >&2; exit 1; }}
      EXPECTED_SHA256="$2"; shift 2 ;;
    --allow-unverified)
      ALLOW_UNVERIFIED="1"; shift 1 ;;
    --skip-download)
      SKIP_DOWNLOAD="1"; shift 1 ;;
    *) shift 1 ;;
  esac
done

if [ -z "$SERVER" ] || [ -z "$TOKEN" ]; then
  echo "Usage: OARCHAT_AGENT_TOKEN=ocm_live_... install.sh [--server <URL>] [--interval 10] [--bin-url <URL>] [--sha256 <HEX>]" >&2
  exit 1
fi

if [ "$CONFIG_DIR" = "/etc/oarchat-agent" ] && [ "$(id -u)" -ne 0 ]; then
  echo "Error: root privileges are required to write $CONFIG_DIR and install system services (re-run with sudo -E)." >&2
  exit 1
fi

case "$TOKEN" in
  ocm_live_*) ;;
  *)
    echo "Error: agent token must start with ocm_live_" >&2
    exit 1
    ;;
esac

case "$SERVER$TOKEN" in
  *"'"*|*"\\"*|*"
"*|*"$(printf '\r')"*)
    echo "Error: --server and --token must not contain quotes, backslashes, or newlines" >&2
    exit 1
    ;;
esac

case "$INSTALL_BIN$CONFIG_DIR" in
  *"'"*|*'"'*|*"<"*|*">"*|*"&"*|*"\\"*|*"
"*|*"$(printf '\r')"*)
    echo "Error: INSTALL_BIN and CONFIG_DIR must not contain quotes, XML characters, or newlines" >&2
    exit 1
    ;;
esac

case "$INTERVAL" in
  ''|*[!0-9]*)
    echo "Error: --interval must be an integer between 5 and 300" >&2
    exit 1
    ;;
esac
if [ "$INTERVAL" -lt 5 ] || [ "$INTERVAL" -gt 300 ]; then
  echo "Error: --interval must be between 5 and 300 seconds" >&2
  exit 1
fi

RAW_ARCH="$(uname -m)"
case "$RAW_ARCH" in
  x86_64|amd64) ARCH="amd64" ;;
  aarch64|arm64) ARCH="arm64" ;;
  *) ARCH="$RAW_ARCH" ;;
esac
OS="$(uname -s | tr '[:upper:]' '[:lower:]')"
SERVER="${{SERVER%/}}"

echo "Installing oarchat-agent ($OS/$ARCH) for $SERVER (interval=${{INTERVAL}}s)..."

fetch_url() {{
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL "$1" -o "$2"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$2" "$1"
  else
    echo "Error: curl or wget is required to download oarchat-agent" >&2
    return 1
  fi
}}

compute_sha256() {{
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$1" | awk '{{print $1}}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$1" | awk '{{print $1}}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "$1" | awk '{{print $NF}}'
  else
    echo ""
  fi
}}

# 1. Download latest oarchat-agent binary (so re-running upgrades & verifies integrity),
#    falling back to an existing pre-installed binary only if --skip-download is set or offline.
ASSET_NAME="oarchat-agent-$OS-$ARCH"
if [ "$SKIP_DOWNLOAD" = "1" ] && [ -x "$INSTALL_BIN" ]; then
  echo "Skipping download (--skip-download); using existing binary at $INSTALL_BIN"
else
  CUSTOM_BIN_URL="1"
  if [ -z "$BIN_URL" ]; then
    CUSTOM_BIN_URL="0"
    BIN_URL="$DEFAULT_DOWNLOAD_BASE/$ASSET_NAME"
  fi
  TMP_BIN="$(mktemp)"
  TMP_SUMS="$(mktemp)"
  trap 'rm -f "$TMP_BIN" "$TMP_SUMS"' EXIT INT TERM
  echo "Downloading oarchat-agent from $BIN_URL..."
  if fetch_url "$BIN_URL" "$TMP_BIN"; then
    if [ -z "$EXPECTED_SHA256" ] && [ "$CUSTOM_BIN_URL" = "0" ]; then
      if fetch_url "$DEFAULT_DOWNLOAD_BASE/oarchat-agent-checksums.txt" "$TMP_SUMS" 2>/dev/null; then
        EXPECTED_SHA256="$(awk -v f="$ASSET_NAME" '$2 == f || $2 == ("*" f) {{print $1; exit}}' "$TMP_SUMS")"
      fi
    fi
    if [ -z "$EXPECTED_SHA256" ] && [ "$ALLOW_UNVERIFIED" != "1" ]; then
      echo "Error: missing SHA-256 checksum for $ASSET_NAME (pass --sha256 <HEX> or --allow-unverified)" >&2
      exit 1
    fi
    if [ -n "$EXPECTED_SHA256" ]; then
      EXPECTED_SHA256="$(printf '%s' "$EXPECTED_SHA256" | tr '[:upper:]' '[:lower:]')"
      case "$EXPECTED_SHA256" in
        *[!0-9a-f]*|'')
          echo "Error: invalid SHA-256 checksum format for $ASSET_NAME" >&2
          exit 1
          ;;
      esac
      if [ "${{#EXPECTED_SHA256}}" -ne 64 ]; then
        echo "Error: invalid SHA-256 checksum length for $ASSET_NAME" >&2
        exit 1
      fi
      ACTUAL_SHA256="$(compute_sha256 "$TMP_BIN" | tr '[:upper:]' '[:lower:]')"
      if [ -z "$ACTUAL_SHA256" ]; then
        echo "Error: cannot verify SHA-256 for $ASSET_NAME (install sha256sum, shasum, or openssl)" >&2
        exit 1
      fi
      if [ "$ACTUAL_SHA256" != "$EXPECTED_SHA256" ]; then
        echo "Error: SHA-256 mismatch for $ASSET_NAME (expected $EXPECTED_SHA256, got $ACTUAL_SHA256)" >&2
        exit 1
      fi
    fi
    mkdir -p "$(dirname "$INSTALL_BIN")"
    install -m 0755 "$TMP_BIN" "$INSTALL_BIN"
    rm -f "$TMP_BIN" "$TMP_SUMS"
  elif [ -x "$INSTALL_BIN" ]; then
    echo "Warning: download from $BIN_URL failed; keeping existing binary at $INSTALL_BIN" >&2
    rm -f "$TMP_BIN" "$TMP_SUMS"
  elif command -v oarchat-agent >/dev/null 2>&1; then
    FOUND_BIN="$(command -v oarchat-agent)"
    mkdir -p "$(dirname "$INSTALL_BIN")"
    install -m 0755 "$FOUND_BIN" "$INSTALL_BIN"
    rm -f "$TMP_BIN" "$TMP_SUMS"
  else
    echo "Error: failed to download oarchat-agent from $BIN_URL. Pass --bin-url <URL> or pre-install oarchat-agent in PATH." >&2
    exit 1
  fi
fi

# 2. Write agent credentials strictly with 0600 permissions (never echo token to terminal)
mkdir -p "$CONFIG_DIR"
chmod 0700 "$CONFIG_DIR"
(
  umask 077
  printf "OARCHAT_SERVER='%s'\nOARCHAT_AGENT_TOKEN='%s'\nOARCHAT_INTERVAL='%s'\n" \
    "$SERVER" "$TOKEN" "$INTERVAL" > "$ENV_FILE"
)
chmod 0600 "$ENV_FILE"
echo "Wrote restricted credentials to $ENV_FILE (mode 0600)"

# 3. Install and (re)start service so token rotation and binary upgrades apply immediately
if [ "$OS" = "linux" ] && command -v systemctl >/dev/null 2>&1 && [ -d /run/systemd/system ] && [ "$(id -u)" -eq 0 ]; then
  cat > "$SERVICE_FILE" <<UNIT
[Unit]
Description=OarChat Beacon Server Monitoring Agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=$ENV_FILE
ExecStart=$INSTALL_BIN
Restart=always
RestartSec=5
NoNewPrivileges=true

[Install]
WantedBy=multi-user.target
UNIT
  chmod 0644 "$SERVICE_FILE"
  systemctl daemon-reload
  systemctl enable oarchat-agent >/dev/null 2>&1 || true
  systemctl restart oarchat-agent
  echo "oarchat-agent systemd service enabled and restarted."
elif [ "$OS" = "darwin" ] && command -v launchctl >/dev/null 2>&1 && [ "$(id -u)" -eq 0 ]; then
  cat > "$LAUNCHD_PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>com.oarchat.agent</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-c</string>
    <string>set -a; . '$ENV_FILE'; set +a; exec '$INSTALL_BIN'</string>
  </array>
  <key>KeepAlive</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>StandardOutPath</key>
  <string>/var/log/oarchat-agent.log</string>
  <key>StandardErrorPath</key>
  <string>/var/log/oarchat-agent.log</string>
</dict>
</plist>
PLIST
  chmod 0644 "$LAUNCHD_PLIST"
  launchctl bootout system/com.oarchat.agent >/dev/null 2>&1 || launchctl unload "$LAUNCHD_PLIST" >/dev/null 2>&1 || true
  launchctl bootstrap system "$LAUNCHD_PLIST" >/dev/null 2>&1 || launchctl load -w "$LAUNCHD_PLIST"
  launchctl kickstart -k system/com.oarchat.agent >/dev/null 2>&1 || true
  echo "oarchat-agent launchd daemon installed and restarted."
else
  if [ -f "$PID_FILE" ]; then
    OLD_PID="$(cat "$PID_FILE" 2>/dev/null || true)"
    case "$OLD_PID" in
      ''|*[!0-9]*) ;;
      *)
        if kill -0 "$OLD_PID" 2>/dev/null; then
          OLD_CMD="$(ps -p "$OLD_PID" -o args= 2>/dev/null || true)"
          case "$OLD_CMD" in
            *oarchat-agent*)
              echo "Stopping previous oarchat-agent process (PID $OLD_PID)..."
              kill "$OLD_PID" 2>/dev/null || true
              sleep 1
              ;;
          esac
        fi
        ;;
    esac
  fi
  LOG_FILE="/var/log/oarchat-agent.log"
  if [ ! -w "/var/log" ] && [ ! -w "$LOG_FILE" ]; then
    LOG_FILE="$CONFIG_DIR/oarchat-agent.log"
  fi
  echo "Starting oarchat-agent in background using $ENV_FILE..."
  sh -c 'set -a; . "$1"; set +a; nohup "$2" >"$3" 2>&1 </dev/null & echo "$!" >"$4"' _ "$ENV_FILE" "$INSTALL_BIN" "$LOG_FILE" "$PID_FILE"
  echo "oarchat-agent started in background (PID $(cat "$PID_FILE"), logs: $LOG_FILE)."
fi
"#
    )
}

pub async fn get_agent_install_script(State(state): St) -> Response {
    let base = ingest_base_url(&state);
    let download_base = std::env::var("OARCHAT_AGENT_DOWNLOAD_BASE_URL").ok();
    let script = render_agent_install_script(&base, download_base.as_deref());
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
    fn install_script_passes_posix_sh_syntax_and_restarts_services_without_token_echo() {
        let script = render_agent_install_script("https://chat.example.com/", None);
        assert!(script.contains("DEFAULT_SERVER='https://chat.example.com'"));
        assert!(script.contains("systemctl restart oarchat-agent"));
        assert!(script.contains("com.oarchat.agent"));
        assert!(script.contains("oarchat-agent-checksums.txt"));
        assert!(script.contains("openssl dgst -sha256"));
        assert!(script.contains("tr '[:upper:]' '[:lower:]'"));
        assert!(script.contains("if [ -z \"$ACTUAL_SHA256\" ]; then"));
        assert!(script.contains(
            "if [ -z \"$EXPECTED_SHA256\" ] && [ \"$ALLOW_UNVERIFIED\" != \"1\" ]; then"
        ));
        assert!(script.contains("invalid SHA-256 checksum length"));
        assert!(script.contains("PID_FILE="));
        assert!(!script.contains("OARCHAT_AGENT_TOKEN=\"$TOKEN\""));

        let sh_check = std::process::Command::new("sh")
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
            .expect("run sh -n on install.sh");
        assert!(
            sh_check.success(),
            "install.sh must pass `sh -n` POSIX syntax validation"
        );
    }

    #[test]
    fn validates_rule_thresholds_across_metrics() {
        assert!(validate_rule_threshold("cpu", 85.0).is_ok());
        assert!(validate_rule_threshold("cpu", 4.0).is_ok());
        assert!(validate_rule_threshold("cpu", 100.0).is_ok());
        assert!(validate_rule_threshold("cpu", 105.0).is_err());
        assert!(validate_rule_threshold("ram", 0.0).is_err());
        assert!(validate_rule_threshold("disk", f64::NAN).is_err());
        assert!(validate_rule_threshold("offline", 1.0).is_ok());
        assert!(validate_rule_threshold("offline", 86_400.0).is_ok());
        assert!(validate_rule_threshold("offline", 86_401.0).is_err());
        assert!(validate_rule_threshold("probe_down", 1.0).is_ok());
        assert!(validate_rule_threshold("probe_down", 24.0).is_ok());
        assert!(validate_rule_threshold("probe_down", 0.0).is_err());
        assert!(validate_rule_threshold("probe_down", 25.0).is_err());
        assert!(validate_rule_threshold("container_restart", 1.0).is_ok());
        assert!(validate_rule_threshold("container_restart", 500.0).is_ok());
        assert!(validate_rule_threshold("container_restart", 0.0).is_err());
        assert!(validate_rule_threshold("container_restart", 501.0).is_err());
        assert!(validate_rule_threshold("ssl_expiry", 0.0).is_ok());
        assert!(validate_rule_threshold("ssl_expiry", 14.0).is_ok());
        assert!(validate_rule_threshold("ssl_expiry", 9999.0).is_err());
    }

    #[test]
    fn interval_aware_series_weights_cover_exact_seconds_and_contiguous_bind_slots() {
        assert_eq!(raw_sample_weight_secs(0), 5.0);
        assert_eq!(raw_sample_weight_secs(5), 5.0);
        assert_eq!(raw_sample_weight_secs(10), 10.0);
        assert_eq!(raw_sample_weight_secs(60), 60.0);
        assert_eq!(raw_sample_weight_secs(900), 300.0);

        let cte_raw = series_combined_cte("raw");
        assert!(cte_raw.contains("$3::double precision AS w"));
        assert!(!cte_raw.contains("$4"));

        let cte_1m = series_combined_cte("1m");
        assert!(cte_1m.contains("60.0::double precision AS w"));
        assert!(cte_1m.contains("$3::double precision AS w"));
        assert!(!cte_1m.contains("$4"));

        let cte_15m = series_combined_cte("15m");
        assert!(cte_15m.contains("900.0::double precision AS w"));
        assert!(cte_15m.contains("60.0::double precision AS w"));
        assert!(cte_15m.contains("$3::double precision AS w"));
        assert!(!cte_15m.contains("$4"));
    }
}
