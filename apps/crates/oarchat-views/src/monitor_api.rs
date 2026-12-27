//! Async API client for OarChat Beacon native server monitoring.
//! Connects cleanly to `/v1/workspaces/{ws}/monitor/*` and `/v1/monitor/*` in live mode,
//! and operates seamlessly on deterministic fixture state in offline / sandbox mode.

use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::monitor_state::{MonitorModal, MonitorSection, build_demo_node_detail};
use crate::state::ClientStore;
use chrono::{Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    CreateMonitorNodeRequest, CreateMonitorNodeResponse, CreateMonitorProbeRequest, MessageDto,
    MonitorAlertRuleDto, MonitorAlertsResponse, MonitorFleetOverviewResponse,
    MonitorIncidentActionRequest, MonitorIncidentDto, MonitorNodeDetailResponse,
    MonitorNodeSummaryDto, MonitorProbeDto, RotateMonitorNodeTokenResponse,
    ShareMonitorCardRequest, UpdateMonitorAlertRuleRequest, UpdateMonitorNodeRequest,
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

pub fn hydrate_monitor(store: ClientStore, force: bool) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let mon = store.monitor;
    if !force && mon.hydrated_workspace_id.get_untracked() == Some(ws_id) {
        return;
    }
    if !store.live_mode.get_untracked() {
        mon.seed_demo_data(ws_id);
        return;
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(mon.hydrate_seq);
    mon.loading.set(true);
    mon.error_msg.set(None);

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
                let next_id = cur_id
                    .filter(|id| resp.nodes.iter().any(|n| &n.id == id))
                    .or(first_id);
                let stale_detail = mon.node_detail.with_untracked(|det| {
                    det.as_ref()
                        .is_some_and(|d| next_id.as_deref() != Some(d.node.id.as_str()))
                });
                batch(|| {
                    mon.overview.set(Some(resp));
                    mon.active_node_id.set(next_id.clone());
                    if stale_detail {
                        mon.node_detail.set(None);
                        mon.detail_error.set(None);
                    }
                    mon.hydrated_workspace_id.set(Some(ws_id));
                    mon.loading.set(false);
                    mon.error_msg.set(None);
                });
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
                batch(|| {
                    mon.loading.set(false);
                    mon.error_msg.set(Some(msg));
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
        let demo = mon.overview.with_untracked(|ov| {
            ov.as_ref()
                .and_then(|o| o.nodes.iter().find(|n| n.id == node_id).cloned())
                .map(|node| build_demo_node_detail(&node, &period))
        });
        batch(|| {
            mon.detail_loading.set(false);
            mon.detail_error.set(None);
            mon.node_detail.set(demo);
        });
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
    if store.is_workspace_guest_untracked() || !store.live_mode.get_untracked() {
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

pub fn open_node_detail(store: ClientStore, node_id: String, mobile_push: bool) {
    let mon = store.monitor;
    let switching_node = mon
        .node_detail
        .with_untracked(|det| det.as_ref().is_some_and(|d| d.node.id != node_id));
    batch(|| {
        mon.active_node_id.set(Some(node_id.clone()));
        if switching_node {
            mon.node_detail.set(None);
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
    if mon.busy.get_untracked() {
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
            group_label: group_key.clone(),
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
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        let until = Utc::now() + Duration::hours(1);
        mon.overview.update(|ov| {
            if let Some(o) = ov
                && let Some(n) = o.nodes.iter_mut().find(|x| x.id == node_id)
            {
                n.muted_until = Some(until);
            }
        });
        store.show_toast(
            store.tr_args("beaconToastNodeMuted", &[("name", &node_name)]),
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
            mute_minutes: Some(60),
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
                    store.tr_args("beaconToastNodeMuted", &[("name", &node_name)]),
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
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        batch(|| {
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
                batch(|| {
                    if busy_matches {
                        mon.busy.set(false);
                    }
                    mon.created_token_once.set(Some((
                        node_name,
                        resp.agent_token,
                        resp.ingest_base_url,
                    )));
                    mon.modal.set(MonitorModal::AddNode);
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

pub fn act_on_incident(store: ClientStore, incident_id: String, action: &'static str) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let mon = store.monitor;
    if mon.busy.get_untracked() {
        return;
    }
    if !store.live_mode.get_untracked() {
        mon.incidents.update(|list| {
            if let Some(inc) = list.iter_mut().find(|i| i.id == incident_id) {
                match action {
                    "ack" => inc.status = "acked".to_string(),
                    "unack" | "unmute" => inc.status = "open".to_string(),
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
        store.show_toast(store.tr("beaconToastIncidentAcked"), OpsToastTone::Success);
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
                store.show_toast(store.tr("beaconToastIncidentAcked"), OpsToastTone::Success);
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
                });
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
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let busy_seq = next_seq(mon.busy_seq);
    mon.busy.set(true);
    spawn_app(async move {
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
        let req = ShareMonitorCardRequest {
            channel_id,
            node_id,
            card_kind: Some("snapshot".to_string()),
            note: (!note.is_empty()).then_some(note),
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
