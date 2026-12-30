//! Async API client for OarChat Beacon native server monitoring.
//! Connects cleanly to `/v1/workspaces/{ws}/monitor/*` and `/v1/monitor/*` in live mode,
//! and operates seamlessly on deterministic fixture state in offline / sandbox mode.

use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::monitor_state::{MonitorModal, MonitorSection, build_demo_node_detail};
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use chrono::{Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    BatchAckMonitorIncidentsRequest, BatchAckMonitorIncidentsResponse,
    CreateMonitorAlertRuleRequest, CreateMonitorNodeRequest, CreateMonitorNodeResponse,
    CreateMonitorProbeRequest, MessageDto, MonitorAlertRuleDto, MonitorAlertsResponse,
    MonitorFleetOverviewResponse, MonitorIncidentActionRequest, MonitorIncidentDto,
    MonitorNodeDetailResponse, MonitorNodeSummaryDto, MonitorProbeDto,
    RotateMonitorNodeTokenResponse, ShareMonitorCardRequest, UpdateMonitorAlertRuleRequest,
    UpdateMonitorNodeRequest,
};
use oarchat_theme::OpsToastTone;
use serde_json::json;
use uuid::Uuid;

fn next_seq(sig: Signal<u64>) -> u64 {
    let mut next = 0u64;
    sig.update(|n| {
        *n = n.wrapping_add(1);
        next = *n;
    });
    next
}

pub(crate) fn recompute_overview_summary(ov: &mut MonitorFleetOverviewResponse) {
    ov.total_count = ov.nodes.len() as u32;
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

    for n in &ov.nodes {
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

    ov.online_count = online_count;
    ov.warn_count = warn_count;
    ov.offline_count = offline_count;
    ov.avg_cpu_pct = if active_nodes > 0 {
        (cpu_sum / f64::from(active_nodes) * 10.0).round() / 10.0
    } else {
        0.0
    };
    ov.avg_ram_pct = if active_nodes > 0 {
        (ram_sum / f64::from(active_nodes) * 10.0).round() / 10.0
    } else {
        0.0
    };
    ov.max_disk_pct = (max_disk_pct * 10.0).round() / 10.0;
    ov.total_ram_gb = (total_ram_gb * 10.0).round() / 10.0;
    ov.used_ram_gb = (used_ram_gb * 10.0).round() / 10.0;
    ov.total_net_in_mbps = (total_net_in * 10.0).round() / 10.0;
    ov.total_net_out_mbps = (total_net_out * 10.0).round() / 10.0;
    ov.total_containers = total_containers;
    ov.avg_latency_ms = if lat_cnt > 0 {
        Some((lat_sum / f64::from(lat_cnt) * 10.0).round() / 10.0)
    } else {
        None
    };
}

fn same_ws_session(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen
        && store.current_workspace_generation_untracked() == wgen
        && store.active_workspace_id.get_untracked() == ws_id
}

const MONITOR_POLL_INTERVAL_SECS: u64 = 10;
const MONITOR_REENTRY_STALE_MS: i64 = 5_000;

fn is_beacon_surface_visible(store: ClientStore) -> bool {
    (store.rail_view.get_untracked() == RailView::Apps
        && store.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Beacon))
        || store.monitor.mobile_node_open.get_untracked()
}

/// Ensures at most one 10-second live refresh loop runs per generation (`poller_seq`) ONLY while
/// Beacon is open in `live_mode`, and terminates older coroutines immediately across workspace
/// switches (`reset()`), Guest downgrades (`clear_for_guest_downgrade()`), or view navigation.
pub fn ensure_monitor_poller(store: ClientStore) {
    if !store.live_mode.get_untracked() || store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.poller_active_seq.get_untracked() == Some(mon.poller_seq.get_untracked()) {
        return;
    }
    let my_seq = next_seq(mon.poller_seq);
    mon.poller_active_seq.set(Some(my_seq));
    let sgen = current_session_generation();

    spawn_app(async move {
        loop {
            timer(std::time::Duration::from_secs(MONITOR_POLL_INTERVAL_SECS)).await;
            if mon.poller_seq.get_untracked() != my_seq {
                if mon.poller_active_seq.get_untracked() == Some(my_seq) {
                    mon.poller_active_seq.set(None);
                }
                break;
            }
            if current_session_generation() != sgen
                || !store.live_mode.get_untracked()
                || store.is_workspace_guest_untracked()
                || !is_beacon_surface_visible(store)
            {
                if mon.poller_active_seq.get_untracked() == Some(my_seq) {
                    mon.poller_active_seq.set(None);
                }
                break;
            }
            if !mon.loading.get_untracked() && !mon.busy.get_untracked() {
                hydrate_monitor_inner(store, true, false, false);
            }
        }
    });
}

pub fn hydrate_monitor(store: ClientStore, force: bool) {
    hydrate_monitor_inner(store, force, force, false);
}

pub fn refresh_monitor_manual(store: ClientStore) {
    hydrate_monitor_inner(store, true, true, true);
}

fn hydrate_monitor_inner(
    store: ClientStore,
    force: bool,
    clear_existing_error: bool,
    toast_on_success: bool,
) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let mon = store.monitor;
    if !store.live_mode.get_untracked() {
        if !force && mon.hydrated_workspace_id.get_untracked() == Some(ws_id) {
            return;
        }
        mon.seed_demo_data(ws_id);
        if toast_on_success {
            store.show_toast(store.tr("beaconToastRefreshed"), OpsToastTone::Info);
        }
        return;
    }
    if !store.is_live_connected_untracked() {
        return;
    }

    ensure_monitor_poller(store);

    let now_ms = Utc::now().timestamp_millis();
    if !force && mon.hydrated_workspace_id.get_untracked() == Some(ws_id) {
        let fresh = (now_ms - mon.last_synced_ms.get_untracked()) < MONITOR_REENTRY_STALE_MS;
        if fresh || mon.loading.get_untracked() {
            return;
        }
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(mon.hydrate_seq);
    batch(|| {
        mon.loading.set(true);
        if clear_existing_error || mon.overview.with_untracked(Option::is_none) {
            mon.error_msg.set(None);
        }
    });

    spawn_app(async move {
        let ov_path = format!("/v1/workspaces/{ws_id}/monitor/overview");
        match authed_request_typed::<MonitorFleetOverviewResponse>(store, "GET", &ov_path, None)
            .await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.loading.set(false);
                    return;
                }
                let first_id = resp.nodes.first().map(|n| n.id.clone());
                let cur_id = mon.active_node_id.get_untracked();
                // Do not clobber a newly-opened / deep-linked node whose detail fetch is in flight.
                let preserve_cur = cur_id.as_ref().is_some_and(|id| {
                    resp.nodes.iter().any(|n| &n.id == id) || mon.detail_loading.get_untracked()
                });
                let next_id = if preserve_cur { cur_id } else { first_id };
                let stale_detail = mon.node_detail.with_untracked(|det| {
                    det.as_ref()
                        .is_some_and(|d| next_id.as_deref() != Some(d.node.id.as_str()))
                });
                let synced_ms = Utc::now().timestamp_millis();
                batch(|| {
                    mon.overview.set(Some(resp));
                    mon.active_node_id.set(next_id.clone());
                    if stale_detail {
                        mon.node_detail.set(None);
                        mon.detail_error.set(None);
                    }
                    mon.hydrated_workspace_id.set(Some(ws_id));
                    mon.last_synced_ms.set(synced_ms);
                    mon.loading.set(false);
                    mon.error_msg.set(None);
                });
                if toast_on_success {
                    store.show_toast(store.tr("beaconToastRefreshed"), OpsToastTone::Info);
                }
                fetch_alerts(store);
                if let Some(nid) = next_id
                    && (mon.section.get_untracked() == MonitorSection::NodeDetail
                        || mon.mobile_node_open.get_untracked())
                {
                    fetch_node_detail(store, nid);
                }
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.loading.set(false);
                    return;
                }
                let msg = err.localized(store.locale.get_untracked());
                let is_silent_background_poll = !clear_existing_error && !toast_on_success;
                let has_cached_overview = mon.overview.with_untracked(Option::is_some);
                batch(|| {
                    mon.loading.set(false);
                    if !is_silent_background_poll || !has_cached_overview {
                        mon.error_msg.set(Some(msg));
                    }
                });
            }
        }
    });
}

pub fn fetch_node_detail(store: ClientStore, node_id: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    let period = mon.period.get_untracked();
    if !store.live_mode.get_untracked() {
        let latest_summary = mon.overview.with_untracked(|ov| {
            ov.as_ref()
                .and_then(|o| o.nodes.iter().find(|n| n.id == node_id).cloned())
        });
        let existing_matches = mon.node_detail.with_untracked(|det| {
            det.as_ref()
                .is_some_and(|d| d.node.id == node_id && d.period == period)
        });
        if existing_matches {
            batch(|| {
                if let Some(summary) = latest_summary {
                    mon.node_detail.update(|det| {
                        if let Some(d) = det {
                            d.node = summary;
                        }
                    });
                }
                mon.detail_loading.set(false);
                mon.detail_error.set(None);
            });
            return;
        }
        let demo = latest_summary.map(|node| build_demo_node_detail(&node, &period));
        batch(|| {
            mon.detail_loading.set(false);
            mon.detail_error.set(None);
            mon.node_detail.set(demo);
        });
        return;
    }
    if !store.is_live_connected_untracked() {
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(mon.detail_seq);
    let is_different_node = mon
        .node_detail
        .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id != node_id));
    batch(|| {
        if is_different_node {
            mon.node_detail.set(None);
        }
        mon.detail_loading.set(true);
        mon.detail_error.set(None);
    });

    spawn_app(async move {
        let path = format!("/v1/monitor/nodes/{node_id}?period={period}");
        match authed_request_typed::<MonitorNodeDetailResponse>(store, "GET", &path, None).await {
            Ok(detail) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.detail_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.detail_loading.set(false);
                    return;
                }
                batch(|| {
                    mon.node_detail.set(Some(detail));
                    mon.detail_loading.set(false);
                    mon.detail_error.set(None);
                });
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.detail_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.detail_loading.set(false);
                    return;
                }
                let msg = err.localized(store.locale.get_untracked());
                batch(|| {
                    mon.detail_loading.set(false);
                    mon.detail_error.set(Some(msg));
                });
            }
        }
    });
}

pub fn fetch_alerts(store: ClientStore) {
    if store.is_workspace_guest_untracked()
        || !store.live_mode.get_untracked()
        || !store.is_live_connected_untracked()
    {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let mon = store.monitor;
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(mon.alerts_seq);
    batch(|| {
        mon.alerts_loading.set(true);
        mon.alerts_error.set(None);
    });

    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/monitor/alerts");
        match authed_request_typed::<MonitorAlertsResponse>(store, "GET", &path, None).await {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.alerts_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.alerts_loading.set(false);
                    return;
                }
                batch(|| {
                    mon.incidents.set(resp.incidents);
                    mon.rules.set(resp.rules);
                    mon.alerts_loaded.set(true);
                    mon.alerts_loading.set(false);
                    mon.alerts_error.set(None);
                });
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.alerts_seq.get_untracked() != seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.alerts_loading.set(false);
                    return;
                }
                let msg = err.localized(store.locale.get_untracked());
                batch(|| {
                    mon.alerts_loading.set(false);
                    mon.alerts_error.set(Some(msg));
                });
            }
        }
    });
}

pub(crate) fn smart_offline_period_for_age(
    age_secs: i64,
    current_period: &str,
) -> Option<&'static str> {
    let cur_limit = match current_period {
        "1h" => 50 * 60,
        "6h" => 330 * 60,
        "24h" => 23 * 3600,
        "7d" => 156 * 3600,
        _ => return None,
    };
    if age_secs <= cur_limit {
        return None;
    }
    let recommended = if age_secs <= 5 * 3600 {
        "6h"
    } else if age_secs <= 22 * 3600 {
        "24h"
    } else if age_secs <= 6 * 86_400 {
        "7d"
    } else {
        "30d"
    };
    (recommended != current_period).then_some(recommended)
}

pub fn open_node_detail(store: ClientStore, node_id: String, mobile_push: bool) {
    let mon = store.monitor;
    let switching_node = mon
        .node_detail
        .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id != node_id));
    let auto_period = mon.overview.with_untracked(|ov| {
        let node = ov.as_ref()?.nodes.iter().find(|n| n.id == node_id)?;
        if node.status != "offline" {
            return None;
        }
        let last_seen = node.last_seen_at?;
        let age_secs = (Utc::now() - last_seen).num_seconds().max(0);
        let cur = mon.period.get_untracked();
        smart_offline_period_for_age(age_secs, &cur)
    });
    batch(|| {
        mon.active_node_id.set(Some(node_id.clone()));
        if switching_node {
            mon.node_detail.set(None);
            mon.docker_abnormal_only.set(false);
            mon.mobile_specs_expanded.set(false);
        }
        if let Some(next_p) = auto_period {
            mon.period.set(next_p.to_string());
            mon.auto_period_hint.set(true);
        } else {
            mon.auto_period_hint.set(false);
        }
        mon.detail_error.set(None);
        mon.chart_hover_idx.set(None);
        mon.dismiss_popovers();
        if mobile_push {
            mon.mobile_node_open.set(true);
        } else {
            mon.section.set(MonitorSection::NodeDetail);
        }
    });
    fetch_node_detail(store, node_id);
}

pub fn create_node(store: ClientStore) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked()
        || (mon.modal.get_untracked() == MonitorModal::AddNode
            && mon.created_token_once.with_untracked(Option::is_some))
    {
        return;
    }
    let name = mon.add_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let region = mon.add_region.get_untracked().trim().to_string();
    let group_key = mon.add_group_key.get_untracked();
    let alert_channel_id = mon.add_alert_channel_id.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let create_seq = next_seq(mon.create_node_seq);

    if !store.live_mode.get_untracked() {
        let now = Utc::now();
        let node_id = format!("node-demo-{}", Uuid::new_v4().simple());
        let demo_node = MonitorNodeSummaryDto {
            id: node_id.clone(),
            workspace_id: ws_id,
            name: name.clone(),
            region: if region.is_empty() {
                "Tokyo · AP-NE1".to_string()
            } else {
                region
            },
            group_label: match group_key.as_str() {
                "prod" => "Production",
                "db" => "Database",
                "edge" => "Edge",
                _ => "General",
            }
            .to_string(),
            group_key,
            ip_addr: "10.24.0.88".to_string(),
            os_name: "Ubuntu 24.04 LTS".to_string(),
            cpu_model: "AMD EPYC".to_string(),
            vcpu_count: 8,
            ram_total_gb: 32.0,
            disk_total_gb: 200.0,
            status: "pending".to_string(),
            cpu_pct: 0.0,
            ram_pct: 0.0,
            ram_used_gb: 0.0,
            swap_pct: 0.0,
            disk_pct: 0.0,
            disk_used_gb: 0.0,
            net_in_mbps: 0.0,
            net_out_mbps: 0.0,
            disk_read_mbps: 0.0,
            disk_write_mbps: 0.0,
            load_1: 0.0,
            load_5: 0.0,
            load_15: 0.0,
            temp_c: None,
            uptime_secs: 0,
            latency_ms: None,
            container_count: 0,
            agent_version: "v0.1.0".to_string(),
            alert_channel_id,
            alert_channel_redacted: false,
            muted_until: None,
            last_seen_at: None,
            created_at: now,
            spark_cpu: Vec::new(),
        };
        mon.overview.update(|ov| {
            if let Some(o) = ov {
                o.nodes.push(demo_node);
                recompute_overview_summary(o);
            }
        });
        mon.created_token_once.set(Some((
            name.clone(),
            "ocm_live_demo_9f4e2a8c71b04d3a".to_string(),
            "https://chat.oarchat.dev".to_string(),
        )));
        store.show_toast(
            store.tr_args("beaconToastNodeCreated", &[("name", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let req = CreateMonitorNodeRequest {
            name: name.clone(),
            region,
            group_key,
            alert_channel_id,
        };
        let path = format!("/v1/workspaces/{ws_id}/monitor/nodes");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<CreateMonitorNodeResponse>(store, "POST", &path, body).await {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                let created_name = resp.node.name.clone();
                let same_add_modal = mon.create_node_seq.get_untracked() == create_seq
                    && mon.modal.get_untracked() == MonitorModal::AddNode;
                batch(|| {
                    mon.busy.set(false);
                    if same_add_modal {
                        mon.created_token_once.set(Some((
                            created_name.clone(),
                            resp.agent_token,
                            resp.ingest_base_url,
                        )));
                    }
                });
                store.show_toast(
                    store.tr_args("beaconToastNodeCreated", &[("name", &created_name)]),
                    OpsToastTone::Success,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked()
                        && mon.create_node_seq.get_untracked() == create_seq
                    {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn mute_node_one_hour(store: ClientStore, node_id: String, node_name: String) {
    set_node_mute_minutes(store, node_id, node_name, 60);
}

pub fn unmute_node(store: ClientStore, node_id: String, node_name: String) {
    set_node_mute_minutes(store, node_id, node_name, 0);
}

fn set_node_mute_minutes(
    store: ClientStore,
    node_id: String,
    node_name: String,
    mute_minutes: i64,
) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let toast_key = if mute_minutes > 0 {
        "beaconToastNodeMuted"
    } else {
        "beaconToastNodeUnmuted"
    };
    if !store.live_mode.get_untracked() {
        let next_until = (mute_minutes > 0).then(|| Utc::now() + Duration::minutes(mute_minutes));
        mon.overview.update(|ov| {
            if let Some(o) = ov
                && let Some(n) = o.nodes.iter_mut().find(|x| x.id == node_id)
            {
                n.muted_until = next_until;
            }
        });
        mon.node_detail.update(|det| {
            if let Some(d) = det
                && d.node.id == node_id
            {
                d.node.muted_until = next_until;
            }
        });
        store.show_toast(
            store.tr_args(toast_key, &[("name", &node_name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let req = UpdateMonitorNodeRequest {
            name: None,
            region: None,
            group_key: None,
            alert_channel_id: None,
            mute_minutes: Some(mute_minutes),
        };
        let path = format!("/v1/monitor/nodes/{node_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MonitorNodeSummaryDto>(store, "PATCH", &path, body).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                store.show_toast(
                    store.tr_args(toast_key, &[("name", &node_name)]),
                    OpsToastTone::Success,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn update_node(store: ClientStore, node_id: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let name = mon.edit_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let region = mon.edit_region.get_untracked().trim().to_string();
    let group_key = mon.edit_group_key.get_untracked();
    let alert_channel_id = mon.edit_alert_channel_id.get_untracked();
    let ch_changed = mon.edit_alert_channel_touched.get_untracked()
        || alert_channel_id != mon.edit_alert_channel_initial.get_untracked();
    let group_label = match group_key.as_str() {
        "prod" => "Production",
        "db" => "Database",
        "edge" => "Edge",
        _ => "General",
    }
    .to_string();

    if !store.live_mode.get_untracked() {
        mon.overview.update(|ov| {
            if let Some(o) = ov
                && let Some(n) = o.nodes.iter_mut().find(|x| x.id == node_id)
            {
                n.name = name.clone();
                n.region = region.clone();
                n.group_key = group_key.clone();
                n.group_label = group_label.clone();
                if ch_changed {
                    n.alert_channel_id = alert_channel_id;
                    n.alert_channel_redacted = false;
                }
            }
        });
        mon.node_detail.update(|det| {
            if let Some(d) = det
                && d.node.id == node_id
            {
                d.node.name = name.clone();
                d.node.region = region;
                d.node.group_key = group_key;
                d.node.group_label = group_label;
                if ch_changed {
                    d.node.alert_channel_id = alert_channel_id;
                    d.node.alert_channel_redacted = false;
                }
            }
        });
        mon.close_modal();
        store.show_toast(
            store.tr_args("beaconToastNodeUpdated", &[("name", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let req = UpdateMonitorNodeRequest {
            name: Some(name.clone()),
            region: Some(region),
            group_key: Some(group_key),
            alert_channel_id: ch_changed.then_some(alert_channel_id),
            mute_minutes: None,
        };
        let path = format!("/v1/monitor/nodes/{node_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MonitorNodeSummaryDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                let updated_name = updated.name.clone();
                mon.close_modal();
                store.show_toast(
                    store.tr_args("beaconToastNodeUpdated", &[("name", &updated_name)]),
                    OpsToastTone::Success,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn rotate_node_token(store: ClientStore, node_id: String, node_name: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked()
        || (mon.modal.get_untracked() == MonitorModal::AddNode
            && mon.created_token_once.with_untracked(Option::is_some))
    {
        return;
    }
    if !store.live_mode.get_untracked() {
        batch(|| {
            mon.token_modal_is_rotation.set(true);
            mon.created_token_once.set(Some((
                node_name,
                "ocm_live_rotated_demo_7721a9".to_string(),
                "https://chat.oarchat.dev".to_string(),
            )));
            mon.modal.set(MonitorModal::AddNode);
        });
        store.show_toast(store.tr("beaconToastTokenRotated"), OpsToastTone::Success);
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(mon.rotate_token_seq);
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/monitor/nodes/{node_id}/rotate-token");
        match authed_request_typed::<RotateMonitorNodeTokenResponse>(store, "POST", &path, None)
            .await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id) {
                    return;
                }
                let busy_matches = mon.busy_seq.get_untracked() == busy_seq;
                let seq_matches = mon.rotate_token_seq.get_untracked() == seq;
                if store.is_workspace_guest_untracked() || !seq_matches {
                    if busy_matches {
                        mon.busy.set(false);
                    }
                    return;
                }
                let clobbers_open_secret = mon.modal.get_untracked() == MonitorModal::AddNode
                    && mon.created_token_once.with_untracked(Option::is_some);
                batch(|| {
                    if busy_matches {
                        mon.busy.set(false);
                    }
                    if !clobbers_open_secret {
                        mon.token_modal_is_rotation.set(true);
                        mon.created_token_once.set(Some((
                            node_name,
                            resp.agent_token,
                            resp.ingest_base_url,
                        )));
                        mon.modal.set(MonitorModal::AddNode);
                    }
                });
                store.show_toast(store.tr("beaconToastTokenRotated"), OpsToastTone::Success);
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id) {
                    return;
                }
                if mon.busy_seq.get_untracked() == busy_seq {
                    mon.busy.set(false);
                }
                if !store.is_workspace_guest_untracked()
                    && mon.rotate_token_seq.get_untracked() == seq
                {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn delete_node(store: ClientStore, node_id: String, node_name: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        let period = mon.period.get_untracked();
        mon.incidents.update(|list| {
            list.retain(|i| i.node_id != node_id);
        });
        let remaining_open = mon
            .incidents
            .with_untracked(|list| list.iter().filter(|i| i.status == "open").count() as u32);
        let mut next_node: Option<MonitorNodeSummaryDto> = None;
        let mut active_still_exists = false;
        let cur_active_id = mon.active_node_id.get_untracked();
        mon.overview.update(|ov| {
            if let Some(o) = ov {
                o.nodes.retain(|n| n.id != node_id);
                recompute_overview_summary(o);
                o.active_incident_count = remaining_open;
                active_still_exists = cur_active_id
                    .as_deref()
                    .is_some_and(|id| o.nodes.iter().any(|n| n.id == id));
                next_node = o.nodes.first().cloned();
            }
        });
        let needs_detail_sync = !active_still_exists
            || mon
                .node_detail
                .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id == node_id));
        batch(|| {
            if !active_still_exists {
                mon.active_node_id
                    .set(next_node.as_ref().map(|n| n.id.clone()));
            }
            if needs_detail_sync {
                let target_node = if active_still_exists {
                    let target_id = cur_active_id.as_deref();
                    mon.overview.with_untracked(|ov| {
                        ov.as_ref().and_then(|o| {
                            target_id
                                .and_then(|id| o.nodes.iter().find(|n| n.id == id))
                                .cloned()
                        })
                    })
                } else {
                    next_node.clone()
                };
                mon.node_detail.set(
                    target_node
                        .as_ref()
                        .map(|n| build_demo_node_detail(n, &period)),
                );
                mon.detail_error.set(None);
            }
            mon.close_modal();
            mon.mobile_node_open.set(false);
            mon.section.set(MonitorSection::Fleet);
        });
        store.show_toast(
            store.tr_args("beaconToastNodeDeleted", &[("name", &node_name)]),
            OpsToastTone::Info,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let path = format!("/v1/monitor/nodes/{node_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                let mut next_first_id: Option<String> = None;
                let cur_active = mon.active_node_id.get_untracked();
                mon.overview.update(|ov| {
                    if let Some(o) = ov {
                        o.nodes.retain(|n| n.id != node_id);
                        recompute_overview_summary(o);
                        next_first_id = o.nodes.first().map(|n| n.id.clone());
                    }
                });
                batch(|| {
                    if cur_active.as_deref() == Some(node_id.as_str()) {
                        mon.active_node_id.set(next_first_id);
                    }
                    if mon
                        .node_detail
                        .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id == node_id))
                    {
                        mon.node_detail.set(None);
                        mon.detail_error.set(None);
                    }
                    mon.busy.set(false);
                    mon.close_modal();
                    mon.mobile_node_open.set(false);
                    mon.section.set(MonitorSection::Fleet);
                });
                store.show_toast(
                    store.tr_args("beaconToastNodeDeleted", &[("name", &node_name)]),
                    OpsToastTone::Info,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

fn incident_action_toast_key(action: &str) -> &'static str {
    match action {
        "unack" => "beaconToastIncidentReopened",
        "mute" => "beaconToastIncidentMuted",
        "unmute" => "beaconToastIncidentUnmuted",
        "resolve" => "beaconToastIncidentResolved",
        _ => "beaconToastIncidentAcked",
    }
}

pub fn act_on_incident(store: ClientStore, incident_id: String, action: &'static str) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let toast_key = incident_action_toast_key(action);
    if !store.live_mode.get_untracked() {
        mon.incidents.update(|list| {
            if let Some(inc) = list.iter_mut().find(|i| i.id == incident_id) {
                match action {
                    "ack" => {
                        inc.status = "acked".to_string();
                        inc.muted_until = None;
                    }
                    "unack" => {
                        inc.status = "open".to_string();
                        inc.acked_by = None;
                        inc.acked_by_name = None;
                        inc.acked_at = None;
                        inc.muted_until = None;
                    }
                    "unmute" => {
                        inc.status = "open".to_string();
                        inc.acked_by = None;
                        inc.acked_by_name = None;
                        inc.acked_at = None;
                        inc.muted_until = None;
                    }
                    "mute" => {
                        inc.status = "muted".to_string();
                        inc.muted_until = Some(Utc::now() + Duration::hours(1));
                    }
                    "resolve" => inc.status = "resolved".to_string(),
                    _ => {}
                }
            }
            list.retain(|i| i.status != "resolved");
        });
        store.show_toast(store.tr(toast_key), OpsToastTone::Success);
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let req = MonitorIncidentActionRequest {
            action: action.to_string(),
            mute_minutes: (action == "mute").then_some(60),
        };
        let path = format!("/v1/monitor/incidents/{incident_id}/action");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MonitorIncidentDto>(store, "POST", &path, body).await {
            Ok(updated) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                batch(|| {
                    mon.busy.set(false);
                    mon.incidents.update(|list| {
                        if updated.status == "resolved" {
                            list.retain(|i| i.id != updated.id);
                        } else if let Some(slot) = list.iter_mut().find(|i| i.id == updated.id) {
                            *slot = updated;
                        }
                    });
                });
                store.show_toast(store.tr(toast_key), OpsToastTone::Success);
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn ack_all_open_incidents(store: ClientStore, node_id_filter: Option<String>) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let open_ids: Vec<String> = mon.incidents.with_untracked(|list| {
        list.iter()
            .filter(|i| {
                i.status == "open" && node_id_filter.as_deref().is_none_or(|nid| i.node_id == nid)
            })
            .map(|i| i.id.clone())
            .collect()
    });
    if open_ids.is_empty() {
        return;
    }
    let total = open_ids.len();

    if !store.live_mode.get_untracked() {
        let mut remaining_open = 0u32;
        batch(|| {
            mon.incidents.update(|list| {
                for inc in list.iter_mut() {
                    if inc.status == "open"
                        && node_id_filter
                            .as_deref()
                            .is_none_or(|nid| inc.node_id == nid)
                    {
                        inc.status = "acked".to_string();
                        inc.muted_until = None;
                    }
                    if inc.status == "open" {
                        remaining_open += 1;
                    }
                }
            });
            mon.overview.update(|ov| {
                if let Some(o) = ov {
                    o.active_incident_count = remaining_open;
                }
            });
        });
        store.show_toast(
            store.tr_args("beaconToastAckAll", &[("count", &total.to_string())]),
            OpsToastTone::Success,
        );
        return;
    }

    if !store.is_live_connected_untracked() {
        if store.is_live_restoring_untracked() {
            store.toast_restoring_or_offline();
        } else {
            store.toast_warn("errNetwork");
        }
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let req = BatchAckMonitorIncidentsRequest {
            node_id: node_id_filter.clone(),
        };
        let path = format!("/v1/workspaces/{ws_id}/monitor/incidents/ack-all");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<BatchAckMonitorIncidentsResponse>(store, "POST", &path, body)
            .await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                let acked_count = if resp.acked_count > 0 {
                    resp.acked_count
                } else {
                    total as u32
                };
                batch(|| {
                    mon.busy.set(false);
                    mon.incidents.update(|list| {
                        for inc in list.iter_mut() {
                            if inc.status == "open"
                                && node_id_filter
                                    .as_deref()
                                    .is_none_or(|nid| inc.node_id == nid)
                            {
                                inc.status = "acked".to_string();
                                inc.muted_until = None;
                            }
                        }
                    });
                    mon.overview.update(|ov| {
                        if let Some(o) = ov {
                            o.active_incident_count = resp.active_incident_count;
                        }
                    });
                });
                store.show_toast(
                    store.tr_args("beaconToastAckAll", &[("count", &acked_count.to_string())]),
                    OpsToastTone::Success,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if !store.is_workspace_guest_untracked() {
                    store.show_toast(
                        err.localized(store.locale.get_untracked()),
                        OpsToastTone::Error,
                    );
                }
            }
        }
    });
}

pub fn toggle_alert_rule(store: ClientStore, rule_id: String, enabled: bool) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if store.live_mode.get_untracked() && mon.busy.get_untracked() {
        mon.rules.update(|_| {});
        return;
    }
    mon.rules.update(|list| {
        if let Some(r) = list.iter_mut().find(|x| x.id == rule_id) {
            r.enabled = enabled;
        }
    });
    if !store.live_mode.get_untracked() {
        if !enabled {
            mon.incidents
                .update(|list| list.retain(|i| i.rule_id.as_deref() != Some(rule_id.as_str())));
        }
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let req = UpdateMonitorAlertRuleRequest {
            name: None,
            threshold: None,
            duration_secs: None,
            severity: None,
            channel_id: None,
            enabled: Some(enabled),
            cooldown_secs: None,
        };
        let path = format!("/v1/monitor/rules/{rule_id}");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MonitorAlertRuleDto>(store, "PATCH", &path, body).await {
            Ok(updated) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                batch(|| {
                    mon.busy.set(false);
                    mon.rules.update(|list| {
                        if let Some(r) = list.iter_mut().find(|x| x.id == updated.id) {
                            *r = updated;
                        }
                    });
                    if !enabled {
                        mon.incidents.update(|list| {
                            list.retain(|i| i.rule_id.as_deref() != Some(rule_id.as_str()));
                        });
                    }
                });
                if !enabled {
                    hydrate_monitor(store, true);
                }
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                if store.is_workspace_guest_untracked() {
                    mon.busy.set(false);
                    return;
                }
                let msg = err.localized(store.locale.get_untracked());
                batch(|| {
                    mon.busy.set(false);
                    mon.rules.update(|list| {
                        if let Some(r) = list.iter_mut().find(|x| x.id == rule_id) {
                            r.enabled = !enabled;
                        }
                    });
                });
                store.show_toast(msg, OpsToastTone::Error);
                fetch_alerts(store);
            }
        }
    });
}

pub fn add_probe(store: ClientStore, node_id: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let name = mon.probe_name.get_untracked().trim().to_string();
    let target = mon.probe_target.get_untracked().trim().to_string();
    let probe_kind = mon.probe_kind.get_untracked();
    if name.is_empty() || target.is_empty() {
        return;
    }

    if !store.live_mode.get_untracked() {
        let created_name = name.clone();
        mon.node_detail.update(|det| {
            if let Some(d) = det {
                d.probes.push(MonitorProbeDto {
                    id: format!("probe-demo-{}", Uuid::new_v4().simple()),
                    name,
                    target,
                    probe_kind,
                    latency_ms: None,
                    uptime_pct: 0.0,
                    ssl_days_left: None,
                    status: "pending".to_string(),
                    bars: Vec::new(),
                });
            }
        });
        mon.close_modal();
        store.show_toast(
            store.tr_args("beaconToastProbeAdded", &[("name", &created_name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let created_name = name.clone();
        let req = CreateMonitorProbeRequest {
            name,
            target,
            probe_kind,
        };
        let path = format!("/v1/monitor/nodes/{node_id}/probes");
        let body = serde_json::to_value(req).ok();
        match authed_request_typed::<MonitorProbeDto>(store, "POST", &path, body).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                mon.close_modal();
                store.show_toast(
                    store.tr_args("beaconToastProbeAdded", &[("name", &created_name)]),
                    OpsToastTone::Success,
                );
                fetch_node_detail(store, node_id);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn delete_probe(store: ClientStore, node_id: String, probe_id: String, probe_name: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        mon.node_detail.update(|det| {
            if let Some(d) = det {
                d.probes.retain(|p| p.id != probe_id);
            }
        });
        mon.close_modal();
        store.show_toast(
            store.tr_args("beaconToastProbeDeleted", &[("name", &probe_name)]),
            OpsToastTone::Info,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/monitor/probes/{probe_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                mon.close_modal();
                store.show_toast(
                    store.tr_args("beaconToastProbeDeleted", &[("name", &probe_name)]),
                    OpsToastTone::Info,
                );
                // `hydrate_monitor(store, true)` automatically re-fetches active node detail
                // when NodeDetail or MobileNodeScreen is open, avoiding a duplicate request.
                if mon.section.get_untracked() != MonitorSection::NodeDetail
                    && !mon.mobile_node_open.get_untracked()
                {
                    fetch_node_detail(store, node_id);
                }
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

fn is_valid_rule_threshold(metric_kind: &str, threshold: f64) -> bool {
    if !threshold.is_finite() {
        return false;
    }
    match metric_kind.trim().to_ascii_lowercase().as_str() {
        "cpu" | "ram" | "disk" => (0.1..=100.0).contains(&threshold),
        "offline" => (1.0..=86_400.0).contains(&threshold),
        "probe_down" => {
            (1.0..=24.0).contains(&threshold) && (1.0..=24.0).contains(&threshold.round())
        }
        "container_restart" => (1.0..=500.0).contains(&threshold),
        "ssl_expiry" => (0.0..=3650.0).contains(&threshold),
        _ => false,
    }
}

fn parse_rule_secs(raw: &str, default_when_empty: i32) -> Option<i32> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Some(default_when_empty);
    }
    trimmed
        .parse::<i32>()
        .ok()
        .filter(|v| (0..=86_400).contains(v))
}

pub fn save_alert_rule(store: ClientStore, rule_id: Option<String>) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let name = mon.rule_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    let show_invalid_rule_toast = || {
        store.show_toast(
            oarchat_i18n::api_error_text::api_error_text(
                store.locale.get_untracked(),
                "monitor_rule_threshold_invalid",
                None,
            ),
            OpsToastTone::Error,
        );
    };
    let metric_kind = mon.rule_metric_kind.get_untracked();
    let Some(threshold) = mon
        .rule_threshold
        .get_untracked()
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|&v| is_valid_rule_threshold(&metric_kind, v))
    else {
        show_invalid_rule_toast();
        return;
    };
    let Some(duration_secs) = parse_rule_secs(&mon.rule_duration_secs.get_untracked(), 0) else {
        show_invalid_rule_toast();
        return;
    };
    let Some(cooldown_secs) = parse_rule_secs(&mon.rule_cooldown_secs.get_untracked(), 900) else {
        show_invalid_rule_toast();
        return;
    };
    let severity = mon.rule_severity.get_untracked();
    let channel_id = mon.rule_channel_id.get_untracked();
    let ch_changed = mon.rule_channel_touched.get_untracked()
        || channel_id != mon.rule_channel_initial.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();

    if !store.live_mode.get_untracked() {
        let channel_name = channel_id.and_then(|cid| {
            store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
        });
        if let Some(ref rid) = rule_id {
            mon.rules.update(|list| {
                if let Some(r) = list.iter_mut().find(|x| &x.id == rid) {
                    r.name = name.clone();
                    r.threshold = threshold;
                    r.duration_secs = duration_secs;
                    r.cooldown_secs = cooldown_secs;
                    r.severity = severity;
                    if ch_changed {
                        r.channel_id = channel_id;
                        r.channel_name = channel_name;
                        r.channel_redacted = false;
                    }
                }
            });
        } else {
            mon.rules.update(|list| {
                list.push(MonitorAlertRuleDto {
                    id: format!("mrule-demo-{}", Uuid::new_v4().simple()),
                    workspace_id: ws_id,
                    name: name.clone(),
                    metric_kind,
                    threshold,
                    duration_secs,
                    severity,
                    channel_id,
                    channel_name,
                    channel_redacted: false,
                    enabled: true,
                    cooldown_secs,
                });
            });
        }
        mon.close_modal();
        store.show_toast(
            store.tr_args("beaconToastRuleSaved", &[("name", &name)]),
            OpsToastTone::Success,
        );
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);

    spawn_app(async move {
        let (method, path, body) = if let Some(rid) = rule_id {
            let req = UpdateMonitorAlertRuleRequest {
                name: Some(name.clone()),
                threshold: Some(threshold),
                duration_secs: Some(duration_secs),
                severity: Some(severity),
                channel_id: ch_changed.then_some(channel_id),
                enabled: None,
                cooldown_secs: Some(cooldown_secs),
            };
            (
                "PATCH",
                format!("/v1/monitor/rules/{rid}"),
                serde_json::to_value(req).ok(),
            )
        } else {
            let req = CreateMonitorAlertRuleRequest {
                name: name.clone(),
                metric_kind,
                threshold,
                duration_secs,
                severity,
                channel_id,
                enabled: Some(true),
                cooldown_secs: Some(cooldown_secs),
            };
            (
                "POST",
                format!("/v1/workspaces/{ws_id}/monitor/rules"),
                serde_json::to_value(req).ok(),
            )
        };
        match authed_request_typed::<MonitorAlertRuleDto>(store, method, &path, body).await {
            Ok(saved) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                let saved_name = saved.name.clone();
                mon.rules.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == saved.id) {
                        *slot = saved;
                    } else {
                        list.push(saved);
                    }
                });
                mon.close_modal();
                store.show_toast(
                    store.tr_args("beaconToastRuleSaved", &[("name", &saved_name)]),
                    OpsToastTone::Success,
                );
                fetch_alerts(store);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn delete_alert_rule(store: ClientStore, rule_id: String, rule_name: String) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        mon.rules.update(|list| list.retain(|r| r.id != rule_id));
        mon.incidents
            .update(|list| list.retain(|i| i.rule_id.as_deref() != Some(rule_id.as_str())));
        mon.close_modal();
        store.show_toast(
            store.tr_args("beaconToastRuleDeleted", &[("name", &rule_name)]),
            OpsToastTone::Info,
        );
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/monitor/rules/{rule_id}");
        match authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                mon.rules.update(|list| list.retain(|r| r.id != rule_id));
                mon.incidents
                    .update(|list| list.retain(|i| i.rule_id.as_deref() != Some(rule_id.as_str())));
                mon.close_modal();
                store.show_toast(
                    store.tr_args("beaconToastRuleDeleted", &[("name", &rule_name)]),
                    OpsToastTone::Info,
                );
                hydrate_monitor(store, true);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}

pub fn share_card_to_channel(store: ClientStore, node_id: Option<String>) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    let Some(channel_id) = mon.share_channel_id.get_untracked() else {
        return;
    };
    let note = mon.share_note.get_untracked().trim().to_string();
    let ws_id = store.active_workspace_id.get_untracked();

    if !store.live_mode.get_untracked() {
        mon.close_modal();
        store.show_toast(store.tr("beaconShareSuccessToast"), OpsToastTone::Success);
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
        let card_kind = if node_id.is_some() {
            "snapshot"
        } else {
            "fleet_summary"
        };
        let lang = if store.locale.get_untracked() == oarchat_i18n::Locale::En {
            "en".to_string()
        } else {
            "zh".to_string()
        };
        let req = ShareMonitorCardRequest {
            channel_id,
            node_id,
            card_kind: Some(card_kind.to_string()),
            note: (!note.is_empty()).then_some(note),
            lang: Some(lang),
        };
        let path = format!("/v1/workspaces/{ws_id}/monitor/share-card");
        let body = Some(json!(req));
        match authed_request_typed::<MessageDto>(store, "POST", &path, body).await {
            Ok(_) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || mon.busy_seq.get_untracked() != busy_seq
                {
                    return;
                }
                mon.busy.set(false);
                if store.is_workspace_guest_untracked() {
                    return;
                }
                mon.close_modal();
                store.show_toast(store.tr("beaconShareSuccessToast"), OpsToastTone::Success);
            }
            Err(err) => {
                if same_ws_session(store, sgen, wgen, ws_id)
                    && mon.busy_seq.get_untracked() == busy_seq
                {
                    mon.busy.set(false);
                    if !store.is_workspace_guest_untracked() {
                        store.show_toast(
                            err.localized(store.locale.get_untracked()),
                            OpsToastTone::Error,
                        );
                    }
                }
            }
        }
    });
}
