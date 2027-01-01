//! OarChat Beacon — Native Server Monitoring & Alerting Subsystem.
//!
//! Security & Architecture Invariants:
//! - Outbound-only agent telemetry (`POST /v1/monitor/ingest`) authenticated via per-node
//!   SHA-256 hashed Bearer tokens (`ocm_live_*`), requiring ZERO inbound ports or SSH keys.
//! - Strict 4-Role RBAC (`Owner`/`Admin` manage nodes/rules/probes, `Member` read + ack/mute
//!   + share snapshot cards, `Guest` receives 403 on every monitor endpoint).
//! - Server-controlled channel alert & snapshot cards (`messages.body["monitor_card"]`)
//!   with strict Guest redaction across HTTP, WebSocket, and exports (P0-1).
//! - Auto-alert channel binding blocks channels containing external Guests.

pub mod api;
pub mod jobs;
pub mod probes;

use crate::error::{ApiError, ApiResult};
use crate::models::{attach_monitor_card, normalize_body_full_with_limits_and_card};
use crate::state::AppState;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use chrono::{DateTime, Duration, Utc};
use oarchat_protocol::{MonitorCardDto, MonitorNodeSummaryDto};
use rand::RngCore;
use serde_json::Value;
use sha2::{Digest, Sha256};
use sqlx::{PgPool, Row};
use std::collections::HashSet;
use uuid::Uuid;

pub const AGENT_TOKEN_PREFIX: &str = "ocm_live_";
pub const MIN_REPORT_INTERVAL_SECS: i32 = 5;
pub const MAX_REPORT_INTERVAL_SECS: i32 = 300;
pub const DEFAULT_REPORT_INTERVAL_SECS: i32 = 10;
pub const OFFLINE_GRACE_SECS: i64 = 60;
pub const WARN_CPU_THRESHOLD: f64 = 80.0;
pub const WARN_RAM_THRESHOLD: f64 = 85.0;
pub const WARN_DISK_THRESHOLD: f64 = 85.0;
pub const BEACON_SYSTEM_SENDER_NAME: &str = "OarChat Beacon";
pub const BEACON_SYSTEM_ICON_EMOJI: &str = "🛰️";

pub(crate) fn clamp_report_interval(secs: i32) -> i32 {
    secs.clamp(MIN_REPORT_INTERVAL_SECS, MAX_REPORT_INTERVAL_SECS)
}

/// Computes effective offline grace window from a node's configured agent report interval
/// (at least 3 reporting intervals + 15s jitter margin, and at least `OFFLINE_GRACE_SECS`).
pub(crate) fn effective_offline_grace_secs(report_interval_secs: i32) -> i64 {
    let interval = i64::from(clamp_report_interval(report_interval_secs));
    (interval * 3 + 15).max(OFFLINE_GRACE_SECS)
}

pub(crate) fn rule_dedup_key(rule_id: &str) -> String {
    format!("rule:{rule_id}")
}

pub(crate) fn severity_badge_label(severity: &str) -> &'static str {
    match severity {
        "crit" => "CRITICAL",
        "info" => "INFO",
        _ => "WARNING",
    }
}

/// Transitions any muted incidents on active (non-suspended, non-frozen, non-deleted) nodes whose
/// `muted_until` deadline has passed back to `open`.
pub(crate) async fn unmute_expired_incidents(
    pool: &PgPool,
    now: DateTime<Utc>,
) -> Result<u64, sqlx::Error> {
    let res = sqlx::query(
        "UPDATE monitor_incidents i
         SET status = 'open', acked_by = NULL, acked_at = NULL, muted_until = NULL
         FROM monitor_nodes n
         JOIN workspaces w ON w.id = n.workspace_id
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
         WHERE i.workspace_id = w.id
           AND i.node_id = n.id
           AND w.suspended_at IS NULL
           AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
           AND n.deleted_at IS NULL
           AND i.status = 'muted'
           AND i.muted_until IS NOT NULL
           AND i.muted_until <= $1",
    )
    .bind(now)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Workspace-scoped mute expiry transition used on `GET` read paths so reading one workspace
/// never triggers cross-workspace table scans or writes when no muted incident has expired.
pub(crate) async fn unmute_expired_incidents_for_workspace(
    pool: &PgPool,
    workspace_id: Uuid,
    now: DateTime<Utc>,
) -> Result<u64, sqlx::Error> {
    let has_due: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1
             FROM monitor_incidents i
             WHERE i.workspace_id = $1
               AND i.status = 'muted'
               AND i.muted_until IS NOT NULL
               AND i.muted_until <= $2
         )",
    )
    .bind(workspace_id)
    .bind(now)
    .fetch_one(pool)
    .await?;
    if !has_due {
        return Ok(0);
    }
    let res = sqlx::query(
        "UPDATE monitor_incidents i
         SET status = 'open', acked_by = NULL, acked_at = NULL, muted_until = NULL
         FROM monitor_nodes n
         JOIN workspaces w ON w.id = n.workspace_id
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
         WHERE i.workspace_id = $2
           AND w.id = $2
           AND i.node_id = n.id
           AND w.suspended_at IS NULL
           AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
           AND n.deleted_at IS NULL
           AND i.status = 'muted'
           AND i.muted_until IS NOT NULL
           AND i.muted_until <= $1",
    )
    .bind(now)
    .bind(workspace_id)
    .execute(pool)
    .await?;
    Ok(res.rows_affected())
}

/// Returns `true` if the rule already triggered/notified for `node_id` within `cooldown_secs`.
pub(crate) async fn is_rule_in_cooldown(
    pool: &PgPool,
    node_id: &str,
    dedup_key: &str,
    cooldown_secs: i32,
    now: DateTime<Utc>,
) -> bool {
    if cooldown_secs <= 0 {
        return false;
    }
    let cutoff = now - Duration::seconds(i64::from(cooldown_secs));
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS(
             SELECT 1 FROM monitor_incidents
             WHERE node_id = $1
               AND dedup_key = $2
               AND COALESCE(last_notified_at, triggered_at) > $3
         )",
    )
    .bind(node_id)
    .bind(dedup_key)
    .bind(cutoff)
    .fetch_one(pool)
    .await
    .unwrap_or(false)
}

pub(crate) fn random_token(prefix: &str, bytes_len: usize) -> String {
    let mut buf = vec![0u8; bytes_len];
    rand::rngs::OsRng.fill_bytes(&mut buf);
    format!("{prefix}{}", URL_SAFE_NO_PAD.encode(buf))
}

pub(crate) fn sha256_hex(raw: &str) -> String {
    hex::encode(Sha256::digest(raw.as_bytes()))
}

pub(crate) fn truncate_clean(raw: &str, max_chars: usize) -> String {
    raw.trim()
        .chars()
        .map(|c| if c == '\n' || c == '\r' { ' ' } else { c })
        .filter(|c| !c.is_control())
        .take(max_chars)
        .collect::<String>()
        .trim()
        .to_string()
}

pub(crate) fn normalize_group_key(raw: &str) -> &'static str {
    match raw.trim().to_ascii_lowercase().as_str() {
        "prod" | "production" | "生产集群" => "prod",
        "db" | "database" | "数据库" => "db",
        "edge" | "cdn" | "边缘节点" => "edge",
        _ => "other",
    }
}

pub(crate) fn group_label_for(group_key: &str) -> &'static str {
    match group_key {
        "prod" => "Production",
        "db" => "Database",
        "edge" => "Edge",
        _ => "General",
    }
}

pub(crate) fn generate_prefixed_id(prefix: &str, label: &str) -> String {
    let slug: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .chars()
        .take(18)
        .collect();
    let mut rnd = [0u8; 4];
    rand::rngs::OsRng.fill_bytes(&mut rnd);
    let suffix = hex::encode(rnd);
    if slug.is_empty() {
        format!("{prefix}-{suffix}")
    } else {
        format!("{prefix}-{slug}-{suffix}")
    }
}

pub(crate) fn clamp_pct(v: f64) -> f64 {
    if !v.is_finite() {
        0.0
    } else {
        v.clamp(0.0, 100.0)
    }
}

pub(crate) fn clamp_nonneg(v: f64) -> f64 {
    if !v.is_finite() || v < 0.0 { 0.0 } else { v }
}

/// Computes live status from heartbeat recency (scaled by agent report interval), resource pressure,
/// and active probe health (`has_down_probe`).
pub(crate) fn compute_live_status_with_probes(
    stored_status: &str,
    last_seen_at: Option<DateTime<Utc>>,
    report_interval_secs: i32,
    cpu_pct: f64,
    ram_pct: f64,
    disk_pct: f64,
    has_down_probe: bool,
) -> String {
    let Some(seen) = last_seen_at else {
        return "pending".to_string();
    };
    let grace = effective_offline_grace_secs(report_interval_secs);
    let age_secs = (Utc::now() - seen).num_seconds();
    if age_secs > grace || (stored_status == "offline" && age_secs > (grace / 2).max(30)) {
        return "offline".to_string();
    }
    if has_down_probe
        || cpu_pct >= WARN_CPU_THRESHOLD
        || ram_pct >= WARN_RAM_THRESHOLD
        || disk_pct >= WARN_DISK_THRESHOLD
    {
        return "warn".to_string();
    }
    "online".to_string()
}

#[allow(dead_code)]
pub(crate) fn compute_live_status(
    stored_status: &str,
    last_seen_at: Option<DateTime<Utc>>,
    report_interval_secs: i32,
    cpu_pct: f64,
    ram_pct: f64,
    disk_pct: f64,
) -> String {
    compute_live_status_with_probes(
        stored_status,
        last_seen_at,
        report_interval_secs,
        cpu_pct,
        ram_pct,
        disk_pct,
        false,
    )
}

/// Seeds the workspace's default 7 Beacon alert rules atomically and idempotently once per workspace,
/// and performs a one-time idempotent backfill of the `probe_down` default rule for pre-existing
/// workspaces seeded before `0088_server_monitor_probe_down_seed.sql`.
/// Concurrent first accesses never create duplicates, `read_only_frozen` / suspended workspaces are
/// never mutated on `GET`, and intentionally deleting rules will never cause them to resurrect.
pub(crate) async fn ensure_default_rules(pool: &PgPool, workspace_id: Uuid) -> ApiResult<()> {
    let state_row: Option<(bool,)> = sqlx::query_as(
        "SELECT (probe_down_rule_seeded_at IS NOT NULL)
         FROM monitor_workspace_state
         WHERE workspace_id = $1",
    )
    .bind(workspace_id)
    .fetch_optional(pool)
    .await?;
    if state_row == Some((true,)) {
        return Ok(());
    }

    let writable: bool = sqlx::query_scalar(
        "SELECT EXISTS(
             SELECT 1
             FROM workspaces w
             LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
             WHERE w.id = $1
               AND w.suspended_at IS NULL
               AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
         )",
    )
    .bind(workspace_id)
    .fetch_one(pool)
    .await?;
    if !writable {
        return Ok(());
    }

    let mut tx = pool.begin().await?;
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id)
        .await
        .is_err()
    {
        return Ok(());
    }
    let claimed_initial: Option<Uuid> = sqlx::query_scalar(
        "INSERT INTO monitor_workspace_state (workspace_id, probe_down_rule_seeded_at)
         VALUES ($1, now())
         ON CONFLICT (workspace_id) DO NOTHING
         RETURNING workspace_id",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?;

    let insert_default_probe_down_in_tx =
        async |tx: &mut sqlx::Transaction<'_, sqlx::Postgres>| -> Result<(), sqlx::Error> {
            let should_backfill: bool = sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM monitor_alert_rules WHERE workspace_id = $1)
                    AND NOT EXISTS(
                        SELECT 1 FROM monitor_alert_rules
                        WHERE workspace_id = $1 AND metric_kind = 'probe_down'
                    )",
            )
            .bind(workspace_id)
            .fetch_one(&mut **tx)
            .await?;
            if should_backfill {
                let id = format!("mrule-def-{}-probe_down", workspace_id.simple());
                sqlx::query(
                    "INSERT INTO monitor_alert_rules
                     (id, workspace_id, name, metric_kind, threshold, duration_secs, severity, enabled)
                     VALUES ($1, $2, 'Endpoint Probe Down', 'probe_down', 1.0, 0, 'crit', TRUE)
                     ON CONFLICT (id) DO NOTHING",
                )
                .bind(&id)
                .bind(workspace_id)
                .execute(&mut **tx)
                .await?;
            }
            Ok(())
        };

    if claimed_initial.is_none() {
        // Pre-existing workspace whose `monitor_workspace_state` row was created before `0088`:
        // atomically claim the one-time `probe_down` backfill so deleted rules never resurrect.
        let claimed_backfill: Option<Uuid> = sqlx::query_scalar(
            "UPDATE monitor_workspace_state
             SET probe_down_rule_seeded_at = now()
             WHERE workspace_id = $1 AND probe_down_rule_seeded_at IS NULL
             RETURNING workspace_id",
        )
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await?;
        if claimed_backfill.is_some() {
            insert_default_probe_down_in_tx(&mut tx).await?;
        }
        tx.commit().await?;
        return Ok(());
    }

    // Preserve pre-existing workspaces that already had rules before `monitor_workspace_state` existed,
    // while still performing the one-time `probe_down` backfill if they had the original 6 rules.
    let existing: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM monitor_alert_rules WHERE workspace_id = $1)",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await?;
    if existing {
        insert_default_probe_down_in_tx(&mut tx).await?;
        tx.commit().await?;
        return Ok(());
    }

    let defaults: &[(&str, &str, f64, i32, &str, bool)] = &[
        ("Node Heartbeat Offline", "offline", 60.0, 60, "crit", true),
        ("Sustained High CPU", "cpu", 85.0, 300, "warn", true),
        ("High Memory Usage", "ram", 90.0, 300, "crit", true),
        ("Low Disk Space", "disk", 85.0, 60, "warn", true),
        (
            "Container Restart / OOM",
            "container_restart",
            2.0,
            600,
            "crit",
            true,
        ),
        ("Endpoint Probe Down", "probe_down", 1.0, 0, "crit", true),
        (
            "SSL Certificate Expiring",
            "ssl_expiry",
            14.0,
            0,
            "info",
            false,
        ),
    ];

    for (name, kind, threshold, duration_secs, severity, enabled) in defaults {
        let id = format!("mrule-def-{}-{kind}", workspace_id.simple());
        sqlx::query(
            "INSERT INTO monitor_alert_rules
             (id, workspace_id, name, metric_kind, threshold, duration_secs, severity, enabled)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8)
             ON CONFLICT (id) DO NOTHING",
        )
        .bind(&id)
        .bind(workspace_id)
        .bind(*name)
        .bind(*kind)
        .bind(*threshold)
        .bind(*duration_secs)
        .bind(*severity)
        .bind(*enabled)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Locks the channel row (`FOR UPDATE`) inside `tx`, restricts auto-alert targets to `public`
/// or `private` workspace channels (rejecting `direct` DMs), verifies private-channel membership
/// for `actor_id`, and ensures zero active external Guests belong to the channel (matching Pulse
/// `check_channel_has_no_guests_in_tx` and global lock ordering).
pub(crate) async fn ensure_alert_channel_bindable_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    channel_id: Uuid,
    actor_id: Uuid,
) -> ApiResult<()> {
    let ch_row: Option<(String, Uuid)> = sqlx::query_as(
        "SELECT kind, workspace_id FROM channels WHERE id = $1 AND workspace_id = $2 FOR UPDATE",
    )
    .bind(channel_id)
    .bind(workspace_id)
    .fetch_optional(&mut **tx)
    .await?;
    let Some((kind, _)) = ch_row else {
        return Err(ApiError::bad_request(
            "invalid_alert_channel",
            "Target alert channel does not belong to this workspace",
        ));
    };
    if !matches!(kind.as_str(), "public" | "private") {
        return Err(ApiError::bad_request(
            "invalid_alert_channel_kind",
            "Automatic server alerts can only be bound to public or private workspace channels",
        ));
    }
    if kind == "private" {
        let is_member: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM channel_members WHERE channel_id = $1 AND user_id = $2)",
        )
        .bind(channel_id)
        .bind(actor_id)
        .fetch_one(&mut **tx)
        .await?;
        if !is_member {
            return Err(ApiError::forbidden(
                "private_channel_membership_required",
                "You must join a private channel before binding server alerts to it",
            ));
        }
    }
    let has_guest: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM channel_members cm
            JOIN memberships wm
              ON wm.workspace_id = $1 AND wm.user_id = cm.user_id AND wm.deactivated_at IS NULL
            WHERE cm.channel_id = $2 AND wm.role = 'guest'
        )",
    )
    .bind(workspace_id)
    .bind(channel_id)
    .fetch_one(&mut **tx)
    .await?;
    if has_guest {
        return Err(ApiError::bad_request(
            "alert_channel_contains_guest",
            "Cannot bind automatic server alerts to a channel containing external guests",
        ));
    }
    Ok(())
}

/// Unbinds any Beacon node or alert-rule auto-alert channels referencing `channel_ids` inside
/// an active write transaction (called whenever an external Guest joins or is reactivated in
/// those channels).
pub(crate) async fn unbind_alert_channels_in_tx(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    workspace_id: Uuid,
    channel_ids: &[Uuid],
) -> Result<(), sqlx::Error> {
    if channel_ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE monitor_nodes
         SET alert_channel_id = NULL, updated_at = now()
         WHERE workspace_id = $1 AND alert_channel_id = ANY($2::uuid[]) AND deleted_at IS NULL",
    )
    .bind(workspace_id)
    .bind(channel_ids)
    .execute(&mut **tx)
    .await?;
    sqlx::query(
        "UPDATE monitor_alert_rules
         SET channel_id = NULL, updated_at = now()
         WHERE workspace_id = $1 AND channel_id = ANY($2::uuid[])",
    )
    .bind(workspace_id)
    .bind(channel_ids)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Builds a `MonitorNodeSummaryDto` from a SQL row + recent CPU sparkline samples + active probe state.
pub(crate) fn node_summary_from_row_with_probes(
    row: &sqlx::postgres::PgRow,
    spark_cpu: Vec<f64>,
    has_down_probe: bool,
) -> MonitorNodeSummaryDto {
    let stored_status: String = row.get("status");
    let last_seen_at: Option<DateTime<Utc>> = row.get("last_seen_at");
    let report_interval_secs: i32 = row
        .try_get("report_interval_secs")
        .unwrap_or(DEFAULT_REPORT_INTERVAL_SECS);
    let cpu_pct: f64 = row.get("cpu_pct");
    let ram_pct: f64 = row.get("ram_pct");
    let disk_pct: f64 = row.get("disk_pct");
    let group_key: String = row.get("group_key");
    let status = compute_live_status_with_probes(
        &stored_status,
        last_seen_at,
        report_interval_secs,
        cpu_pct,
        ram_pct,
        disk_pct,
        has_down_probe,
    );
    let is_off = status == "offline";
    let is_pending = status == "pending";
    let now = Utc::now();
    let muted_until: Option<DateTime<Utc>> = row
        .get::<Option<DateTime<Utc>>, _>("muted_until")
        .filter(|m| *m > now);

    MonitorNodeSummaryDto {
        id: row.get("id"),
        workspace_id: row.get("workspace_id"),
        name: row.get("name"),
        region: row.get("region"),
        group_label: group_label_for(&group_key).to_string(),
        group_key,
        ip_addr: row.get("ip_addr"),
        os_name: row.get("os_name"),
        cpu_model: row.get("cpu_model"),
        vcpu_count: row.get::<i32, _>("vcpu_count").max(0) as u32,
        ram_total_gb: row.get("ram_total_gb"),
        disk_total_gb: row.get("disk_total_gb"),
        status,
        cpu_pct: if is_off { 0.0 } else { cpu_pct },
        ram_pct: if is_off { 0.0 } else { ram_pct },
        ram_used_gb: if is_off { 0.0 } else { row.get("ram_used_gb") },
        swap_pct: if is_off { 0.0 } else { row.get("swap_pct") },
        disk_pct,
        disk_used_gb: row.get("disk_used_gb"),
        net_in_mbps: if is_off { 0.0 } else { row.get("net_in_mbps") },
        net_out_mbps: if is_off { 0.0 } else { row.get("net_out_mbps") },
        disk_read_mbps: if is_off {
            0.0
        } else {
            row.get("disk_read_mbps")
        },
        disk_write_mbps: if is_off {
            0.0
        } else {
            row.get("disk_write_mbps")
        },
        load_1: if is_off { 0.0 } else { row.get("load_1") },
        load_5: if is_off { 0.0 } else { row.get("load_5") },
        load_15: if is_off { 0.0 } else { row.get("load_15") },
        temp_c: if is_off { None } else { row.get("temp_c") },
        uptime_secs: if is_off {
            0
        } else {
            row.get::<i64, _>("uptime_secs").max(0) as u64
        },
        latency_ms: if is_off { None } else { row.get("latency_ms") },
        container_count: if is_off {
            0
        } else {
            row.get::<i32, _>("container_count").max(0) as u32
        },
        agent_version: row.get("agent_version"),
        alert_channel_id: row.get("alert_channel_id"),
        alert_channel_redacted: false,
        muted_until,
        last_seen_at,
        created_at: row.get("created_at"),
        spark_cpu: if is_off || is_pending {
            Vec::new()
        } else {
            spark_cpu
        },
    }
}

pub(crate) fn node_summary_from_row(
    row: &sqlx::postgres::PgRow,
    spark_cpu: Vec<f64>,
) -> MonitorNodeSummaryDto {
    node_summary_from_row_with_probes(row, spark_cpu, false)
}

/// Masks private `alert_channel_id` bindings on `nodes` when `caller_id` is not a member of
/// that private channel, setting `alert_channel_id = None` and `alert_channel_redacted = true`.
pub(crate) async fn mask_inaccessible_node_alert_channels(
    pool: &PgPool,
    caller_id: Uuid,
    nodes: &mut [MonitorNodeSummaryDto],
) -> ApiResult<()> {
    let channel_ids: Vec<Uuid> = nodes
        .iter()
        .filter_map(|n| n.alert_channel_id)
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if channel_ids.is_empty() {
        return Ok(());
    }
    let redacted_ids: HashSet<Uuid> = sqlx::query_scalar::<_, Uuid>(
        "SELECT c.id
         FROM channels c
         LEFT JOIN channel_members cm ON cm.channel_id = c.id AND cm.user_id = $2
         WHERE c.id = ANY($1::uuid[])
           AND c.kind = 'private'
           AND cm.user_id IS NULL",
    )
    .bind(&channel_ids)
    .bind(caller_id)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect();

    if !redacted_ids.is_empty() {
        for node in nodes.iter_mut() {
            if node
                .alert_channel_id
                .is_some_and(|id| redacted_ids.contains(&id))
            {
                node.alert_channel_id = None;
                node.alert_channel_redacted = true;
            }
        }
    }
    Ok(())
}

/// Posts a server-generated Beacon alert card into a target workspace channel using a dedicated
/// system/bot sender identity (`OarChat Beacon`, `webhook = true`, `system_source = "beacon"`)
/// so automated alerts never impersonate real human workspace members.
///
/// Re-verifies inside the dispatch transaction (holding a channel row lock) that the workspace
/// is active/writable and the channel belongs to `workspace_id`, is `public`/`private` (never
/// `direct`), and contains zero active external Guests so concurrent guest additions cannot
/// slip in before the message is inserted.
pub(crate) async fn post_system_monitor_card_to_channel(
    state: &AppState,
    workspace_id: Uuid,
    channel_id: Uuid,
    card: &MonitorCardDto,
) -> ApiResult<()> {
    let mut tx = state.db.begin().await?;
    // Acquire `workspaces FOR SHARE` first to match global lock order (`workspaces -> channels`).
    let anchor_user_id: Option<Uuid> = sqlx::query_scalar(
        "SELECT w.created_by
         FROM workspaces w
         WHERE w.id = $1 AND w.suspended_at IS NULL
         FOR SHARE",
    )
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(anchor_user_id) = anchor_user_id else {
        return Ok(());
    };
    if crate::billing::ensure_workspace_writable_in_tx(&mut tx, workspace_id)
        .await
        .is_err()
    {
        return Ok(());
    }

    // Lock the channel row (`FOR NO KEY UPDATE`, which serializes with `FOR UPDATE` guest joins
    // just like `FOR SHARE` while preventing `FOR SHARE` -> `FOR NO KEY UPDATE` lock-upgrade
    // deadlocks when concurrent alert cards update `channels.last_seq` inside the same tx).
    let ch_kind: Option<String> = sqlx::query_scalar(
        "SELECT kind FROM channels WHERE id = $1 AND workspace_id = $2 FOR NO KEY UPDATE",
    )
    .bind(channel_id)
    .bind(workspace_id)
    .fetch_optional(&mut *tx)
    .await?;
    if !matches!(ch_kind.as_deref(), Some("public" | "private")) {
        return Ok(());
    }
    let has_guest: bool = sqlx::query_scalar(
        "SELECT EXISTS(
            SELECT 1
            FROM channel_members cm
            JOIN memberships wm
              ON wm.workspace_id = $1 AND wm.user_id = cm.user_id AND wm.deactivated_at IS NULL
            WHERE cm.channel_id = $2 AND wm.role = 'guest'
        )",
    )
    .bind(workspace_id)
    .bind(channel_id)
    .fetch_one(&mut *tx)
    .await?;
    if has_guest {
        return Ok(());
    }

    let mut body = normalize_body_full_with_limits_and_card(
        "",
        &[],
        None,
        true,
        crate::models::DEFAULT_MAX_MESSAGE_CHARS,
        10,
    )?;
    attach_monitor_card(&mut body, card);
    body["sender_name"] = Value::String(BEACON_SYSTEM_SENDER_NAME.to_string());
    body["icon_emoji"] = Value::String(BEACON_SYSTEM_ICON_EMOJI.to_string());
    body["system_source"] = Value::String("beacon".to_string());

    let created = crate::messages::create_integration_message_detailed_in_tx(
        &mut tx,
        channel_id,
        anchor_user_id,
        None,
        Uuid::new_v4(),
        body,
        true,
    )
    .await?;
    tx.commit().await?;
    crate::api::broadcast_server_message(state, &created).await;
    Ok(())
}
