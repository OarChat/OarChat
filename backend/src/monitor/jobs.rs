//! Background maintenance, offline heartbeat watchdog, incident mute expiry,
//! active network probing (HTTPS/TCP + TLS expiry), and 1m/15m sample rollups for OarChat Beacon.

use crate::monitor::probes::execute_probe;
use crate::monitor::{
    DEFAULT_REPORT_INTERVAL_SECS, effective_offline_grace_secs, generate_prefixed_id,
    is_rule_in_cooldown, post_system_monitor_card_to_channel, rule_dedup_key,
    unmute_expired_incidents,
};
use crate::state::{AppState, wait_for_stop};
use chrono::{DateTime, Duration, Utc};
use futures_util::stream::{self, StreamExt};
use oarchat_protocol::MonitorCardDto;
use sqlx::{Connection, Row};
use std::collections::HashSet;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use uuid::Uuid;

// Distinct schema-scoped PostgreSQL advisory lock keys for multi-replica Beacon job coordination
// (separate from billing `7_041_100` and Pulse analytics `7_042_001..7_042_004`).
const LOCK_OFFLINE_WATCHDOG: i32 = 7_043_001;
const LOCK_ACTIVE_PROBES: i32 = 7_043_002;
const LOCK_SAMPLE_ROLLUP: i32 = 7_043_003;

/// Session-scoped PostgreSQL advisory lock held on a connection detached from `PgPool` so task
/// cancellation/drop closes the raw session instead of ever leaking a lock back into the pool.
struct DetachedAdvisoryLock {
    conn: sqlx::PgConnection,
    key: i32,
}

impl DetachedAdvisoryLock {
    async fn try_acquire(pool: &sqlx::PgPool, key: i32) -> anyhow::Result<Option<Self>> {
        let mut conn = pool.acquire().await?.detach();
        let got_lock: bool = sqlx::query_scalar(
            "SELECT pg_try_advisory_lock(hashtext(COALESCE(current_schema(), '')), $1)",
        )
        .bind(key)
        .fetch_one(&mut conn)
        .await?;
        if !got_lock {
            let _ = conn.close().await;
            return Ok(None);
        }
        Ok(Some(Self { conn, key }))
    }

    async fn release(mut self) {
        let _ =
            sqlx::query("SELECT pg_advisory_unlock(hashtext(COALESCE(current_schema(), '')), $1)")
                .bind(self.key)
                .execute(&mut self.conn)
                .await;
        let _ = self.conn.close().await;
    }
}

/// Spawns the Beacon watchdog / incident unmuter / rollup loop AND an independent active-probe
/// runner task so slow network probes never stall offline detection or mute expiry.
pub fn spawn_monitor_jobs(state: AppState, shutdown: watch::Receiver<bool>) -> JoinHandle<()> {
    let watchdog_state = state.clone();
    let mut watchdog_shutdown = shutdown.clone();
    let watchdog_handle = tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut cycles: u64 = 0;

        loop {
            tokio::select! {
                _ = wait_for_stop(&mut watchdog_shutdown) => break,
                _ = tick.tick() => {
                    cycles = cycles.wrapping_add(1);
                    if let Err(err) = unmute_expired_incidents(&watchdog_state.db, Utc::now()).await {
                        tracing::warn!(error = %err, "beacon incident mute-expiry job failed");
                    }
                    if let Err(err) = check_offline_nodes(&watchdog_state).await {
                        tracing::warn!(error = %err, "beacon offline watchdog check failed");
                    }
                    // Run 1m + 15m rollup and retention cleanup every ~5 minutes (10 cycles).
                    if cycles.is_multiple_of(10)
                        && let Err(err) = run_sample_rollup_and_retention(&watchdog_state).await
                    {
                        tracing::warn!(error = %err, "beacon sample retention cleanup failed");
                    }
                }
            }
        }
    });

    let probe_state = state;
    let mut probe_shutdown = shutdown;
    let probe_handle = tokio::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = wait_for_stop(&mut probe_shutdown) => break,
                _ = tick.tick() => {
                    if let Err(err) = run_probes_once(&probe_state).await {
                        tracing::warn!(error = %err, "beacon active probe runner failed");
                    }
                }
            }
        }
    });

    tokio::spawn(async move {
        let _ = tokio::join!(watchdog_handle, probe_handle);
    })
}

/// Marks stale nodes offline using their per-node report-interval grace window and evaluates
/// all enabled `offline` alert rules for every currently offline, unmuted node in active workspaces.
pub async fn check_offline_nodes(state: &AppState) -> anyhow::Result<()> {
    let Some(lock) = DetachedAdvisoryLock::try_acquire(&state.db, LOCK_OFFLINE_WATCHDOG).await?
    else {
        return Ok(());
    };
    let result = check_offline_nodes_locked(state).await;
    lock.release().await;
    result
}

async fn check_offline_nodes_locked(state: &AppState) -> anyhow::Result<()> {
    let now = Utc::now();

    // 1. Transition stale online/warn nodes to offline using per-node dynamic grace window,
    //    skipping suspended and `read_only_frozen` workspaces (whose agents get 403 on ingest).
    sqlx::query(
        "UPDATE monitor_nodes n
         SET status = 'offline', updated_at = $1
         FROM workspaces w
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
         WHERE n.workspace_id = w.id
           AND w.suspended_at IS NULL
           AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
           AND n.deleted_at IS NULL
           AND n.status IN ('online', 'warn')
           AND n.last_seen_at IS NOT NULL
           AND n.last_seen_at < (
               $1 - (GREATEST(60, LEAST(300, GREATEST(5, n.report_interval_secs)) * 3 + 15) * interval '1 second')
           )",
    )
    .bind(now)
    .execute(&state.db)
    .await?;

    // 2. Evaluate offline alert rules across ALL currently offline, unmuted nodes in active
    //    (non-suspended, non-frozen) workspaces so nodes that went offline during a mute window
    //    are properly alerted once the mute expires (M1).
    let offline_rows = sqlx::query(
        "SELECT n.id, n.workspace_id, n.name, n.region, n.alert_channel_id, n.last_seen_at, n.report_interval_secs
         FROM monitor_nodes n
         JOIN workspaces w ON w.id = n.workspace_id
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
         WHERE w.suspended_at IS NULL
           AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
           AND n.deleted_at IS NULL
           AND n.status = 'offline'
           AND n.last_seen_at IS NOT NULL
           AND (n.muted_until IS NULL OR n.muted_until <= $1)",
    )
    .bind(now)
    .fetch_all(&state.db)
    .await?;

    for row in offline_rows {
        let node_id: String = row.get("id");
        let workspace_id: Uuid = row.get("workspace_id");
        let node_name: String = row.get("name");
        let region: String = row.get("region");
        let node_ch: Option<Uuid> = row.get("alert_channel_id");
        let last_seen_at: DateTime<Utc> = row.get("last_seen_at");
        let report_interval_secs: i32 = row
            .try_get("report_interval_secs")
            .unwrap_or(DEFAULT_REPORT_INTERVAL_SECS);

        let age_secs = (now - last_seen_at).num_seconds();
        let node_grace = effective_offline_grace_secs(report_interval_secs);
        if age_secs < node_grace {
            continue;
        }

        let rules = sqlx::query(
            "SELECT id, threshold, duration_secs, severity, channel_id, cooldown_secs
             FROM monitor_alert_rules
             WHERE workspace_id = $1 AND metric_kind = 'offline' AND enabled = TRUE",
        )
        .bind(workspace_id)
        .fetch_all(&state.db)
        .await?;

        for rule_row in rules {
            let rule_id: String = rule_row.get("id");
            let threshold: f64 = rule_row.get("threshold");
            let duration_secs: i32 = rule_row.get("duration_secs");
            let severity: String = rule_row.get("severity");
            let rule_ch: Option<Uuid> = rule_row.get("channel_id");
            let cooldown_secs: i32 = rule_row.get("cooldown_secs");

            let required_secs = node_grace
                .max(threshold.round() as i64)
                .max(i64::from(duration_secs.max(0)));
            if age_secs < required_secs {
                continue;
            }

            let dedup_key = rule_dedup_key(&rule_id);
            let existing: Option<(String,)> = sqlx::query_as(
                "SELECT id FROM monitor_incidents
                 WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'
                 LIMIT 1",
            )
            .bind(&node_id)
            .bind(&dedup_key)
            .fetch_optional(&state.db)
            .await?;
            if existing.is_some() {
                continue;
            }

            if is_rule_in_cooldown(&state.db, &node_id, &dedup_key, cooldown_secs, now).await {
                continue;
            }

            let target_ch = rule_ch.or(node_ch);
            let inc_id = generate_prefixed_id("inc", "offline");
            let title = format!("Node heartbeat offline (> {required_secs}s)");
            let detail = format!(
                "Server {node_name} has not reported telemetry heartbeats for {age_secs}s."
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
            .bind(&node_id)
            .bind(&rule_id)
            .bind(&dedup_key)
            .bind(&severity)
            .bind(&title)
            .bind(&detail)
            .bind(target_ch)
            .bind(now)
            .fetch_optional(&state.db)
            .await?;

            if let (Some(created_inc_id), Some(ch_id)) = (inserted_id, target_ch) {
                let card = MonitorCardDto {
                    redacted: false,
                    node_id: Some(node_id.clone()),
                    node_name: Some(node_name.clone()),
                    region: (!region.is_empty()).then_some(region.clone()),
                    card_kind: "alert".to_string(),
                    severity,
                    title,
                    badge: Some("OFFLINE".to_string()),
                    summary: detail,
                    cpu_pct: None,
                    ram_pct: None,
                    disk_pct: None,
                    net_in_mbps: None,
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
                    post_system_monitor_card_to_channel(state, workspace_id, ch_id, &card).await;
            }
        }
    }
    Ok(())
}

/// Runs due HTTPS/TCP probes with bounded concurrency, fair cross-workspace round-robin
/// scheduling, real probe metrics & bars, and `ssl_expiry` alert evaluation.
pub async fn run_probes_once(state: &AppState) -> anyhow::Result<usize> {
    let Some(lock) = DetachedAdvisoryLock::try_acquire(&state.db, LOCK_ACTIVE_PROBES).await? else {
        return Ok(0);
    };
    let result = run_probes_once_locked(state).await;
    lock.release().await;
    result
}

async fn run_probes_once_locked(state: &AppState) -> anyhow::Result<usize> {
    let now = Utc::now();
    let due_cutoff = now - Duration::seconds(55);
    let rows = sqlx::query(
        "SELECT id, workspace_id, node_id, probe_kind, target, bars_json
         FROM (
             SELECT p.id, p.workspace_id, p.node_id, p.probe_kind, p.target, p.bars_json,
                    p.last_checked_at,
                    ROW_NUMBER() OVER (
                        PARTITION BY p.workspace_id
                        ORDER BY p.last_checked_at ASC NULLS FIRST, p.created_at ASC
                    ) AS ws_rn
             FROM monitor_probes p
             JOIN monitor_nodes n ON n.id = p.node_id AND n.deleted_at IS NULL
             JOIN workspaces w ON w.id = n.workspace_id AND w.suspended_at IS NULL
             LEFT JOIN workspace_quotas wq ON wq.workspace_id = n.workspace_id
             WHERE (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')
               AND (p.last_checked_at IS NULL OR p.last_checked_at <= $1)
         ) ranked
         ORDER BY ws_rn ASC, last_checked_at ASC NULLS FIRST
         LIMIT 64",
    )
    .bind(due_cutoff)
    .fetch_all(&state.db)
    .await?;

    if rows.is_empty() {
        return Ok(0);
    }

    let allow_loopback = !state.is_deployed_env();
    let jobs: Vec<(String, Uuid, String, String, String, Vec<u8>)> = rows
        .into_iter()
        .map(|r| {
            let bars: Vec<u8> = serde_json::from_value(r.get("bars_json")).unwrap_or_default();
            (
                r.get("id"),
                r.get("workspace_id"),
                r.get("node_id"),
                r.get("probe_kind"),
                r.get("target"),
                bars,
            )
        })
        .collect();

    let results = stream::iter(jobs)
        .map(|(id, ws_id, node_id, kind, target, prev_bars)| async move {
            let is_https = target.trim().to_ascii_lowercase().starts_with("https://");
            let outcome = execute_probe(&kind, &target, allow_loopback).await;
            (id, ws_id, node_id, is_https, prev_bars, outcome)
        })
        .buffer_unordered(16)
        .collect::<Vec<_>>()
        .await;

    let checked_count = results.len();
    let mut touched_nodes: HashSet<(Uuid, String)> = HashSet::new();

    for (probe_id, ws_id, node_id, is_https, mut bars, outcome) in results {
        bars.push(outcome.bar);
        if bars.len() > 24 {
            let excess = bars.len() - 24;
            bars.drain(0..excess);
        }
        let healthy = bars.iter().filter(|&&b| b != 0).count();
        let uptime_pct = if bars.is_empty() {
            0.0
        } else {
            ((healthy as f64 / bars.len() as f64) * 10_000.0).round() / 100.0
        };
        let bars_json = serde_json::to_value(&bars).unwrap_or_else(|_| serde_json::json!([]));

        // Preserve last measured `ssl_days_left` on HTTPS probes across transient network
        // timeouts (`outcome.ssl_days_left == None`) so active SSL expiry alerts are never
        // falsely auto-resolved and re-fired on momentary packet loss.
        let _ = sqlx::query(
            "UPDATE monitor_probes
             SET latency_ms = $2,
                 uptime_pct = $3,
                 ssl_days_left = CASE
                     WHEN $8 THEN COALESCE($4, ssl_days_left)
                     ELSE NULL
                 END,
                 status = $5,
                 bars_json = $6,
                 last_checked_at = $7
             WHERE id = $1",
        )
        .bind(&probe_id)
        .bind(outcome.latency_ms)
        .bind(uptime_pct)
        .bind(outcome.ssl_days_left)
        .bind(outcome.status)
        .bind(&bars_json)
        .bind(now)
        .bind(is_https)
        .execute(&state.db)
        .await;

        touched_nodes.insert((ws_id, node_id));
    }

    for (ws_id, node_id) in touched_nodes {
        let _ = evaluate_probe_rules_for_node(state, ws_id, &node_id).await;
    }

    Ok(checked_count)
}

fn trailing_down_bars(status: &str, bars: &[u8]) -> usize {
    if status != "down" {
        return 0;
    }
    let trailing = bars.iter().rev().take_while(|&&b| b == 0).count();
    trailing.max(1)
}

/// Evaluates all enabled `probe_down` and `ssl_expiry` rules for a node based on its current probes.
/// When `allow_trigger_when_unmuted` is `false` (e.g. after `delete_probe` on a muted node),
/// still resolves incidents whose failing/expiring probe was removed without firing new alerts.
pub async fn evaluate_probe_rules_for_node(
    state: &AppState,
    workspace_id: Uuid,
    node_id: &str,
) -> anyhow::Result<()> {
    let now = Utc::now();
    let node_row = sqlx::query(
        "SELECT n.name, n.region, n.alert_channel_id, n.muted_until,
                n.status, n.last_seen_at, n.report_interval_secs
         FROM monitor_nodes n
         JOIN workspaces w ON w.id = n.workspace_id
         LEFT JOIN workspace_quotas wq ON wq.workspace_id = w.id
         WHERE n.id = $1
           AND n.workspace_id = $2
           AND n.deleted_at IS NULL
           AND w.suspended_at IS NULL
           AND (wq.lifecycle_status IS NULL OR wq.lifecycle_status <> 'read_only_frozen')",
    )
    .bind(node_id)
    .bind(workspace_id)
    .fetch_optional(&state.db)
    .await?;
    let Some(node_row) = node_row else {
        return Ok(());
    };
    let muted_until: Option<DateTime<Utc>> = node_row.get("muted_until");
    let is_node_muted = muted_until.is_some_and(|m| m > now);
    let stored_status: String = node_row.get("status");
    let last_seen_at: Option<DateTime<Utc>> = node_row.get("last_seen_at");
    let report_interval_secs: i32 = node_row
        .try_get("report_interval_secs")
        .unwrap_or(DEFAULT_REPORT_INTERVAL_SECS);
    let offline_grace = effective_offline_grace_secs(report_interval_secs);
    let node_is_offline = stored_status == "offline"
        || last_seen_at.is_some_and(|ts| (now - ts).num_seconds() > offline_grace);
    let node_name: String = node_row.get("name");
    let region: String = node_row.get("region");
    let node_ch: Option<Uuid> = node_row.get("alert_channel_id");

    let rules = sqlx::query(
        "SELECT id, metric_kind, threshold, severity, channel_id, cooldown_secs
         FROM monitor_alert_rules
         WHERE workspace_id = $1
           AND metric_kind IN ('probe_down', 'ssl_expiry')
           AND enabled = TRUE",
    )
    .bind(workspace_id)
    .fetch_all(&state.db)
    .await?;
    if rules.is_empty() {
        return Ok(());
    }

    let probe_rows = sqlx::query(
        "SELECT name, target, probe_kind, status, ssl_days_left, bars_json
         FROM monitor_probes
         WHERE node_id = $1",
    )
    .bind(node_id)
    .fetch_all(&state.db)
    .await?;

    struct ProbeSnap {
        name: String,
        target: String,
        is_https: bool,
        status: String,
        ssl_days_left: Option<i32>,
        consecutive_down: usize,
    }

    let probes: Vec<ProbeSnap> = probe_rows
        .into_iter()
        .map(|r| {
            let target: String = r.get("target");
            let kind: String = r.get("probe_kind");
            let status: String = r.get("status");
            let bars: Vec<u8> = serde_json::from_value(r.get("bars_json")).unwrap_or_default();
            let is_https = kind == "https" && target.to_ascii_lowercase().starts_with("https://");
            let consecutive_down = trailing_down_bars(&status, &bars);
            ProbeSnap {
                name: r.get("name"),
                target,
                is_https,
                status,
                ssl_days_left: r.get("ssl_days_left"),
                consecutive_down,
            }
        })
        .collect();

    let any_probe_down = probes.iter().any(|p| p.status == "down");
    // Only block SSL auto-resolution when an HTTPS probe actually failed (`status == 'down'`)
    // without a cached `ssl_days_left` measurement; freshly created `pending` probes must not
    // block another renewed probe from resolving an existing SSL incident.
    let any_https_down_unknown_ssl = probes
        .iter()
        .any(|p| p.is_https && p.ssl_days_left.is_none() && p.status == "down");

    for rule in rules {
        let rule_id: String = rule.get("id");
        let kind: String = rule.get("metric_kind");
        let threshold: f64 = rule.get("threshold");
        let severity: String = rule.get("severity");
        let rule_ch: Option<Uuid> = rule.get("channel_id");
        let cooldown_secs: i32 = rule.get("cooldown_secs");
        let dedup_key = rule_dedup_key(&rule_id);

        if kind == "probe_down" {
            let required_downs = (threshold.round() as usize).max(1);
            let failing: Vec<&ProbeSnap> = probes
                .iter()
                .filter(|p| p.consecutive_down >= required_downs)
                .collect();

            if !failing.is_empty() {
                // Suppress redundant `probe_down` alert storms while the host is muted or
                // already offline (covered by the node's `offline` incident), while still
                // allowing recovered probes to auto-resolve below.
                if is_node_muted || node_is_offline {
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
                .await?;
                if existing.is_some() {
                    continue;
                }
                if is_rule_in_cooldown(&state.db, node_id, &dedup_key, cooldown_secs, now).await {
                    continue;
                }

                let target_ch = rule_ch.or(node_ch);
                let inc_id = generate_prefixed_id("inc", "probe");
                let first = failing[0];
                let title = if failing.len() == 1 {
                    format!("Endpoint probe down: {} ({})", first.name, first.target)
                } else {
                    format!(
                        "{} endpoint probes unreachable on {}",
                        failing.len(),
                        node_name
                    )
                };
                let summary_items: Vec<String> = failing
                    .iter()
                    .take(4)
                    .map(|p| format!("{} ({})", p.name, p.target))
                    .collect();
                let detail = format!(
                    "Node {node_name}: {} unreachable.",
                    summary_items.join("; ")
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
                .await?;

                if let (Some(created_inc_id), Some(ch_id)) = (inserted_id, target_ch) {
                    let card = MonitorCardDto {
                        redacted: false,
                        node_id: Some(node_id.to_string()),
                        node_name: Some(node_name.clone()),
                        region: (!region.is_empty()).then_some(region.clone()),
                        card_kind: "alert".to_string(),
                        severity: severity.clone(),
                        title,
                        badge: Some("PROBE".to_string()),
                        summary: detail,
                        cpu_pct: None,
                        ram_pct: None,
                        disk_pct: None,
                        net_in_mbps: None,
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
            } else if !any_probe_down {
                sqlx::query(
                    "UPDATE monitor_incidents
                     SET status = 'resolved', resolved_at = $3
                     WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'",
                )
                .bind(node_id)
                .bind(&dedup_key)
                .bind(now)
                .execute(&state.db)
                .await?;
            }
            continue;
        }

        // `ssl_expiry`
        let expiring: Vec<(&str, &str, i32)> = probes
            .iter()
            .filter_map(|p| {
                let d = p.ssl_days_left?;
                ((d as f64) <= threshold).then_some((p.name.as_str(), p.target.as_str(), d))
            })
            .collect();

        if let Some((_, _, min_days)) = expiring.iter().min_by_key(|(_, _, d)| *d).copied() {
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
            .await?;
            if existing.is_some() {
                continue;
            }
            if is_rule_in_cooldown(&state.db, node_id, &dedup_key, cooldown_secs, now).await {
                continue;
            }

            let target_ch = rule_ch.or(node_ch);
            let inc_id = generate_prefixed_id("inc", "ssl");
            let title = if min_days <= 0 {
                format!("SSL certificate expired ({min_days}d)")
            } else {
                format!(
                    "SSL certificate expiring in {min_days}d (threshold {:.0}d)",
                    threshold
                )
            };
            let summary_items: Vec<String> = expiring
                .iter()
                .take(4)
                .map(|(n, t, d)| format!("{n} ({t}): {d}d"))
                .collect();
            let detail = format!("Node {node_name}: {}", summary_items.join("; "));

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
            .await?;

            if let (Some(created_inc_id), Some(ch_id)) = (inserted_id, target_ch) {
                let card = MonitorCardDto {
                    redacted: false,
                    node_id: Some(node_id.to_string()),
                    node_name: Some(node_name.clone()),
                    region: (!region.is_empty()).then_some(region.clone()),
                    card_kind: "alert".to_string(),
                    severity: severity.clone(),
                    title,
                    badge: Some("SSL".to_string()),
                    summary: detail,
                    cpu_pct: None,
                    ram_pct: None,
                    disk_pct: None,
                    net_in_mbps: None,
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
                    post_system_monitor_card_to_channel(state, workspace_id, ch_id, &card).await;
            }
        } else if !any_https_down_unknown_ssl {
            // Auto-resolve once all measured certificates on this node are cleanly above threshold
            // (or all HTTPS probes were removed), without false-resolving on transient probe failure.
            sqlx::query(
                "UPDATE monitor_incidents
                 SET status = 'resolved', resolved_at = $3
                 WHERE node_id = $1 AND dedup_key = $2 AND status <> 'resolved'",
            )
            .bind(node_id)
            .bind(&dedup_key)
            .bind(now)
            .execute(&state.db)
            .await?;
        }
    }
    Ok(())
}

/// Evaluates all enabled `ssl_expiry` (and `probe_down`) rules for a node.
pub async fn evaluate_ssl_expiry_rules_for_node(
    state: &AppState,
    workspace_id: Uuid,
    node_id: &str,
) -> anyhow::Result<()> {
    evaluate_probe_rules_for_node(state, workspace_id, node_id).await
}

/// Idempotently rolls up recent completed raw samples into `1m` buckets and `1m` buckets into
/// `15m` buckets (used by 7d/30d charts), then prunes expired samples beyond retention windows.
/// Uses a session-scoped `DetachedAdvisoryLock` so multi-replica exclusion spans both the rollup
/// transaction and all subsequent batched retention `DELETE`s without holding a transaction open.
pub async fn run_sample_rollup_and_retention(state: &AppState) -> anyhow::Result<()> {
    let Some(lock) = DetachedAdvisoryLock::try_acquire(&state.db, LOCK_SAMPLE_ROLLUP).await? else {
        return Ok(());
    };
    let result = run_sample_rollup_and_retention_locked(state).await;
    lock.release().await;
    result
}

async fn run_sample_rollup_and_retention_locked(state: &AppState) -> anyhow::Result<()> {
    let now = Utc::now();
    let mut tx = state.db.begin().await?;

    // 1. Roll up recent completed raw minute buckets -> `1m` (bounded lookback uses
    //    `idx_monitor_samples_gran_ts` instead of rescanning all 25h of raw rows every 5m).
    sqlx::query(
        "INSERT INTO monitor_samples
         (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
          disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
         SELECT node_id, workspace_id, '1m', date_trunc('minute', recorded_at) AS b,
                AVG(cpu_pct), AVG(load_1), AVG(ram_pct), AVG(swap_pct),
                AVG(disk_pct), AVG(net_in_mbps), AVG(net_out_mbps), AVG(disk_read_mbps), AVG(disk_write_mbps)
         FROM monitor_samples
         WHERE granularity = 'raw'
           AND recorded_at >= date_trunc('minute', $1) - interval '6 hours'
           AND recorded_at < date_trunc('minute', $1)
         GROUP BY node_id, workspace_id, b
         ON CONFLICT (node_id, granularity, recorded_at) WHERE granularity IN ('1m', '15m')
         DO UPDATE SET
             cpu_pct = EXCLUDED.cpu_pct,
             load_1 = EXCLUDED.load_1,
             ram_pct = EXCLUDED.ram_pct,
             swap_pct = EXCLUDED.swap_pct,
             disk_pct = EXCLUDED.disk_pct,
             net_in_mbps = EXCLUDED.net_in_mbps,
             net_out_mbps = EXCLUDED.net_out_mbps,
             disk_read_mbps = EXCLUDED.disk_read_mbps,
             disk_write_mbps = EXCLUDED.disk_write_mbps",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?;

    // 2. Roll up completed 15-minute buckets from `1m` -> `15m` (for 7d / 30d historical series).
    //    Align BOTH window bounds to exact 15-minute boundaries so the oldest bucket in the
    //    25h lookback is never partially overwritten by truncated `1m` rows.
    sqlx::query(
        "INSERT INTO monitor_samples
         (node_id, workspace_id, granularity, recorded_at, cpu_pct, load_1, ram_pct, swap_pct,
          disk_pct, net_in_mbps, net_out_mbps, disk_read_mbps, disk_write_mbps)
         SELECT node_id, workspace_id, '15m',
                to_timestamp(floor(extract(epoch FROM recorded_at) / 900.0) * 900.0) AS b,
                AVG(cpu_pct), AVG(load_1), AVG(ram_pct), AVG(swap_pct),
                AVG(disk_pct), AVG(net_in_mbps), AVG(net_out_mbps), AVG(disk_read_mbps), AVG(disk_write_mbps)
         FROM monitor_samples
         WHERE granularity = '1m'
           AND recorded_at >= to_timestamp(floor(extract(epoch FROM $1) / 900.0) * 900.0) - interval '25 hours'
           AND recorded_at < to_timestamp(floor(extract(epoch FROM $1) / 900.0) * 900.0)
         GROUP BY node_id, workspace_id, b
         ON CONFLICT (node_id, granularity, recorded_at) WHERE granularity IN ('1m', '15m')
         DO UPDATE SET
             cpu_pct = EXCLUDED.cpu_pct,
             load_1 = EXCLUDED.load_1,
             ram_pct = EXCLUDED.ram_pct,
             swap_pct = EXCLUDED.swap_pct,
             disk_pct = EXCLUDED.disk_pct,
             net_in_mbps = EXCLUDED.net_in_mbps,
             net_out_mbps = EXCLUDED.net_out_mbps,
             disk_read_mbps = EXCLUDED.disk_read_mbps,
             disk_write_mbps = EXCLUDED.disk_write_mbps",
    )
    .bind(now)
    .execute(&mut *tx)
    .await?;

    tx.commit().await?;

    // 3. Prune expired raw (25h, leaving 1h headroom for 24h alerts), 1m (14d), 15m (90d)
    //    samples AND historical resolved incidents (> 90d) in bounded batches so post-outage
    //    catch-up never holds a multi-million-row table lock in a single giant transaction.
    for (gran, age_sql) in [("raw", "25 hours"), ("1m", "14 days"), ("15m", "90 days")] {
        let batch_sql = format!(
            "DELETE FROM monitor_samples
             WHERE id IN (
                 SELECT id FROM monitor_samples
                 WHERE granularity = $1 AND recorded_at < now() - interval '{age_sql}'
                 LIMIT 10000
             )"
        );
        for _ in 0..10 {
            let deleted = sqlx::query(sqlx::AssertSqlSafe(batch_sql.clone()))
                .bind(gran)
                .execute(&state.db)
                .await?
                .rows_affected();
            if deleted < 10_000 {
                break;
            }
        }
    }

    sqlx::query(
        "DELETE FROM monitor_incidents
         WHERE id IN (
             SELECT id FROM monitor_incidents
             WHERE status = 'resolved'
               AND COALESCE(resolved_at, triggered_at) < now() - interval '90 days'
             LIMIT 5000
         )",
    )
    .execute(&state.db)
    .await?;

    Ok(())
}
