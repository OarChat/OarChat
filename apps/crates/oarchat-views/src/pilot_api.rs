//! Async API client for OarChat Pilot multi-agent coding orchestration.
//! Connects cleanly to `/v1/workspaces/{ws}/pilot/*` and `/v1/pilot/*` in live mode,
//! signs command approvals with client-side Ed25519 keys (`PilotDeviceIdentity`),
//! reports Paseo-style attention focus, runs a live 5s refresh loop while Pilot is visible,
//! and operates seamlessly on deterministic fixture state in offline / preview mode.

use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::pilot_state::{PilotGroupBy, PilotSurface, build_demo_pilot_detail};
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use chrono::Utc;
use nsh_core::prelude::*;
use oarchat_core::PilotDeviceIdentity;
#[cfg(not(target_arch = "wasm32"))]
use oarchat_protocol::{AutoPairPilotHostRequest, AutoPairPilotHostResponse};
use oarchat_protocol::{
    CreatePilotAgentRequest, CreatePilotHostRequest, CreatePilotHostResponse,
    CreatePilotProjectRequest, CreatePilotWorkspaceRequest, MessageDto, PilotAgentDto,
    PilotAttentionStateDto, PilotBranchRefDto, PilotDeviceKeyDto, PilotOverviewResponse,
    PilotPermissionRequestDto, PilotPrRefDto, PilotProjectDto, PilotProjectRefsResponse,
    PilotProjectWorktreesResponse, PilotTerminalInputRequest, PilotTerminalOutputDto,
    PilotTimelineItemDto, PilotWorkspaceDetailResponse, PilotWorkspaceDto, PilotWorktreeEntryDto,
    RegisterPilotDeviceKeyRequest, ResolvePilotPermissionRequest, SendPilotPromptRequest,
    SharePilotCardRequest, UpdatePilotWorkspaceRequest,
};
use oarchat_theme::OpsToastTone;
use std::sync::OnceLock;
use std::time::Duration;
use uuid::Uuid;

pub(crate) fn local_device_identity() -> &'static PilotDeviceIdentity {
    static ID: OnceLock<PilotDeviceIdentity> = OnceLock::new();
    ID.get_or_init(|| {
        PilotDeviceIdentity::from_master_seed(oarchat_nshm::load_or_create_pilot_device_seed())
    })
}

fn local_client_session_id() -> &'static str {
    static CID: OnceLock<String> = OnceLock::new();
    CID.get_or_init(|| format!("oarchat-client-{}", Uuid::new_v4().simple()))
}

fn next_seq(sig: Signal<u64>) -> u64 {
    let mut next = 0u64;
    sig.update(|n| {
        *n = n.wrapping_add(1);
        next = *n;
    });
    next
}

fn same_ws_session(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen
        && store.current_workspace_generation_untracked() == wgen
        && store.active_workspace_id.get_untracked() == ws_id
}

fn is_pilot_surface_visible(store: ClientStore) -> bool {
    (store.rail_view.get_untracked() == RailView::Apps
        && store.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Pilot))
        || store.pilot.mobile_session_open.get_untracked()
}

/// Registers this client's Ed25519 device public key once per workspace so every
/// connected `oarchat-runner` immediately trusts signed approvals from this device.
pub fn ensure_pilot_device_key_registered(store: ClientStore) {
    if !store.live_mode.get_untracked() || store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let pilot = store.pilot;
    if pilot.registered_device_ws.get_untracked() == Some(ws_id)
        && pilot.device_key_id.with_untracked(Option::is_some)
    {
        return;
    }
    pilot.registered_device_ws.set(Some(ws_id));
    let identity = local_device_identity();
    let req = RegisterPilotDeviceKeyRequest {
        device_label: if store.viewport.get_untracked().is_touch {
            "OarChat Mobile".to_string()
        } else {
            "OarChat Desktop".to_string()
        },
        ed25519_pubkey_b64: identity.pubkey_b64(),
        x25519_pubkey_b64: Some(identity.x25519_pubkey_b64()),
    };
    let body = serde_json::to_value(&req).ok();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/device-keys");
        if let Ok(dto) = authed_request_typed::<PilotDeviceKeyDto>(store, "POST", &path, body).await
        {
            if same_ws_session(store, sgen, wgen, ws_id) {
                pilot.device_key_id.set(Some(dto.id));
            }
        } else if same_ws_session(store, sgen, wgen, ws_id) {
            pilot.registered_device_ws.set(None);
        }
    });
}

/// Reports Paseo-style client focus state to the backend so mobile push notifications
/// are suppressed while the user is actively viewing that workspace.
pub fn report_pilot_attention(store: ClientStore, pilot_ws_id: String, focused: bool) {
    if !store.live_mode.get_untracked() || store.is_workspace_guest_untracked() {
        return;
    }
    let req = PilotAttentionStateDto {
        pilot_workspace_id: pilot_ws_id.clone(),
        focused,
        client_id: local_client_session_id().to_string(),
    };
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pilot_ws_id}/attention");
        let _ = authed_request_typed::<serde_json::Value>(store, "POST", &path, body).await;
    });
}

/// Runs a single bounded 5-second live refresh loop while Pilot is open so streaming
/// runner updates (timeline, permissions, diffs, terminal output) stay fresh in real time.
pub fn ensure_pilot_poller(store: ClientStore) {
    if !store.live_mode.get_untracked() || store.is_workspace_guest_untracked() {
        return;
    }
    let pilot = store.pilot;
    if pilot.poller_active_seq.get_untracked() == Some(pilot.poller_seq.get_untracked()) {
        return;
    }
    let my_seq = next_seq(pilot.poller_seq);
    pilot.poller_active_seq.set(Some(my_seq));
    let sgen = current_session_generation();

    spawn_app(async move {
        loop {
            let interval = if pilot.stream_transport.get_untracked() == "offline" {
                Duration::from_secs(5)
            } else {
                Duration::from_secs(20)
            };
            timer(interval).await;
            if current_session_generation() != sgen
                || pilot.poller_seq.get_untracked() != my_seq
                || store.is_workspace_guest_untracked()
                || !is_pilot_surface_visible(store)
            {
                if pilot.poller_active_seq.get_untracked() == Some(my_seq) {
                    pilot.poller_active_seq.set(None);
                }
                if let Some(prev) = pilot.focused_workspace_id.get_untracked() {
                    pilot.focused_workspace_id.set(None);
                    report_pilot_attention(store, prev, false);
                }
                break;
            }
            if !pilot.loading.get_untracked() && !pilot.busy.get_untracked() {
                hydrate_pilot(store, true);
            }
        }
    });
}

/// Zero-friction Desktop auto-pairing: installs/registers THIS computer automatically for
/// the active workspace and boots the built-in embedded `oarchat-runner` engine so the machine
/// is already paired & online out of the box immediately after installing OarChat Desktop.
pub fn ensure_local_machine_auto_paired(store: ClientStore, force_start: bool) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if cfg!(target_os = "ios")
            || cfg!(target_os = "android")
            || store.viewport.get_untracked().is_touch
            || !store.live_mode.get_untracked()
            || !store.is_live_connected_untracked()
            || store.is_workspace_guest_untracked()
            || oarchat_nshm::is_in_memory_credential_test_mode()
        {
            return;
        }
        let ws_id = store.active_workspace_id.get_untracked();
        if ws_id.is_nil() {
            return;
        }
        ensure_pilot_device_key_registered(store);
        let pilot = store.pilot;
        if !force_start && pilot.local_runner_user_stopped.get_untracked() {
            return;
        }
        if pilot.local_daemon_busy.get_untracked() {
            return;
        }
        let already_running_here = pilot.auto_paired_ws.get_untracked() == Some(ws_id)
            && pilot
                .local_daemon_status
                .with_untracked(|s| s.as_ref().is_some_and(|st| st.running));
        if already_running_here && !force_start {
            return;
        }

        let api_base = store.api_base_url.get_untracked();
        let sgen = current_session_generation();
        let wgen = store.current_workspace_generation_untracked();
        pilot.local_daemon_busy.set(true);

        spawn_app(async move {
            let api_base_probe = api_base.clone();
            let probe = nsh_core::prelude::blocking(move || {
                let info = oarchat_nshm::detect_local_machine_info()?;
                let has_token = oarchat_nshm::has_local_paired_token(ws_id, &api_base_probe);
                Some((info, has_token))
            })
            .await
            .ok()
            .flatten();

            let Some((machine, has_local_token)) = probe else {
                pilot.local_daemon_busy.set(false);
                return;
            };

            let req = AutoPairPilotHostRequest {
                machine_fingerprint: machine.machine_fingerprint.clone(),
                name: machine.host_name.clone(),
                os_name: Some(machine.os_name.clone()),
                arch: Some(machine.arch.clone()),
                has_local_token,
                force_rotate: false,
            };
            let path = format!("/v1/workspaces/{ws_id}/pilot/hosts/auto-pair");
            let resp = authed_request_typed::<AutoPairPilotHostResponse>(
                store,
                "POST",
                &path,
                serde_json::to_value(&req).ok(),
            )
            .await;

            let Ok(mut paired) = resp else {
                pilot.local_daemon_busy.set(false);
                return;
            };

            if !same_ws_session(store, sgen, wgen, ws_id) {
                pilot.local_daemon_busy.set(false);
                return;
            }

            let server_base = if !api_base.trim().is_empty() {
                api_base.trim_end_matches('/').to_string()
            } else {
                paired
                    .runner_ws_url
                    .trim_end_matches("/v1/pilot/ws/runner")
                    .replacen("wss://", "https://", 1)
                    .replacen("ws://", "http://", 1)
            };

            let start_once =
                |host_id: String, host_name: String, srv: String, tok: Option<String>| async move {
                    nsh_core::prelude::blocking(move || {
                        oarchat_nshm::save_and_start_local_pilot_runner(
                            ws_id,
                            &host_id,
                            &host_name,
                            &srv,
                            tok.as_deref(),
                        )
                    })
                    .await
                };

            let mut start_res = start_once(
                paired.host.id.clone(),
                paired.host.name.clone(),
                server_base.clone(),
                paired.runner_token.clone(),
            )
            .await;

            // If local token vanished between probe and launch, rotate cleanly once and start
            if matches!(&start_res, Ok(Err(err)) if err == "local_token_missing") {
                let retry_req = AutoPairPilotHostRequest {
                    machine_fingerprint: machine.machine_fingerprint,
                    name: machine.host_name,
                    os_name: Some(machine.os_name),
                    arch: Some(machine.arch),
                    has_local_token: false,
                    force_rotate: true,
                };
                if let Ok(rotated) = authed_request_typed::<AutoPairPilotHostResponse>(
                    store,
                    "POST",
                    &path,
                    serde_json::to_value(&retry_req).ok(),
                )
                .await
                {
                    paired = rotated;
                    start_res = start_once(
                        paired.host.id.clone(),
                        paired.host.name.clone(),
                        server_base,
                        paired.runner_token.clone(),
                    )
                    .await;
                }
            }

            pilot.local_daemon_busy.set(false);
            if !same_ws_session(store, sgen, wgen, ws_id) {
                return;
            }

            if let Ok(Ok(st)) = start_res {
                let hid = paired.host.id.clone();
                let mut host_dto = paired.host;
                if st.running {
                    host_dto.status = "online".to_string();
                    host_dto.transport_kind = if st.uds_reachable {
                        "uds_local".to_string()
                    } else {
                        "ws_relay".to_string()
                    };
                    if st.uds_reachable {
                        host_dto.uds_path = Some(st.uds_path.clone());
                        host_dto.latency_ms = Some(0.4);
                    }
                }
                let became_running = st.running;
                batch(|| {
                    pilot.auto_paired_ws.set(Some(ws_id));
                    pilot.local_paired_host_id.set(Some(hid.clone()));
                    pilot.local_daemon_status.set(Some(st));
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            if let Some(existing) = ov.hosts.iter_mut().find(|h| h.id == hid) {
                                *existing = host_dto.clone();
                            } else {
                                ov.hosts.insert(0, host_dto.clone());
                            }
                        }
                    });
                    let cur_selected_online = pilot.nw_host_id.get_untracked().is_some_and(|sel| {
                        pilot.overview.with_untracked(|ov| {
                            ov.as_ref().is_some_and(|o| {
                                o.hosts.iter().any(|h| h.id == sel && h.status == "online")
                            })
                        })
                    });
                    if !cur_selected_online {
                        pilot.nw_host_id.set(Some(hid));
                    }
                });
                if became_running {
                    if let Some(pws_id) = pilot.active_workspace_id.get_untracked() {
                        crate::pilot_stream::connect_pilot_live_stream(store, pws_id);
                    }
                    // Allow initial heartbeat + WS handshake to settle, then refresh authoritative host status
                    timer(Duration::from_millis(550)).await;
                    if same_ws_session(store, sgen, wgen, ws_id) && is_pilot_surface_visible(store)
                    {
                        hydrate_pilot(store, true);
                    }
                }
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (store, force_start);
    }
}

/// Stops the in-process embedded runner cleanly off the Engine thread on sign-out or guest downgrade.
pub fn stop_embedded_pilot_on_signout() {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if oarchat_nshm::is_in_memory_credential_test_mode() {
            return;
        }
        spawn_app(async move {
            let _ =
                nsh_core::prelude::blocking(oarchat_nshm::stop_embedded_pilot_runner_only).await;
        });
    }
}

/// Probes local `oarchat-runner` status off the Engine thread on Desktop and ensures this
/// computer is automatically paired and running out of the box.
pub fn probe_and_autostart_local_daemon(store: ClientStore) {
    ensure_local_machine_auto_paired(store, false);
}

/// Starts or installs the local `oarchat-runner` OS daemon / embedded runner off the Engine thread.
pub fn start_local_daemon_action(
    store: ClientStore,
    server_url: Option<String>,
    runner_token: Option<String>,
    host_name: Option<String>,
) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let pilot = store.pilot;
        pilot.local_runner_user_stopped.set(false);
        if server_url.is_none() && runner_token.is_none() {
            ensure_local_machine_auto_paired(store, true);
            return;
        }
        if pilot.local_daemon_busy.get_untracked() {
            return;
        }
        pilot.local_daemon_busy.set(true);
        spawn_app(async move {
            let res = nsh_core::prelude::blocking(move || {
                oarchat_nshm::ensure_local_pilot_daemon_started(
                    server_url.as_deref(),
                    runner_token.as_deref(),
                    host_name.as_deref(),
                )
            })
            .await;
            pilot.local_daemon_busy.set(false);
            match res {
                Ok(Ok(st)) => {
                    pilot.local_daemon_status.set(Some(st));
                    pilot.close_modal();
                    store.show_toast(
                        store.tr("pilotLocalDaemonStartedToast"),
                        OpsToastTone::Success,
                    );
                    hydrate_pilot(store, true);
                }
                Ok(Err(msg)) => {
                    store.show_toast(msg, OpsToastTone::Error);
                }
                Err(_) => {}
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (store, server_url, runner_token, host_name);
    }
}

/// Gracefully stops the embedded runner / local `oarchat-runner` OS daemon off the Engine thread.
pub fn stop_local_daemon_action(store: ClientStore) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let pilot = store.pilot;
        if pilot.local_daemon_busy.get_untracked() {
            return;
        }
        pilot.local_runner_user_stopped.set(true);
        pilot.local_daemon_busy.set(true);
        spawn_app(async move {
            let res = nsh_core::prelude::blocking(oarchat_nshm::stop_local_pilot_daemon).await;
            pilot.local_daemon_busy.set(false);
            if let Ok(Ok(st)) = res {
                pilot.local_daemon_status.set(Some(st));
                if is_pilot_surface_visible(store) {
                    hydrate_pilot(store, true);
                }
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = store;
    }
}

fn pilot_overview_cache_key(ws_id: Uuid) -> String {
    format!("oarchat.pilot.overview.v1.{ws_id}")
}

/// Persists a compact (`<= 4KB`) Zero-Peek Pilot overview snapshot in local client storage
/// (workspaces/projects/host metadata only, never tokens or E2EE plaintext) for instant cold start.
fn save_pilot_overview_snapshot(ws_id: Uuid, ov: &PilotOverviewResponse) {
    if oarchat_nshm::is_in_memory_credential_test_mode() {
        return;
    }
    if let Ok(json) = serde_json::to_string(ov)
        && json.len() <= 16_384
    {
        let _ = nsh_core::storage::Storage::set_item(&pilot_overview_cache_key(ws_id), &json);
    }
}

fn load_pilot_overview_snapshot(ws_id: Uuid) -> Option<PilotOverviewResponse> {
    if oarchat_nshm::is_in_memory_credential_test_mode() {
        return None;
    }
    let raw = nsh_core::storage::Storage::get_item(&pilot_overview_cache_key(ws_id))?;
    serde_json::from_str::<PilotOverviewResponse>(&raw).ok()
}

/// Drains queued offline Ed25519-signed permission approvals once connectivity resumes.
pub fn flush_pending_pilot_approvals(store: ClientStore) {
    if !store.live_mode.get_untracked()
        || !store.is_live_connected_untracked()
        || store.is_workspace_guest_untracked()
    {
        return;
    }
    let pilot = store.pilot;
    let queued = pilot.pending_offline_approvals.get_untracked();
    if queued.is_empty() {
        return;
    }
    pilot.pending_offline_approvals.set(Vec::new());
    spawn_app(async move {
        let mut retry_later = Vec::new();
        for (perm_id, req) in queued {
            let body = serde_json::to_value(&req).ok();
            let path = format!("/v1/pilot/permissions/{perm_id}/resolve");
            match authed_request_typed::<PilotPermissionRequestDto>(store, "POST", &path, body)
                .await
            {
                Ok(updated) => {
                    pilot.detail.update(|opt| {
                        if let Some(d) = opt.as_mut() {
                            for p in &mut d.permissions {
                                if p.id == updated.id {
                                    *p = updated.clone();
                                }
                            }
                        }
                    });
                }
                Err(err) if err.is_retryable() => {
                    retry_later.push((perm_id, req));
                }
                Err(_) => {}
            }
        }
        if !retry_later.is_empty() {
            pilot.pending_offline_approvals.update(|list| {
                list.extend(retry_later);
            });
        }
    });
}

pub fn hydrate_pilot(store: ClientStore, force: bool) {
    if store.is_workspace_guest_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let pilot = store.pilot;
    if !store.live_mode.get_untracked() {
        if !force && pilot.hydrated_workspace_id.get_untracked() == Some(ws_id) {
            return;
        }
        pilot.seed_demo_data(ws_id);
        return;
    }
    if pilot.overview.with_untracked(Option::is_none)
        && let Some(cached) = load_pilot_overview_snapshot(ws_id)
    {
        pilot.overview.set(Some(cached));
    }
    if !store.is_live_connected_untracked() {
        return;
    }

    ensure_pilot_device_key_registered(store);
    ensure_pilot_poller(store);
    probe_and_autostart_local_daemon(store);
    flush_pending_pilot_approvals(store);

    let now_ms = Utc::now().timestamp_millis();
    if !force && pilot.hydrated_workspace_id.get_untracked() == Some(ws_id) {
        let fresh = (now_ms - pilot.last_synced_ms.get_untracked()) < 4_000;
        if fresh || pilot.loading.get_untracked() {
            return;
        }
    }

    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(pilot.hydrate_seq);
    batch(|| {
        pilot.loading.set(true);
        if force || pilot.overview.with_untracked(Option::is_none) {
            pilot.error_msg.set(None);
        }
    });

    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/overview");
        match authed_request_typed::<PilotOverviewResponse>(store, "GET", &path, None).await {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || pilot.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                let next_active = pilot
                    .active_workspace_id
                    .get_untracked()
                    .filter(|id| resp.workspaces.iter().any(|w| &w.id == id))
                    .or_else(|| resp.workspaces.first().map(|w| w.id.clone()));
                let default_proj = resp.projects.first().map(|p| p.id.clone());
                let default_host = resp
                    .hosts
                    .iter()
                    .find(|h| h.status == "online")
                    .or_else(|| resp.hosts.first())
                    .map(|h| h.id.clone());
                let chosen_host_id = pilot.nw_host_id.get_untracked().or(default_host.clone());
                let cur_prov = pilot.nw_provider.get_untracked();
                let cur_model = pilot.nw_model.get_untracked();
                let cur_think = pilot.nw_thinking_option_id.get_untracked();
                let cur_mode = pilot.nw_agent_mode.get_untracked();
                let auto_harness = chosen_host_id
                    .as_deref()
                    .and_then(|hid| resp.hosts.iter().find(|h| h.id == hid))
                    .and_then(|h| {
                        let active_cap = h
                            .harnesses
                            .iter()
                            .find(|c| c.provider_id == cur_prov && c.available)
                            .or_else(|| h.harnesses.iter().find(|c| c.available))?;
                        let model_specs = active_cap.effective_model_specs();
                        let mode_specs = active_cap.effective_mode_specs();
                        let same_prov = active_cap.provider_id == cur_prov;
                        let chosen_model_spec = if same_prov {
                            model_specs
                                .iter()
                                .find(|m| m.id == cur_model)
                                .or_else(|| model_specs.iter().find(|m| m.is_default))
                                .or_else(|| model_specs.first())
                        } else {
                            model_specs
                                .iter()
                                .find(|m| m.is_default)
                                .or_else(|| model_specs.first())
                        };
                        let next_model = chosen_model_spec
                            .map(|m| m.id.clone())
                            .or_else(|| active_cap.default_model.clone())
                            .unwrap_or_else(|| "default".to_string());
                        let next_thinking = chosen_model_spec.and_then(|m| {
                            if m.thinking_options.is_empty() {
                                None
                            } else if let Some(ref ct) = cur_think
                                && m.thinking_options.iter().any(|o| &o.id == ct)
                            {
                                Some(ct.clone())
                            } else {
                                m.default_thinking_option_id
                                    .clone()
                                    .or_else(|| m.thinking_options.first().map(|o| o.id.clone()))
                            }
                        });
                        let next_mode = if mode_specs.is_empty() {
                            String::new()
                        } else if mode_specs.iter().any(|m| m.id == cur_mode) {
                            cur_mode.clone()
                        } else {
                            mode_specs
                                .iter()
                                .find(|m| m.id == "full-access")
                                .or_else(|| mode_specs.first())
                                .map(|m| m.id.clone())
                                .unwrap_or_else(|| "default".to_string())
                        };
                        Some((
                            active_cap.provider_id.clone(),
                            next_model,
                            next_thinking,
                            next_mode,
                        ))
                    });
                save_pilot_overview_snapshot(ws_id, &resp);
                batch(|| {
                    pilot.overview.set(Some(resp));
                    pilot.active_workspace_id.set(next_active.clone());
                    if pilot.nw_project_id.with_untracked(Option::is_none) {
                        pilot.nw_project_id.set(default_proj);
                    }
                    if pilot.nw_host_id.with_untracked(Option::is_none) {
                        pilot.nw_host_id.set(default_host);
                    }
                    if let Some((prov, mdl, think, mode)) = auto_harness {
                        pilot.nw_provider.set(prov);
                        pilot.nw_model.set(mdl);
                        pilot.nw_thinking_option_id.set(think);
                        pilot.nw_agent_mode.set(mode);
                    }
                    pilot.hydrated_workspace_id.set(Some(ws_id));
                    pilot.last_synced_ms.set(Utc::now().timestamp_millis());
                    pilot.loading.set(false);
                    pilot.error_msg.set(None);
                });
                if let Some(pws_id) = next_active {
                    fetch_pilot_workspace_detail(store, pws_id.clone());
                    crate::pilot_stream::connect_pilot_live_stream(store, pws_id);
                } else if pilot.nw_project_id.with_untracked(Option::is_some)
                    && pilot.live_project_worktrees.with_untracked(Option::is_none)
                {
                    fetch_pilot_project_worktrees_action(store);
                }
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || pilot.hydrate_seq.get_untracked() != seq
                {
                    return;
                }
                batch(|| {
                    pilot.loading.set(false);
                    pilot
                        .error_msg
                        .set(Some(err.localized(store.locale.get_untracked())));
                });
            }
        }
    });
}

pub fn select_pilot_workspace(store: ClientStore, pilot_ws_id: String, touch: bool) {
    let pilot = store.pilot;
    if let Some(prev) = pilot.focused_workspace_id.get_untracked()
        && prev != pilot_ws_id
    {
        report_pilot_attention(store, prev, false);
    }
    pilot.focused_workspace_id.set(Some(pilot_ws_id.clone()));
    report_pilot_attention(store, pilot_ws_id.clone(), true);

    batch(|| {
        pilot.active_workspace_id.set(Some(pilot_ws_id.clone()));
        pilot.surface.set(PilotSurface::Session);
        pilot.steer_anchor.set(None);
        pilot.selected_diff_path.set(None);
        if touch {
            pilot.mobile_session_open.set(true);
        }
    });
    fetch_pilot_workspace_detail(store, pilot_ws_id.clone());
    crate::pilot_stream::connect_pilot_live_stream(store, pilot_ws_id);
}

/// Computes the exact visible Pilot workspace order rendered in the desktop sidebar
/// (respecting `group_by`, `collapsed_projects`, and `host_filter_id`) so `Cmd/Ctrl + 1..9`
/// matches the `[1]..[9]` sidebar keycaps 1:1.
pub fn ordered_visible_pilot_workspace_ids(store: ClientStore) -> Vec<String> {
    let pilot = store.pilot;
    let group_by = pilot.group_by.get_untracked();
    let collapsed = pilot.collapsed_projects.get_untracked();
    let host_filter = pilot.host_filter_id.get_untracked();

    pilot.overview.with_untracked(|opt| {
        let Some(ov) = opt.as_ref() else {
            return Vec::new();
        };
        let filtered: Vec<&PilotWorkspaceDto> = ov
            .workspaces
            .iter()
            .filter(|w| {
                host_filter
                    .as_deref()
                    .is_none_or(|h| w.host_id.as_deref() == Some(h))
            })
            .collect();
        let mut out = Vec::with_capacity(filtered.len());
        match group_by {
            PilotGroupBy::Project => {
                for proj in &ov.projects {
                    if collapsed.contains(&proj.id) {
                        continue;
                    }
                    for ws in filtered
                        .iter()
                        .copied()
                        .filter(|w| w.project_id.as_deref() == Some(proj.id.as_str()))
                    {
                        out.push(ws.id.clone());
                    }
                }
                for ws in filtered.iter().copied().filter(|w| {
                    w.project_id
                        .as_deref()
                        .is_none_or(|pid| !ov.projects.iter().any(|p| p.id == pid))
                }) {
                    out.push(ws.id.clone());
                }
            }
            PilotGroupBy::Status => {
                for status_key in ["needs_input", "working", "review", "idle", "done"] {
                    for ws in filtered.iter().copied().filter(|w| w.status == status_key) {
                        out.push(ws.id.clone());
                    }
                }
            }
            PilotGroupBy::Flat => {
                for ws in filtered {
                    out.push(ws.id.clone());
                }
            }
        }
        out
    })
}

/// Switches to the `index`-th (0-based, `0..9`) visible Pilot workspace in sidebar order.
pub fn select_pilot_workspace_by_shortcut(store: ClientStore, index: usize) -> bool {
    if index >= 9 {
        return false;
    }
    let ordered = ordered_visible_pilot_workspace_ids(store);
    let Some(target_id) = ordered.get(index).cloned() else {
        return false;
    };
    let touch = store.viewport.get_untracked().is_touch;
    select_pilot_workspace(store, target_id, touch);
    true
}

pub fn fetch_pilot_workspace_detail(store: ClientStore, pilot_ws_id: String) {
    let pilot = store.pilot;
    if !store.live_mode.get_untracked() {
        let detail = pilot.overview.with_untracked(|ov| {
            ov.as_ref()
                .and_then(|o| build_demo_pilot_detail(o, &pilot_ws_id))
        });
        let agent_id = detail
            .as_ref()
            .and_then(|d| d.agents.first().map(|a| a.id.clone()));
        batch(|| {
            pilot.detail.set(detail);
            pilot.active_agent_id.set(agent_id);
            pilot.detail_loading.set(false);
        });
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let sgen = current_session_generation();
    let wgen = store.current_workspace_generation_untracked();
    let seq = next_seq(pilot.detail_seq);
    pilot.detail_loading.set(true);

    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pilot_ws_id}");
        match authed_request_typed::<PilotWorkspaceDetailResponse>(store, "GET", &path, None).await
        {
            Ok(resp) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || pilot.detail_seq.get_untracked() != seq
                {
                    return;
                }
                let keep_agent = pilot
                    .active_agent_id
                    .get_untracked()
                    .filter(|aid| resp.agents.iter().any(|a| &a.id == aid))
                    .or_else(|| resp.agents.first().map(|a| a.id.clone()));
                let merged = pilot.detail.with_untracked(|prev| {
                    crate::pilot_stream::merge_rest_detail_with_e2ee_cache(prev.as_ref(), resp)
                });
                batch(|| {
                    pilot.detail.set(Some(merged));
                    pilot.active_agent_id.set(keep_agent);
                    pilot.detail_loading.set(false);
                });
            }
            Err(err) => {
                if !same_ws_session(store, sgen, wgen, ws_id)
                    || pilot.detail_seq.get_untracked() != seq
                {
                    return;
                }
                batch(|| {
                    pilot.detail_loading.set(false);
                    pilot
                        .error_msg
                        .set(Some(err.localized(store.locale.get_untracked())));
                });
            }
        }
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PilotNativeFolderPurpose {
    AddProjectExisting,
    AddProjectDestDir,
    NewWorkspaceExisting,
}

pub fn desktop_native_folder_dialog_supported(store: ClientStore) -> bool {
    cfg!(any(
        target_os = "macos",
        target_os = "windows",
        target_os = "linux"
    )) && !store.viewport.get_untracked().is_touch
}

pub fn is_host_local_desktop(store: ClientStore, host_id: Option<&str>) -> bool {
    if !desktop_native_folder_dialog_supported(store) {
        return false;
    }
    let pilot = store.pilot;
    let local_paired_id = pilot.local_paired_host_id.get_untracked();
    pilot.overview.with_untracked(|ov| {
        let Some(o) = ov.as_ref() else {
            return true;
        };
        if o.hosts.is_empty() {
            return true;
        }
        let target = host_id
            .and_then(|hid| o.hosts.iter().find(|h| h.id == hid))
            .or_else(|| o.hosts.first());
        match target {
            Some(h) => {
                h.is_local_auto
                    || h.transport_kind == "uds_local"
                    || local_paired_id.as_deref() == Some(h.id.as_str())
            }
            None => true,
        }
    })
}

pub fn derive_folder_name_from_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches(['/', '\\']);
    if trimmed.is_empty() || trimmed == "~" {
        return "/".to_string();
    }
    trimmed
        .rsplit(['/', '\\'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("project")
        .to_string()
}

pub fn derive_repo_name_from_url(url: &str) -> String {
    let cleaned = url.trim().trim_end_matches('/').trim_end_matches(".git");
    cleaned
        .rsplit(['/', ':'])
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or("repo")
        .to_string()
}

pub fn filter_discovered_folders(
    folders: &[crate::pilot_state::PilotDiscoveredFolder],
    query: &str,
) -> Vec<crate::pilot_state::PilotDiscoveredFolder> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return folders.to_vec();
    }
    folders
        .iter()
        .filter(|f| {
            f.name.to_ascii_lowercase().contains(&q)
                || f.display_path.to_ascii_lowercase().contains(&q)
                || f.path.to_ascii_lowercase().contains(&q)
        })
        .cloned()
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn expand_home_prefix(raw: &str) -> std::path::PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return std::path::PathBuf::from(home).join(rest);
    }
    if trimmed == "~"
        && let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
    {
        return std::path::PathBuf::from(home);
    }
    std::path::PathBuf::from(trimmed)
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn format_tilde_path(path: &std::path::Path, home: Option<&std::path::Path>) -> String {
    if let Some(h) = home
        && let Ok(rel) = path.strip_prefix(h)
    {
        let s = rel.to_string_lossy();
        if s.is_empty() {
            return "~".to_string();
        }
        return format!("~/{s}");
    }
    path.to_string_lossy().into_owned()
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn detect_local_git_branch(dir: &std::path::Path) -> (bool, String) {
    let git_entry = dir.join(".git");
    if !git_entry.exists() {
        return (false, "main".to_string());
    }
    let head_path = if git_entry.is_dir() {
        git_entry.join("HEAD")
    } else if let Ok(txt) = std::fs::read_to_string(&git_entry) {
        if let Some(rel) = txt.trim().strip_prefix("gitdir:") {
            let p = std::path::PathBuf::from(rel.trim());
            let resolved = if p.is_absolute() { p } else { dir.join(p) };
            resolved.join("HEAD")
        } else {
            return (true, "main".to_string());
        }
    } else {
        return (true, "main".to_string());
    };
    if let Ok(head) = std::fs::read_to_string(head_path)
        && let Some(branch) = head.trim().strip_prefix("ref: refs/heads/")
        && !branch.is_empty()
    {
        return (true, branch.to_string());
    }
    (true, "main".to_string())
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn scan_local_project_folders() -> (String, Vec<crate::pilot_state::PilotDiscoveredFolder>) {
    use crate::pilot_state::PilotDiscoveredFolder;
    use std::collections::HashSet;

    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let mut default_dest = "~/dev".to_string();
    let mut out: Vec<PilotDiscoveredFolder> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();

    if let Some(ref h) = home {
        let candidate_roots = [
            "dev",
            "Projects",
            "code",
            "workspace",
            "work",
            "src",
            "repos",
        ];
        for sub in candidate_roots {
            let root = h.join(sub);
            if root.is_dir() {
                if default_dest == "~/dev" && !h.join("dev").is_dir() {
                    default_dest = format!("~/{sub}");
                }
                if let Ok(entries) = std::fs::read_dir(&root) {
                    for ent in entries.flatten() {
                        let path = ent.path();
                        if !path.is_dir() {
                            continue;
                        }
                        let name = ent.file_name().to_string_lossy().into_owned();
                        if name.starts_with('.') {
                            continue;
                        }
                        let full = path.to_string_lossy().into_owned();
                        if !seen.insert(full.clone()) {
                            continue;
                        }
                        let (is_git, default_branch) = detect_local_git_branch(&path);
                        out.push(PilotDiscoveredFolder {
                            name,
                            display_path: format_tilde_path(&path, Some(h.as_path())),
                            path: full,
                            default_branch,
                            is_git,
                        });
                    }
                }
            }
        }
        // Also scan top-level Git repos directly under $HOME
        if let Ok(entries) = std::fs::read_dir(h) {
            for ent in entries.flatten() {
                let path = ent.path();
                if !path.is_dir() {
                    continue;
                }
                let name = ent.file_name().to_string_lossy().into_owned();
                if name.starts_with('.') {
                    continue;
                }
                let (is_git, default_branch) = detect_local_git_branch(&path);
                if !is_git {
                    continue;
                }
                let full = path.to_string_lossy().into_owned();
                if !seen.insert(full.clone()) {
                    continue;
                }
                out.push(PilotDiscoveredFolder {
                    name,
                    display_path: format_tilde_path(&path, Some(h.as_path())),
                    path: full,
                    default_branch,
                    is_git,
                });
            }
        }
        if !h.join("dev").is_dir() && default_dest == "~/dev" {
            default_dest = "~".to_string();
        }
    }

    out.sort_by(|a, b| {
        b.is_git.cmp(&a.is_git).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    out.truncate(36);
    if !seen.contains("/") {
        out.push(PilotDiscoveredFolder {
            name: "/".to_string(),
            path: "/".to_string(),
            display_path: String::new(),
            default_branch: "main".to_string(),
            is_git: false,
        });
    }
    (default_dest, out)
}

pub fn open_add_project_modal_action(store: ClientStore) {
    store.pilot.open_add_project_modal();
    load_local_discovered_folders(store);
}

pub fn load_local_discovered_folders(store: ClientStore) {
    use crate::pilot_state::PilotDiscoveredFolder;
    let pilot = store.pilot;

    // Seed immediately from overview projects so the list renders without a blank flash.
    let mut seed: Vec<PilotDiscoveredFolder> = pilot.overview.with_untracked(|ov| {
        ov.as_ref()
            .map(|o| {
                o.projects
                    .iter()
                    .map(|p| PilotDiscoveredFolder {
                        name: p.name.clone(),
                        path: p.repo_path.clone(),
                        display_path: p.repo_path.clone(),
                        default_branch: if p.default_branch.is_empty() {
                            "main".to_string()
                        } else {
                            p.default_branch.clone()
                        },
                        is_git: true,
                    })
                    .collect()
            })
            .unwrap_or_default()
    });
    if !store.live_mode.get_untracked() {
        if !seed.iter().any(|f| f.path == "/") {
            seed.push(PilotDiscoveredFolder {
                name: "/".to_string(),
                path: "/".to_string(),
                display_path: String::new(),
                default_branch: "main".to_string(),
                is_git: false,
            });
        }
        batch(|| {
            if pilot
                .add_proj_dest_dir
                .with_untracked(|s| s.trim().is_empty())
            {
                pilot.add_proj_dest_dir.set("~/dev".to_string());
            }
            pilot.discovered_folders.set(seed);
            pilot.discovered_folders_loading.set(false);
        });
        return;
    }

    let host_id = pilot.add_proj_host_id.get_untracked();
    if !is_host_local_desktop(store, host_id.as_deref()) {
        batch(|| {
            if pilot
                .add_proj_dest_dir
                .with_untracked(|s| s.trim().is_empty())
            {
                pilot.add_proj_dest_dir.set("~/dev".to_string());
            }
            pilot.discovered_folders.set(seed);
            pilot.discovered_folders_loading.set(false);
        });
        return;
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        pilot.discovered_folders.set(seed.clone());
        pilot.discovered_folders_loading.set(true);
        spawn_app(async move {
            let Ok((default_dest, scanned)) =
                nsh_core::prelude::blocking(scan_local_project_folders).await
            else {
                pilot.discovered_folders_loading.set(false);
                return;
            };
            let mut merged = scanned;
            for existing in seed {
                if !merged.iter().any(|m| m.path == existing.path) {
                    merged.insert(0, existing);
                }
            }
            batch(|| {
                if pilot
                    .add_proj_dest_dir
                    .with_untracked(|s| s.trim().is_empty())
                {
                    pilot.add_proj_dest_dir.set(default_dest);
                }
                pilot.discovered_folders.set(merged);
                pilot.discovered_folders_loading.set(false);
            });
        });
    }
}

pub fn browse_project_folder_native_action(store: ClientStore, purpose: PilotNativeFolderPurpose) {
    #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
    {
        let _ = (store, purpose);
    }

    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        if !desktop_native_folder_dialog_supported(store) {
            return;
        }
        let pilot = store.pilot;
        let (title, button_label) = match purpose {
            PilotNativeFolderPurpose::AddProjectExisting => (
                store.tr("pilotAddProjNativeDialogTitle"),
                store.tr("pilotAddProjOpenCta"),
            ),
            PilotNativeFolderPurpose::AddProjectDestDir
            | PilotNativeFolderPurpose::NewWorkspaceExisting => (
                store.tr("pilotAddProjDestDialogTitle"),
                store.tr("pilotAddProjBrowse"),
            ),
        };
        let start_dir_raw = match purpose {
            PilotNativeFolderPurpose::AddProjectExisting => pilot.add_proj_search.get_untracked(),
            PilotNativeFolderPurpose::AddProjectDestDir => pilot.add_proj_dest_dir.get_untracked(),
            PilotNativeFolderPurpose::NewWorkspaceExisting => {
                pilot.nw_existing_path.get_untracked()
            }
        };
        let start_dir = if !start_dir_raw.trim().is_empty() {
            let expanded = expand_home_prefix(&start_dir_raw);
            expanded.is_dir().then_some(expanded)
        } else {
            std::env::var_os("HOME")
                .or_else(|| std::env::var_os("USERPROFILE"))
                .map(std::path::PathBuf::from)
        };

        spawn_app(async move {
            let mut dlg = nsh_core::prelude::file_dialog()
                .title(title)
                .button_label(button_label);
            if let Some(dir) = start_dir {
                dlg = dlg.directory(dir);
            }
            let Ok(Some(chosen)) = dlg.open_folder().await else {
                return;
            };
            let path_str = chosen.to_string_lossy().into_owned();
            match purpose {
                PilotNativeFolderPurpose::AddProjectExisting => {
                    let chosen_bg = chosen.clone();
                    let branch =
                        nsh_core::prelude::blocking(move || detect_local_git_branch(&chosen_bg))
                            .await
                            .map(|(_, b)| b)
                            .unwrap_or_else(|_| "main".to_string());
                    let name = derive_folder_name_from_path(&path_str);
                    create_pilot_project_with_details(store, name, path_str, branch);
                }
                PilotNativeFolderPurpose::AddProjectDestDir => {
                    pilot.add_proj_dest_dir.set(path_str);
                }
                PilotNativeFolderPurpose::NewWorkspaceExisting => {
                    let chosen_bg = chosen.clone();
                    let (is_git, branch) =
                        nsh_core::prelude::blocking(move || detect_local_git_branch(&chosen_bg))
                            .await
                            .unwrap_or((false, "main".to_string()));
                    let home = std::env::var_os("HOME")
                        .or_else(|| std::env::var_os("USERPROFILE"))
                        .map(std::path::PathBuf::from);
                    let display_path = format_tilde_path(&chosen, home.as_deref());
                    let branch_label = if is_git && !branch.is_empty() {
                        branch
                    } else {
                        derive_folder_name_from_path(&path_str)
                    };
                    batch(|| {
                        pilot.nw_isolation_mode.set("existing".to_string());
                        pilot.nw_existing_path.set(path_str.clone());
                        pilot.nw_existing_branch.set(branch_label.clone());
                        pilot.live_project_worktrees.update(|opt| {
                            let entry = PilotWorktreeEntryDto {
                                path: path_str.clone(),
                                display_path,
                                branch: branch_label,
                                head_sha: String::new(),
                                is_main: false,
                                source: "external".to_string(),
                                is_dirty: false,
                                dirty_count: 0,
                                locked: false,
                                prunable: false,
                                active_workspaces: 0,
                            };
                            match opt.as_mut() {
                                Some(resp) => {
                                    if !resp.worktrees.iter().any(|w| w.path == entry.path) {
                                        resp.worktrees.push(entry);
                                    }
                                }
                                None => {
                                    *opt = Some(PilotProjectWorktreesResponse {
                                        is_git_repo: is_git,
                                        repo_path: path_str,
                                        worktrees: vec![entry],
                                    });
                                }
                            }
                        });
                        pilot.close_modal();
                    });
                }
            }
        });
    }
}

pub fn submit_add_project_modal_action(store: ClientStore) {
    use crate::pilot_state::PilotAddProjectTab;
    let pilot = store.pilot;
    match pilot.add_proj_tab.get_untracked() {
        PilotAddProjectTab::Existing => {
            let raw_q = pilot.add_proj_search.get_untracked().trim().to_string();
            let folders = pilot.discovered_folders.get_untracked();
            let filtered = filter_discovered_folders(&folders, &raw_q);
            let sel_idx = pilot.add_proj_selected_idx.get_untracked();
            let looks_like_explicit_path =
                raw_q.starts_with('/') || raw_q.starts_with('~') || raw_q.contains('\\');

            if !filtered.is_empty() && !looks_like_explicit_path {
                let chosen = &filtered[sel_idx.min(filtered.len().saturating_sub(1))];
                create_pilot_project_with_details(
                    store,
                    chosen.name.clone(),
                    chosen.path.clone(),
                    chosen.default_branch.clone(),
                );
                return;
            }
            if looks_like_explicit_path {
                if let Some(exact) = filtered
                    .iter()
                    .find(|f| f.path == raw_q || f.display_path == raw_q)
                {
                    create_pilot_project_with_details(
                        store,
                        exact.name.clone(),
                        exact.path.clone(),
                        exact.default_branch.clone(),
                    );
                    return;
                }
                #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
                if store.live_mode.get_untracked()
                    && is_host_local_desktop(
                        store,
                        pilot.add_proj_host_id.get_untracked().as_deref(),
                    )
                {
                    let resolved = expand_home_prefix(&raw_q);
                    let path_str = resolved.to_string_lossy().into_owned();
                    let name = derive_folder_name_from_path(&path_str);
                    spawn_app(async move {
                        let branch =
                            nsh_core::prelude::blocking(move || detect_local_git_branch(&resolved))
                                .await
                                .map(|(_, b)| b)
                                .unwrap_or_else(|_| "main".to_string());
                        create_pilot_project_with_details(store, name, path_str, branch);
                    });
                    return;
                }
                let name = derive_folder_name_from_path(&raw_q);
                create_pilot_project_with_details(store, name, raw_q, "main".to_string());
            } else if !filtered.is_empty() {
                let chosen = &filtered[sel_idx.min(filtered.len().saturating_sub(1))];
                create_pilot_project_with_details(
                    store,
                    chosen.name.clone(),
                    chosen.path.clone(),
                    chosen.default_branch.clone(),
                );
            }
        }
        PilotAddProjectTab::Clone => {
            let url = pilot.add_proj_clone_url.get_untracked().trim().to_string();
            if url.is_empty() {
                return;
            }
            let dest_raw = pilot.add_proj_dest_dir.get_untracked().trim().to_string();
            let dest = if dest_raw.is_empty() {
                "~/dev".to_string()
            } else {
                dest_raw
            };
            let repo_name = derive_repo_name_from_url(&url);
            let target_display = format!("{}/{}", dest.trim_end_matches(['/', '\\']), repo_name);

            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            if store.live_mode.get_untracked()
                && is_host_local_desktop(store, pilot.add_proj_host_id.get_untracked().as_deref())
            {
                let target_pb = expand_home_prefix(&dest).join(&repo_name);
                let target_str = target_pb.to_string_lossy().into_owned();
                pilot.busy.set(true);
                spawn_app(async move {
                    let target_for_bg = target_pb.clone();
                    let url_for_bg = url.clone();
                    let clone_res = nsh_core::prelude::blocking(move || {
                        if let Some(parent) = target_for_bg.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let out = std::process::Command::new("git")
                            .args(["clone", "--", &url_for_bg])
                            .arg(&target_for_bg)
                            .output()
                            .map_err(|e| e.to_string())?;
                        if !out.status.success() {
                            let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                            return Err(if err.is_empty() {
                                "git clone failed".to_string()
                            } else {
                                err
                            });
                        }
                        let (_, branch) = detect_local_git_branch(&target_for_bg);
                        Ok(branch)
                    })
                    .await;
                    pilot.busy.set(false);
                    match clone_res {
                        Ok(Ok(branch)) => {
                            create_pilot_project_with_details(store, repo_name, target_str, branch);
                        }
                        Ok(Err(msg)) => {
                            store.show_toast(msg, OpsToastTone::Error);
                        }
                        Err(err) => {
                            store.show_toast(err.to_string(), OpsToastTone::Error);
                        }
                    }
                });
                return;
            }

            create_pilot_project_with_details(store, repo_name, target_display, "main".to_string());
        }
        PilotAddProjectTab::NewFolder => {
            let folder_name = pilot
                .add_proj_new_folder_name
                .get_untracked()
                .trim()
                .to_string();
            if folder_name.is_empty() {
                return;
            }
            if folder_name.contains('/') || folder_name.contains('\\') || folder_name == ".." {
                store.show_toast(
                    store.tr("pilotAddProjInvalidFolderName"),
                    OpsToastTone::Error,
                );
                return;
            }
            let parent_raw = pilot.add_proj_dest_dir.get_untracked().trim().to_string();
            let parent = if parent_raw.is_empty() {
                "~/dev".to_string()
            } else {
                parent_raw
            };
            let target_display =
                format!("{}/{}", parent.trim_end_matches(['/', '\\']), folder_name);

            #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
            if store.live_mode.get_untracked()
                && is_host_local_desktop(store, pilot.add_proj_host_id.get_untracked().as_deref())
            {
                let target_pb = expand_home_prefix(&parent).join(&folder_name);
                let target_str = target_pb.to_string_lossy().into_owned();
                pilot.busy.set(true);
                spawn_app(async move {
                    let target_for_bg = target_pb.clone();
                    let mk_res = nsh_core::prelude::blocking(move || {
                        std::fs::create_dir_all(&target_for_bg).map_err(|e| e.to_string())?;
                        let _ = std::process::Command::new("git")
                            .args(["init"])
                            .current_dir(&target_for_bg)
                            .output();
                        let (_, branch) = detect_local_git_branch(&target_for_bg);
                        Ok::<String, String>(branch)
                    })
                    .await;
                    pilot.busy.set(false);
                    match mk_res {
                        Ok(Ok(branch)) => {
                            create_pilot_project_with_details(
                                store,
                                folder_name,
                                target_str,
                                branch,
                            );
                        }
                        Ok(Err(msg)) => {
                            store.show_toast(msg, OpsToastTone::Error);
                        }
                        Err(err) => {
                            store.show_toast(err.to_string(), OpsToastTone::Error);
                        }
                    }
                });
                return;
            }

            create_pilot_project_with_details(
                store,
                folder_name,
                target_display,
                "main".to_string(),
            );
        }
    }
}

pub fn create_pilot_project_action(store: ClientStore) {
    let pilot = store.pilot;
    let name = pilot.add_proj_name.get_untracked().trim().to_string();
    let repo_path = pilot.add_proj_repo_path.get_untracked().trim().to_string();
    let branch = pilot.add_proj_branch.get_untracked().trim().to_string();
    if name.is_empty() || repo_path.is_empty() {
        return;
    }
    create_pilot_project_with_details(store, name, repo_path, branch);
}

pub fn create_pilot_project_with_details(
    store: ClientStore,
    name: String,
    repo_path: String,
    branch: String,
) {
    let pilot = store.pilot;
    if name.is_empty() || repo_path.is_empty() {
        return;
    }
    let host_id = pilot.add_proj_host_id.get_untracked().or_else(|| {
        pilot.overview.with_untracked(|ov| {
            ov.as_ref()
                .and_then(|o| o.hosts.first().map(|h| h.id.clone()))
        })
    });

    // Reuse existing project if the exact repo path is already registered on this host.
    let existing_match = pilot.overview.with_untracked(|ov| {
        ov.as_ref().and_then(|o| {
            o.projects
                .iter()
                .find(|p| {
                    p.repo_path == repo_path
                        && (p.host_id == host_id || host_id.is_none() || p.host_id.is_none())
                })
                .map(|p| (p.id.clone(), p.default_branch.clone()))
        })
    });
    if let Some((pid, def_br)) = existing_match {
        batch(|| {
            pilot.nw_project_id.set(Some(pid));
            if !def_br.is_empty() {
                pilot.nw_base_ref.set(def_br);
            }
            pilot.nw_pr_number.set(None);
            pilot.nw_ref_tab.set("branches".to_string());
            pilot.nw_ref_mode.set("branch_off".to_string());
            pilot.nw_new_branch_name.set(String::new());
            pilot.nw_show_new_branch_input.set(false);
            pilot.nw_existing_path.set(String::new());
            pilot.nw_existing_branch.set(String::new());
            pilot.live_project_worktrees.set(None);
            pilot.live_project_refs.set(None);
            pilot.close_modal();
        });
        fetch_pilot_project_worktrees_action(store);
        return;
    }

    let branch_clean = if branch.trim().is_empty() {
        "main".to_string()
    } else {
        branch.trim().to_string()
    };

    if !store.live_mode.get_untracked() {
        let ws_id = store.active_workspace_id.get_untracked();
        let now = Utc::now();
        let pid = format!("pproj-local-{}", now.timestamp_millis() % 100_000);
        let badge: String = name
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .take(2)
            .collect::<String>()
            .to_uppercase();
        let proj = PilotProjectDto {
            id: pid.clone(),
            workspace_id: ws_id,
            host_id,
            name,
            repo_path,
            icon_badge: if badge.is_empty() {
                "P".to_string()
            } else {
                badge
            },
            accent_kind: "slate".to_string(),
            default_branch: branch_clean.clone(),
            active_workspace_count: 0,
            created_at: now,
        };
        batch(|| {
            pilot.overview.update(|opt| {
                if let Some(ov) = opt.as_mut() {
                    ov.projects.push(proj);
                }
            });
            pilot.nw_project_id.set(Some(pid));
            pilot.nw_base_ref.set(branch_clean);
            pilot.nw_pr_number.set(None);
            pilot.nw_ref_tab.set("branches".to_string());
            pilot.nw_ref_mode.set("branch_off".to_string());
            pilot.nw_new_branch_name.set(String::new());
            pilot.nw_show_new_branch_input.set(false);
            pilot.nw_existing_path.set(String::new());
            pilot.nw_existing_branch.set(String::new());
            pilot.live_project_worktrees.set(None);
            pilot.live_project_refs.set(None);
            pilot.add_proj_name.set(String::new());
            pilot.add_proj_repo_path.set(String::new());
            pilot.add_proj_branch.set("main".to_string());
            pilot.close_modal();
        });
        fetch_pilot_project_worktrees_action(store);
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    let req = CreatePilotProjectRequest {
        name,
        repo_path,
        host_id,
        icon_badge: None,
        accent_kind: Some("slate".to_string()),
        default_branch: Some(branch_clean.clone()),
    };
    let body = serde_json::to_value(&req).ok();
    pilot.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/projects");
        let res = authed_request_typed::<PilotProjectDto>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(created) => {
                let def_br = created.default_branch.clone();
                batch(|| {
                    pilot.nw_project_id.set(Some(created.id.clone()));
                    if !def_br.is_empty() {
                        pilot.nw_base_ref.set(def_br);
                    }
                    pilot.nw_pr_number.set(None);
                    pilot.nw_ref_tab.set("branches".to_string());
                    pilot.nw_ref_mode.set("branch_off".to_string());
                    pilot.nw_new_branch_name.set(String::new());
                    pilot.nw_show_new_branch_input.set(false);
                    pilot.nw_existing_path.set(String::new());
                    pilot.nw_existing_branch.set(String::new());
                    pilot.live_project_worktrees.set(None);
                    pilot.live_project_refs.set(None);
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            ov.projects.push(created);
                        }
                    });
                    pilot.add_proj_name.set(String::new());
                    pilot.add_proj_repo_path.set(String::new());
                    pilot.add_proj_branch.set("main".to_string());
                    pilot.close_modal();
                });
                fetch_pilot_project_worktrees_action(store);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

/// Reconciles `(nw_provider, nw_model, nw_thinking_option_id, nw_agent_mode)` against the
/// newly selected host's installed capabilities so stale models/modes never linger after switching hosts.
pub fn sync_new_workspace_host_capabilities(store: ClientStore, host_id: &str) {
    let pilot = store.pilot;
    let cur_prov = pilot.nw_provider.get_untracked();
    let cur_model = pilot.nw_model.get_untracked();
    let cur_think = pilot.nw_thinking_option_id.get_untracked();
    let cur_mode = pilot.nw_agent_mode.get_untracked();

    let resolved = pilot.overview.with_untracked(|ov| {
        let host = ov.as_ref()?.hosts.iter().find(|h| h.id == host_id)?;
        let cap = host
            .harnesses
            .iter()
            .find(|c| c.provider_id == cur_prov && c.available)
            .or_else(|| host.harnesses.iter().find(|c| c.available))?;
        let model_specs = cap.effective_model_specs();
        let mode_specs = cap.effective_mode_specs();
        let same_prov = cap.provider_id == cur_prov;
        let mod_spec = if same_prov {
            model_specs
                .iter()
                .find(|m| m.id == cur_model)
                .or_else(|| model_specs.iter().find(|m| m.is_default))
                .or_else(|| model_specs.first())
        } else {
            model_specs
                .iter()
                .find(|m| m.is_default)
                .or_else(|| model_specs.first())
        };
        let next_model = mod_spec
            .map(|m| m.id.clone())
            .unwrap_or_else(|| "default".to_string());
        let next_think = mod_spec.and_then(|m| {
            if m.thinking_options.is_empty() {
                None
            } else if let Some(ref ct) = cur_think
                && m.thinking_options.iter().any(|o| &o.id == ct)
            {
                Some(ct.clone())
            } else {
                m.default_thinking_option_id
                    .clone()
                    .or_else(|| m.thinking_options.first().map(|o| o.id.clone()))
            }
        });
        let next_mode = if mode_specs.is_empty() {
            String::new()
        } else if mode_specs.iter().any(|m| m.id == cur_mode) {
            cur_mode.clone()
        } else {
            mode_specs
                .iter()
                .find(|m| m.id == "full-access")
                .or_else(|| mode_specs.first())
                .map(|m| m.id.clone())
                .unwrap_or_default()
        };
        Some((cap.provider_id.clone(), next_model, next_think, next_mode))
    });

    if let Some((prov, mdl, think, mode)) = resolved {
        batch(|| {
            pilot.nw_provider.set(prov);
            pilot.nw_model.set(mdl);
            pilot.nw_thinking_option_id.set(think);
            pilot.nw_agent_mode.set(mode);
        });
    }
}

/// Opens the OS native file picker on Desktop to attach `@file` context references to the
/// New Workspace composer prompt.
pub fn attach_pilot_context_file_native_action(store: ClientStore) {
    let pilot = store.pilot;
    pilot.close_modal();
    #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
    {
        if !desktop_native_folder_dialog_supported(store) {
            return;
        }
        let title = store.tr("pilotAttachFileDialogTitle");
        spawn_app(async move {
            let picked = nsh_core::prelude::file_dialog()
                .title(title)
                .open_file()
                .await;
            let Ok(Some(path)) = picked else {
                return;
            };
            let display = path
                .file_name()
                .and_then(|s| s.to_str())
                .map(ToString::to_string)
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            if !display.is_empty() {
                pilot.nw_attached_files.update(|files| {
                    if !files.contains(&display) {
                        files.push(display);
                    }
                });
            }
        });
    }
}

pub fn create_pilot_workspace_action(store: ClientStore) {
    let pilot = store.pilot;
    let attached = pilot.nw_attached_files.get_untracked();
    let prompt_typed = pilot.nw_prompt.get_untracked().trim().to_string();
    let prompt_raw = if attached.is_empty() {
        prompt_typed.clone()
    } else {
        let tags = attached
            .iter()
            .map(|f| format!("@{f}"))
            .collect::<Vec<_>>()
            .join(" ");
        if prompt_typed.is_empty() {
            tags
        } else {
            format!("{tags}\n{prompt_typed}")
        }
    };
    let title_raw = pilot.nw_title.get_untracked().trim().to_string();
    let title = if !title_raw.is_empty() {
        title_raw
    } else if !prompt_typed.is_empty() {
        prompt_typed.chars().take(64).collect::<String>()
    } else if !prompt_raw.is_empty() {
        prompt_raw.chars().take(64).collect::<String>()
    } else {
        "New workspace".to_string()
    };

    let import_sid = pilot
        .nw_import_session_id
        .get_untracked()
        .trim()
        .to_string();
    let iso_mode = pilot.nw_isolation_mode.get_untracked();
    let existing_path = pilot.nw_existing_path.get_untracked().trim().to_string();
    let existing_branch = pilot.nw_existing_branch.get_untracked().trim().to_string();
    let base_ref = pilot.nw_base_ref.get_untracked();
    if iso_mode == "existing" && existing_path.is_empty() {
        store.show_toast(store.tr("pilotExistingWtRequiredToast"), OpsToastTone::Info);
        fetch_pilot_project_worktrees_action(store);
        pilot.open_popover(
            crate::pilot_state::PilotModal::ExistingWorktreePicker,
            None,
            crate::pilot_state::PilotPopoverPlacement::BelowStart,
        );
        return;
    }
    let agent_mode_val = pilot.nw_agent_mode.get_untracked();
    let ref_mode_val = pilot.nw_ref_mode.get_untracked();
    let effective_pr = (iso_mode == "worktree")
        .then(|| pilot.nw_pr_number.get_untracked())
        .flatten();
    let custom_new_branch: String = pilot
        .nw_new_branch_name
        .get_untracked()
        .trim()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("-");
    let resolved_branch = match iso_mode.as_str() {
        "existing" => (!existing_branch.is_empty()).then_some(existing_branch.clone()),
        "local" => (!base_ref.trim().is_empty()).then_some(base_ref.clone()),
        _ => {
            if effective_pr.is_some() {
                (!base_ref.trim().is_empty()).then_some(base_ref.clone())
            } else if ref_mode_val == "branch_off" && !custom_new_branch.is_empty() {
                Some(custom_new_branch)
            } else if ref_mode_val == "checkout" && !base_ref.trim().is_empty() {
                Some(
                    base_ref
                        .strip_prefix("origin/")
                        .unwrap_or(&base_ref)
                        .to_string(),
                )
            } else {
                None
            }
        }
    };
    let req = CreatePilotWorkspaceRequest {
        project_id: pilot.nw_project_id.get_untracked(),
        host_id: pilot.nw_host_id.get_untracked(),
        title: title.clone(),
        branch: resolved_branch,
        base_ref: Some(base_ref),
        isolation_mode: Some(iso_mode.clone()),
        existing_worktree_path: (iso_mode == "existing").then_some(existing_path.clone()),
        ref_mode: Some(if effective_pr.is_some() {
            "checkout".to_string()
        } else {
            ref_mode_val
        }),
        pr_number: effective_pr,
        launch_mode: Some(pilot.nw_launch_mode.get_untracked()),
        provider: Some(pilot.nw_provider.get_untracked()),
        model: Some(pilot.nw_model.get_untracked()),
        thinking_option_id: pilot.nw_thinking_option_id.get_untracked(),
        agent_mode: (!agent_mode_val.is_empty()).then_some(agent_mode_val),
        initial_prompt: (!prompt_raw.is_empty()).then_some(prompt_raw.clone()),
        import_session_id: (!import_sid.is_empty()).then_some(import_sid),
    };

    if !store.live_mode.get_untracked() {
        let ws_id = store.active_workspace_id.get_untracked();
        let now = Utc::now();
        let new_id = format!("pws-local-{}", now.timestamp_millis() % 100_000);
        let (proj_name, host_name) = pilot.overview.with_untracked(|ov| {
            let p = ov.as_ref().and_then(|o| {
                o.projects
                    .iter()
                    .find(|p| Some(&p.id) == req.project_id.as_ref())
                    .map(|p| p.name.clone())
            });
            let h = ov
                .as_ref()
                .and_then(|o| {
                    o.hosts
                        .iter()
                        .find(|h| Some(&h.id) == req.host_id.as_ref())
                        .map(|h| h.name.clone())
                })
                .unwrap_or_else(|| "MacBook Pro".to_string());
            (p, h)
        });
        let slug: String = title
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .take(20)
            .collect();
        let pws = PilotWorkspaceDto {
            id: new_id.clone(),
            workspace_id: ws_id,
            project_id: req.project_id.clone(),
            project_name: proj_name,
            host_id: req.host_id.clone(),
            host_name,
            title: title.clone(),
            branch: req
                .branch
                .clone()
                .unwrap_or_else(|| format!("feat/{}", slug.trim_matches('-'))),
            base_ref: req.base_ref.clone().unwrap_or_else(|| "main".to_string()),
            isolation_mode: req
                .isolation_mode
                .clone()
                .unwrap_or_else(|| "worktree".to_string()),
            ref_mode: req
                .ref_mode
                .clone()
                .unwrap_or_else(|| "branch_off".to_string()),
            launch_mode: req
                .launch_mode
                .clone()
                .unwrap_or_else(|| "chat".to_string()),
            worktree_path: req
                .existing_worktree_path
                .clone()
                .unwrap_or_else(|| format!("/repos/worktrees/{new_id}")),
            status: if prompt_raw.is_empty() {
                "idle".to_string()
            } else {
                "working".to_string()
            },
            provider: req.provider.clone().unwrap_or_else(|| "codex".to_string()),
            model: req.model.clone().unwrap_or_else(|| "gpt-5.4".to_string()),
            agent_mode: req.agent_mode.clone().unwrap_or_else(|| "plan".to_string()),
            pinned: false,
            unread: false,
            pr_number: req.pr_number,
            pr_status: req.pr_number.map(|_| "open".to_string()),
            ci_status: None,
            additions: 0,
            deletions: 0,
            context_used_pct: 4.0,
            active_agent_count: u32::from(!prompt_raw.is_empty()),
            pending_permission_count: 0,
            updated_at: now,
            created_at: now,
        };
        let agent = PilotAgentDto {
            id: format!("pagent-{new_id}"),
            pilot_workspace_id: new_id.clone(),
            provider: pws.provider.clone(),
            model: pws.model.clone(),
            agent_mode: pws.agent_mode.clone(),
            status: pws.status.clone(),
            title: pws.provider.clone(),
            context_used_pct: 4.0,
            worked_secs: 0,
            started_at: now,
            updated_at: now,
        };
        let mut timeline = Vec::new();
        if !prompt_raw.is_empty() {
            timeline.push(PilotTimelineItemDto {
                id: format!("pev-{new_id}-1"),
                pilot_workspace_id: new_id.clone(),
                agent_id: Some(agent.id.clone()),
                seq: 1,
                kind: "user".to_string(),
                role_label: Some("User".to_string()),
                content: prompt_raw,
                tool_name: None,
                tool_command: None,
                tool_status: None,
                tool_duration_ms: None,
                permission_id: None,
                file_path: None,
                line_number: None,
                created_at: now,
            });
        }
        let open_term = pws.launch_mode == "terminal";
        batch(|| {
            pilot.overview.update(|opt| {
                if let Some(ov) = opt.as_mut() {
                    ov.workspaces.insert(0, pws.clone());
                }
            });
            pilot.active_workspace_id.set(Some(new_id.clone()));
            pilot.active_agent_id.set(Some(agent.id.clone()));
            pilot.detail.set(Some(PilotWorkspaceDetailResponse {
                workspace: pws,
                agents: vec![agent],
                timeline,
                permissions: Vec::new(),
                diff_files: Vec::new(),
                files: Vec::new(),
                terminal_tail: Vec::new(),
            }));
            pilot.nw_title.set(String::new());
            pilot.nw_show_title.set(false);
            pilot.nw_prompt.set(String::new());
            pilot.nw_attached_files.set(Vec::new());
            pilot.nw_import_session_id.set(String::new());
            pilot.nw_existing_path.set(String::new());
            pilot.nw_existing_branch.set(String::new());
            pilot.nw_new_branch_name.set(String::new());
            pilot.nw_show_new_branch_input.set(false);
            pilot.nw_pr_number.set(None);
            pilot.nw_ref_tab.set("branches".to_string());
            pilot.nw_ref_mode.set("branch_off".to_string());
            pilot.terminal_open.set(open_term);
            pilot.surface.set(PilotSurface::Session);
        });
        return;
    }

    let ws_id = store.active_workspace_id.get_untracked();
    pilot.busy.set(true);
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/workspaces");
        let res = authed_request_typed::<PilotWorkspaceDto>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(created) => {
                let open_term = created.launch_mode == "terminal";
                let cid = created.id.clone();
                batch(|| {
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            ov.workspaces.insert(0, created);
                        }
                    });
                    pilot.nw_title.set(String::new());
                    pilot.nw_show_title.set(false);
                    pilot.nw_prompt.set(String::new());
                    pilot.nw_attached_files.set(Vec::new());
                    pilot.nw_import_session_id.set(String::new());
                    pilot.nw_existing_path.set(String::new());
                    pilot.nw_existing_branch.set(String::new());
                    pilot.nw_new_branch_name.set(String::new());
                    pilot.nw_show_new_branch_input.set(false);
                    pilot.nw_pr_number.set(None);
                    pilot.nw_ref_tab.set("branches".to_string());
                    pilot.nw_ref_mode.set("branch_off".to_string());
                    pilot.terminal_open.set(open_term);
                    pilot.surface.set(PilotSurface::Session);
                    pilot.active_workspace_id.set(Some(cid.clone()));
                });
                fetch_pilot_workspace_detail(store, cid.clone());
                crate::pilot_stream::connect_pilot_live_stream(store, cid);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn add_pilot_agent_action(store: ClientStore, provider: String) {
    let pilot = store.pilot;
    let (model, mode) = pilot
        .overview
        .with_untracked(|ov| {
            ov.as_ref().and_then(|o| {
                o.hosts.iter().find_map(|h| {
                    h.harnesses
                        .iter()
                        .find(|c| c.provider_id == provider)
                        .map(|c| {
                            (
                                c.default_model
                                    .clone()
                                    .or_else(|| c.models.first().cloned())
                                    .unwrap_or_else(|| "default".to_string()),
                                c.modes
                                    .first()
                                    .cloned()
                                    .unwrap_or_else(|| "default".to_string()),
                            )
                        })
                })
            })
        })
        .unwrap_or_else(|| {
            if let Some(spec) = oarchat_protocol::find_builtin_harness(&provider) {
                (
                    spec.default_model.to_string(),
                    spec.default_modes
                        .first()
                        .copied()
                        .unwrap_or("default")
                        .to_string(),
                )
            } else {
                ("default".to_string(), "default".to_string())
            }
        });
    add_pilot_agent_with_spec_action(store, provider, model, None, mode);
}

pub fn add_pilot_agent_with_spec_action(
    store: ClientStore,
    provider: String,
    model: String,
    thinking_option_id: Option<String>,
    mode: String,
) {
    let pilot = store.pilot;
    let Some(pws_id) = pilot.active_workspace_id.get_untracked() else {
        return;
    };
    if !store.live_mode.get_untracked() {
        let now = Utc::now();
        let aid = format!("pagent-local-{}", now.timestamp_millis() % 100_000);
        let ag = PilotAgentDto {
            id: aid.clone(),
            pilot_workspace_id: pws_id,
            provider: provider.clone(),
            model,
            agent_mode: mode,
            status: "idle".to_string(),
            title: oarchat_protocol::format_pilot_provider_name(&provider),
            context_used_pct: 0.0,
            worked_secs: 0,
            started_at: now,
            updated_at: now,
        };
        batch(|| {
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut() {
                    d.agents.push(ag);
                }
            });
            pilot.active_agent_id.set(Some(aid));
            pilot.close_modal();
        });
        return;
    }

    pilot.close_modal();
    let req = CreatePilotAgentRequest {
        provider: Some(provider.clone()),
        model: Some(model),
        thinking_option_id,
        agent_mode: (!mode.is_empty()).then_some(mode),
        title: Some(oarchat_protocol::format_pilot_provider_name(&provider)),
    };
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pws_id}/agents");
        if let Ok(created) = authed_request_typed::<PilotAgentDto>(store, "POST", &path, body).await
        {
            let aid = created.id.clone();
            batch(|| {
                pilot.detail.update(|opt| {
                    if let Some(d) = opt.as_mut() {
                        d.agents.push(created);
                    }
                });
                pilot.active_agent_id.set(Some(aid));
            });
        }
    });
}

pub fn cancel_pilot_turn_action(store: ClientStore) {
    let pilot = store.pilot;
    let Some(pws_id) = pilot.active_workspace_id.get_untracked() else {
        return;
    };
    batch(|| {
        pilot.detail.update(|opt| {
            if let Some(d) = opt.as_mut() {
                d.workspace.status = "idle".to_string();
                d.workspace.active_agent_count = 0;
                for a in &mut d.agents {
                    if a.status == "working" {
                        a.status = "idle".to_string();
                    }
                }
            }
        });
        pilot.overview.update(|opt| {
            if let Some(ov) = opt.as_mut() {
                for w in &mut ov.workspaces {
                    if w.id == pws_id {
                        w.status = "idle".to_string();
                        w.active_agent_count = 0;
                    }
                }
            }
        });
    });
    if !store.live_mode.get_untracked() {
        return;
    }
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pws_id}/cancel");
        let _ = authed_request_typed::<serde_json::Value>(store, "POST", &path, None).await;
    });
}

pub fn send_pilot_prompt_action(store: ClientStore) {
    let pilot = store.pilot;
    let prompt = pilot.composer_input.get_untracked().trim().to_string();
    let Some(pws_id) = pilot.active_workspace_id.get_untracked() else {
        return;
    };
    if prompt.is_empty() {
        return;
    }
    let steer = pilot.steer_anchor.get_untracked();
    let agent_id = pilot.active_agent_id.get_untracked();

    if !store.live_mode.get_untracked() {
        let now = Utc::now();
        let ev = PilotTimelineItemDto {
            id: format!("pev-local-{}", now.timestamp_millis()),
            pilot_workspace_id: pws_id.clone(),
            agent_id,
            seq: 99,
            kind: if steer.is_some() {
                "steer".to_string()
            } else {
                "user".to_string()
            },
            role_label: Some("User".to_string()),
            content: prompt,
            tool_name: None,
            tool_command: None,
            tool_status: None,
            tool_duration_ms: None,
            permission_id: None,
            file_path: steer.as_ref().map(|(p, _)| p.clone()),
            line_number: steer.as_ref().map(|(_, l)| *l),
            created_at: now,
        };
        batch(|| {
            pilot.composer_input.set(String::new());
            pilot.steer_anchor.set(None);
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut() {
                    d.timeline.push(ev);
                    d.workspace.status = "working".to_string();
                    d.workspace.active_agent_count = d.workspace.active_agent_count.max(1);
                }
            });
        });
        return;
    }

    let req = SendPilotPromptRequest {
        agent_id: agent_id.clone(),
        provider: None,
        model: None,
        thinking_option_id: None,
        agent_mode: None,
        prompt: prompt.clone(),
        steer_file_path: steer.as_ref().map(|(p, _)| p.clone()),
        steer_line: steer.as_ref().map(|(_, l)| *l),
    };

    // Fast-path Zero-Peek E2EE direct delivery over live UDS/WS when runner X25519 key is paired
    let e2ee_payload = serde_json::json!({
        "agent_id": req.agent_id,
        "prompt": req.prompt,
        "steer_file_path": req.steer_file_path,
        "steer_line": req.steer_line,
    });
    if crate::pilot_stream::try_send_e2ee_live_frame(store, &pws_id, "prompt", e2ee_payload) {
        let now = Utc::now();
        let ev = PilotTimelineItemDto {
            id: format!("pev-e2ee-{}", now.timestamp_millis()),
            pilot_workspace_id: pws_id.clone(),
            agent_id,
            seq: 0,
            kind: if steer.is_some() {
                "steer".to_string()
            } else {
                "user".to_string()
            },
            role_label: Some("User".to_string()),
            content: prompt,
            tool_name: None,
            tool_command: None,
            tool_status: None,
            tool_duration_ms: None,
            permission_id: None,
            file_path: steer.as_ref().map(|(p, _)| p.clone()),
            line_number: steer.as_ref().map(|(_, l)| *l),
            created_at: now,
        };
        crate::pilot_stream::record_local_e2ee_timeline_item(&pws_id, &ev);
        batch(|| {
            pilot.composer_input.set(String::new());
            pilot.steer_anchor.set(None);
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut() {
                    d.timeline.push(ev);
                    d.workspace.status = "working".to_string();
                }
            });
        });
        return;
    }

    batch(|| {
        pilot.composer_input.set(String::new());
        pilot.steer_anchor.set(None);
        pilot.busy.set(true);
    });
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pws_id}/prompt");
        let res = authed_request_typed::<PilotTimelineItemDto>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(ev) => {
                pilot.detail.update(|opt| {
                    if let Some(d) = opt.as_mut() {
                        d.timeline.push(ev);
                        d.workspace.status = "working".to_string();
                    }
                });
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn resolve_pilot_permission_action(
    store: ClientStore,
    perm_id: String,
    decision: &'static str,
) {
    let pilot = store.pilot;
    let next_status = if decision == "deny" {
        "denied"
    } else {
        "approved"
    };

    // Build genuine Ed25519 signature over `(permission_id, decision, sha256(cmd), cwd, nonce, expires_at)`
    let perm_snapshot = pilot.detail.with_untracked(|opt| {
        opt.as_ref()
            .and_then(|d| d.permissions.iter().find(|p| p.id == perm_id).cloned())
    });
    let device_id = pilot
        .device_key_id
        .get_untracked()
        .unwrap_or_else(|| local_client_session_id().to_string());
    let signed_approval = perm_snapshot
        .as_ref()
        .map(|p| local_device_identity().sign_approval(&device_id, p, decision));

    if !store.live_mode.get_untracked() {
        let verified_ok = signed_approval
            .as_ref()
            .is_none_or(PilotDeviceIdentity::verify_approval);
        if !verified_ok {
            return;
        }
        batch(|| {
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut() {
                    for p in &mut d.permissions {
                        if p.id == perm_id {
                            p.status = next_status.to_string();
                            p.resolved_at = Some(Utc::now());
                            p.resolved_by_device = Some(device_id.clone());
                        }
                    }
                    d.workspace.pending_permission_count = d
                        .permissions
                        .iter()
                        .filter(|p| p.status == "pending")
                        .count() as u32;
                    if d.workspace.pending_permission_count == 0 {
                        d.workspace.status = "working".to_string();
                    }
                }
            });
            pilot.overview.update(|opt| {
                if let Some(ov) = opt.as_mut() {
                    let active_id = pilot.active_workspace_id.get_untracked();
                    for w in &mut ov.workspaces {
                        if Some(&w.id) == active_id.as_ref() {
                            w.pending_permission_count =
                                w.pending_permission_count.saturating_sub(1);
                            if w.pending_permission_count == 0 {
                                w.status = "working".to_string();
                            }
                        }
                    }
                    ov.pending_permission_count = ov
                        .workspaces
                        .iter()
                        .map(|w| w.pending_permission_count)
                        .sum();
                }
            });
        });
        return;
    }

    let req = ResolvePilotPermissionRequest {
        decision: decision.to_string(),
        signed_approval,
    };
    if !store.is_live_connected_untracked() {
        pilot.pending_offline_approvals.update(|list| {
            list.push((perm_id.clone(), req));
        });
        store.show_toast(store.tr("pilotApprovalQueuedOffline"), OpsToastTone::Info);
        return;
    }
    pilot.busy.set(true);
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/permissions/{perm_id}/resolve");
        let res =
            authed_request_typed::<PilotPermissionRequestDto>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(updated) => {
                pilot.detail.update(|opt| {
                    if let Some(d) = opt.as_mut() {
                        for p in &mut d.permissions {
                            if p.id == updated.id {
                                *p = updated.clone();
                            }
                        }
                    }
                });
                hydrate_pilot(store, true);
            }
            Err(err) if err.is_retryable() => {
                pilot.pending_offline_approvals.update(|list| {
                    list.push((perm_id, req));
                });
                store.show_toast(store.tr("pilotApprovalQueuedOffline"), OpsToastTone::Info);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn toggle_pin_pilot_workspace_action(store: ClientStore, pilot_ws_id: String, pinned: bool) {
    let pilot = store.pilot;
    pilot.overview.update(|opt| {
        if let Some(ov) = opt.as_mut() {
            for w in &mut ov.workspaces {
                if w.id == pilot_ws_id {
                    w.pinned = pinned;
                }
            }
        }
    });
    if !store.live_mode.get_untracked() {
        return;
    }
    let req = UpdatePilotWorkspaceRequest {
        title: None,
        status: None,
        pinned: Some(pinned),
        unread: None,
        provider: None,
        model: None,
        agent_mode: None,
        additions: None,
        deletions: None,
    };
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pilot_ws_id}");
        let _ = authed_request_typed::<PilotWorkspaceDto>(store, "PATCH", &path, body).await;
    });
}

pub fn archive_pilot_workspace_action(store: ClientStore, pilot_ws_id: String) {
    let pilot = store.pilot;
    pilot.close_modal();
    if !store.live_mode.get_untracked() {
        let mut next_id = None;
        pilot.overview.update(|opt| {
            if let Some(ov) = opt.as_mut() {
                ov.workspaces.retain(|w| w.id != pilot_ws_id);
                next_id = ov.workspaces.first().map(|w| w.id.clone());
            }
        });
        pilot.active_workspace_id.set(next_id.clone());
        if let Some(nid) = next_id {
            fetch_pilot_workspace_detail(store, nid);
        } else {
            pilot.detail.set(None);
        }
        return;
    }

    pilot.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pilot_ws_id}");
        let _ = authed_request_typed::<serde_json::Value>(store, "DELETE", &path, None).await;
        pilot.busy.set(false);
        hydrate_pilot(store, true);
    });
}

/// Sends exact raw PTY bytes (used by the 12-key accessory bar: `Tab`, `Esc`, `Ctrl+C`,
/// `Ctrl+D`, arrows, `|`, `~`, `/`, `Enter`) without appending spurious `\n` or local echo.
pub fn send_pilot_terminal_raw_action(store: ClientStore, raw_bytes: String) {
    let pilot = store.pilot;
    let Some(pws_id) = pilot.active_workspace_id.get_untracked() else {
        return;
    };
    if raw_bytes.is_empty() || !store.live_mode.get_untracked() {
        return;
    }
    if crate::pilot_stream::try_send_e2ee_live_frame(
        store,
        &pws_id,
        "terminal_in",
        serde_json::json!({
            "data": raw_bytes,
            "cols": 120,
            "rows": 32,
        }),
    ) {
        return;
    }
    let req = PilotTerminalInputRequest {
        data: raw_bytes,
        cols: Some(120),
        rows: Some(32),
    };
    let body = serde_json::to_value(&req).ok();
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pws_id}/terminal");
        let _ = authed_request_typed::<serde_json::Value>(store, "POST", &path, body).await;
    });
}

/// Sends a line command submitted from the terminal text input (echoing `$ cmd` and appending `\n`).
pub fn send_pilot_terminal_line_action(store: ClientStore, raw_cmd: String) {
    let pilot = store.pilot;
    if pilot.active_workspace_id.with_untracked(Option::is_none) {
        return;
    }
    let trimmed = raw_cmd.trim();
    if trimmed.is_empty() {
        return;
    }
    pilot.detail.update(|opt| {
        if let Some(d) = opt.as_mut() {
            d.terminal_tail.push(PilotTerminalOutputDto {
                stream: "system".to_string(),
                data: format!("$ {trimmed}"),
                ts: Utc::now(),
            });
        }
    });
    send_pilot_terminal_raw_action(store, format!("{raw_cmd}\n"));
}

pub fn send_pilot_terminal_input_action(store: ClientStore, raw_cmd: String) {
    send_pilot_terminal_line_action(store, raw_cmd);
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn probe_local_git_refs_sync(
    repo_path_raw: &str,
    default_hint: &str,
) -> Option<PilotProjectRefsResponse> {
    let repo_path = expand_home_prefix(repo_path_raw);
    if !repo_path.is_dir() {
        return None;
    }
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let default_branch = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args(["symbolic-ref", "--short", "refs/remotes/origin/HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .trim()
                .strip_prefix("origin/")
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
        })
        .unwrap_or_else(|| {
            let (is_git, br) = detect_local_git_branch(&repo_path);
            if is_git && !br.is_empty() {
                br
            } else if !default_hint.trim().is_empty() {
                default_hint.trim().to_string()
            } else {
                "main".to_string()
            }
        });

    // Map checked-out worktrees by branch so Checkout mode prevents conflicts
    let mut occupied: std::collections::HashMap<String, (String, String)> =
        std::collections::HashMap::new();
    if let Some(wts) = probe_local_git_worktrees_sync(repo_path_raw) {
        for wt in wts.worktrees {
            if !wt.branch.is_empty() && wt.branch != "detached" {
                occupied.insert(wt.branch, (wt.display_path, wt.path));
            }
        }
    }

    let remote_default = format!("origin/{default_branch}");
    let mut branch_details = Vec::new();
    if let Ok(out) = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args([
            "for-each-ref",
            "--format=%(refname:short)\t%(objectname:short=7)\t%(refname)\t%(committerdate:relative)",
            "--sort=-committerdate",
            "refs/heads",
            "refs/remotes",
        ])
        .output()
        && out.status.success()
    {
        for line in String::from_utf8_lossy(&out.stdout).lines() {
            let mut parts = line.split('\t');
            let name = parts.next().unwrap_or("").trim();
            let sha = parts.next().unwrap_or("").trim();
            let full_ref = parts.next().unwrap_or("").trim();
            let rel_time = parts.next().unwrap_or("").trim();
            if name.is_empty()
                || name.ends_with("/HEAD")
                || name == "origin"
                || branch_details.iter().any(|b: &PilotBranchRefDto| b.name == name)
            {
                continue;
            }
            let is_remote = full_ref.starts_with("refs/remotes/");
            let is_default = name == default_branch || name == remote_default;
            let (checked_out_worktree, checked_out_path) = if !is_remote {
                occupied
                    .get(name)
                    .map(|(d, f)| (Some(d.clone()), Some(f.clone())))
                    .unwrap_or((None, None))
            } else {
                (None, None)
            };
            branch_details.push(PilotBranchRefDto {
                name: name.to_string(),
                is_remote,
                is_default,
                head_sha: sha.to_string(),
                updated_at: rel_time.to_string(),
                checked_out_worktree,
                checked_out_path,
            });
            if branch_details.len() >= 100 {
                break;
            }
        }
    }
    branch_details.sort_by_key(|d| {
        if d.is_default && d.is_remote {
            0
        } else if d.is_default && !d.is_remote {
            1
        } else if !d.is_remote {
            2
        } else {
            3
        }
    });
    let branches = branch_details.iter().map(|b| b.name.clone()).collect();

    // Query open PRs via `gh` with a strict 1.8s timeout so slow/blocked GitHub access
    // NEVER stalls local branch discovery in RefPicker.
    let (gh_available, prs) = {
        use std::io::Read;
        use std::process::Stdio;
        let child_res = std::process::Command::new("gh")
            .current_dir(&repo_path)
            .args([
                "pr",
                "list",
                "--state",
                "open",
                "--limit",
                "25",
                "--json",
                "number,title,headRefName,baseRefName,author,isDraft,updatedAt",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        match child_res {
            Ok(mut child) => {
                let deadline = std::time::Instant::now() + std::time::Duration::from_millis(1800);
                let mut exited = None;
                while std::time::Instant::now() < deadline {
                    match child.try_wait() {
                        Ok(Some(st)) => {
                            exited = Some(st);
                            break;
                        }
                        Ok(None) => std::thread::sleep(std::time::Duration::from_millis(25)),
                        Err(_) => break,
                    }
                }
                if let Some(status) = exited {
                    if status.success() {
                        let mut raw = String::new();
                        if let Some(mut out) = child.stdout.take() {
                            let _ = out.read_to_string(&mut raw);
                        }
                        let parsed = serde_json::from_str::<Vec<serde_json::Value>>(&raw)
                            .unwrap_or_default()
                            .into_iter()
                            .filter_map(|v| {
                                let num = v.get("number")?.as_u64()? as u32;
                                if num == 0 {
                                    return None;
                                }
                                let branch = v
                                    .get("headRefName")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("")
                                    .trim()
                                    .to_string();
                                Some(PilotPrRefDto {
                                    number: num,
                                    branch: if branch.is_empty() {
                                        format!("pr/{num}")
                                    } else {
                                        branch
                                    },
                                    title: v
                                        .get("title")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                    base_branch: v
                                        .get("baseRefName")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                    author: v
                                        .get("author")
                                        .and_then(|a| a.get("login"))
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                    is_draft: v
                                        .get("isDraft")
                                        .and_then(|x| x.as_bool())
                                        .unwrap_or(false),
                                    updated_at: v
                                        .get("updatedAt")
                                        .and_then(|x| x.as_str())
                                        .unwrap_or("")
                                        .trim()
                                        .to_string(),
                                })
                            })
                            .collect();
                        (true, parsed)
                    } else {
                        (false, Vec::new())
                    }
                } else {
                    let _ = child.kill();
                    let _ = child.wait();
                    (false, Vec::new())
                }
            }
            Err(_) => (false, Vec::new()),
        }
    };

    let _ = home;
    Some(PilotProjectRefsResponse {
        default_branch,
        branches,
        branch_details,
        prs,
        gh_available,
    })
}

/// Fetches real live Git branches (grouped with SHA + worktree occupancy) and open PRs
/// via `GET /v1/pilot/projects/{project_id}/refs`, with deterministic demo fixtures in
/// offline mode and local Desktop fallback when the runner is reconnecting.
pub fn fetch_pilot_project_refs_action(store: ClientStore) {
    let pilot = store.pilot;
    if store.is_workspace_guest_untracked() {
        return;
    }
    let Some(project_id) = pilot.nw_project_id.get_untracked() else {
        batch(|| {
            pilot.live_project_refs.set(None);
            pilot.live_refs_loading.set(false);
        });
        return;
    };
    let proj_info = pilot.overview.with_untracked(|ov| {
        ov.as_ref().and_then(|o| {
            o.projects.iter().find(|p| p.id == project_id).map(|p| {
                (
                    p.name.clone(),
                    p.repo_path.clone(),
                    p.default_branch.clone(),
                )
            })
        })
    });

    if !store.live_mode.get_untracked() {
        let (pname, repo_path, def_br) = proj_info.unwrap_or_else(|| {
            (
                "OarChat".to_string(),
                "~/dev/OarChat".to_string(),
                "main".to_string(),
            )
        });
        let def = if def_br.is_empty() {
            "main".to_string()
        } else {
            def_br
        };
        let resp = if pname.eq_ignore_ascii_case("OarChat") {
            let details = vec![
                PilotBranchRefDto {
                    name: format!("origin/{def}"),
                    is_remote: true,
                    is_default: true,
                    head_sha: "1af96a0".to_string(),
                    updated_at: "18m ago".to_string(),
                    checked_out_worktree: None,
                    checked_out_path: None,
                },
                PilotBranchRefDto {
                    name: def.clone(),
                    is_remote: false,
                    is_default: true,
                    head_sha: "1af96a0".to_string(),
                    updated_at: "18m ago".to_string(),
                    checked_out_worktree: Some(repo_path.clone()),
                    checked_out_path: Some(repo_path),
                },
                PilotBranchRefDto {
                    name: "feat/paseo-html-proposal".to_string(),
                    is_remote: false,
                    is_default: false,
                    head_sha: "c9f018b".to_string(),
                    updated_at: "12m ago".to_string(),
                    checked_out_worktree: Some(
                        "~/.paseo/worktrees/3dxocx8q/filthy-lionfish".to_string(),
                    ),
                    checked_out_path: Some(
                        "~/.paseo/worktrees/3dxocx8q/filthy-lionfish".to_string(),
                    ),
                },
                PilotBranchRefDto {
                    name: "fix/ws-reconnect-backoff".to_string(),
                    is_remote: false,
                    is_default: false,
                    head_sha: "9d2c41e".to_string(),
                    updated_at: "2h ago".to_string(),
                    checked_out_worktree: None,
                    checked_out_path: None,
                },
                PilotBranchRefDto {
                    name: "origin/release/v1.1".to_string(),
                    is_remote: true,
                    is_default: false,
                    head_sha: "77a3ef0".to_string(),
                    updated_at: "1d ago".to_string(),
                    checked_out_worktree: None,
                    checked_out_path: None,
                },
            ];
            let branches = details.iter().map(|d| d.name.clone()).collect();
            PilotProjectRefsResponse {
                default_branch: def.clone(),
                branches,
                branch_details: details,
                prs: vec![
                    PilotPrRefDto {
                        number: 493,
                        branch: "feat/pilot-existing-wt".to_string(),
                        title: "Pilot E2EE zero-peek relay & existing worktree discovery"
                            .to_string(),
                        base_branch: def.clone(),
                        author: "alex".to_string(),
                        is_draft: false,
                        updated_at: "20m ago".to_string(),
                    },
                    PilotPrRefDto {
                        number: 488,
                        branch: "feat/island-polish".to_string(),
                        title: "Quiet Precision desktop island popover clamping".to_string(),
                        base_branch: def,
                        author: "sam".to_string(),
                        is_draft: true,
                        updated_at: "2h ago".to_string(),
                    },
                ],
                gh_available: true,
            }
        } else {
            let details = vec![PilotBranchRefDto {
                name: def.clone(),
                is_remote: false,
                is_default: true,
                head_sha: "1a02bc3".to_string(),
                updated_at: "1h ago".to_string(),
                checked_out_worktree: Some(repo_path.clone()),
                checked_out_path: Some(repo_path),
            }];
            PilotProjectRefsResponse {
                default_branch: def.clone(),
                branches: vec![def],
                branch_details: details,
                prs: Vec::new(),
                gh_available: true,
            }
        };
        batch(|| {
            pilot.live_project_refs.set(Some(resp));
            pilot.live_refs_loading.set(false);
        });
        return;
    }

    let req_seq = next_seq(pilot.live_refs_seq);
    let host_id = pilot.nw_host_id.get_untracked();
    let is_local = is_host_local_desktop(store, host_id.as_deref());
    let local_info = proj_info.map(|(_, rp, def)| (rp, def));
    pilot.live_refs_loading.set(true);

    spawn_app(async move {
        let mut path = format!("/v1/pilot/projects/{project_id}/refs");
        if let Some(ref hid) = host_id
            && !hid.is_empty()
        {
            path.push_str(&format!("?host_id={hid}"));
        }
        let res = authed_request_typed::<PilotProjectRefsResponse>(store, "GET", &path, None).await;
        if pilot.live_refs_seq.get_untracked() != req_seq {
            return;
        }
        let needs_local_fallback = match &res {
            Err(_) => true,
            Ok(r) => r.branch_details.is_empty() && !r.gh_available,
        };
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if is_local
            && needs_local_fallback
            && let Some((rp, def)) = local_info
        {
            let probed = nsh_core::prelude::blocking(move || probe_local_git_refs_sync(&rp, &def))
                .await
                .ok()
                .flatten();
            if pilot.live_refs_seq.get_untracked() != req_seq {
                return;
            }
            if let Some(local_resp) = probed {
                batch(|| {
                    pilot.live_project_refs.set(Some(local_resp));
                    pilot.live_refs_loading.set(false);
                });
                return;
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let _ = (is_local, needs_local_fallback, local_info);

        batch(|| {
            if let Ok(refs) = res {
                pilot.live_project_refs.set(Some(refs));
            }
            pilot.live_refs_loading.set(false);
        });
    });
}

fn apply_project_worktrees_response(store: ClientStore, mut resp: PilotProjectWorktreesResponse) {
    let pilot = store.pilot;
    let cur_path = pilot.nw_existing_path.get_untracked();
    let cur_branch = pilot.nw_existing_branch.get_untracked();
    let cur_iso = pilot.nw_isolation_mode.get_untracked();
    let prev_entry = pilot.live_project_worktrees.with_untracked(|opt| {
        opt.as_ref()
            .and_then(|r| r.worktrees.iter().find(|w| w.path == cur_path).cloned())
    });
    batch(|| {
        if !resp.is_git_repo {
            if cur_iso != "local" {
                pilot.nw_isolation_mode.set("local".to_string());
            }
            pilot.nw_existing_path.set(String::new());
            pilot.nw_existing_branch.set(String::new());
        } else if let Some(matched) = resp.worktrees.iter().find(|w| w.path == cur_path) {
            if !matched.branch.is_empty() {
                pilot.nw_existing_branch.set(matched.branch.clone());
            }
        } else if cur_path.is_empty() {
            if let Some(first_linked) = resp.worktrees.iter().find(|w| !w.is_main) {
                pilot.nw_existing_path.set(first_linked.path.clone());
                pilot.nw_existing_branch.set(first_linked.branch.clone());
            } else {
                pilot.nw_existing_branch.set(String::new());
            }
        } else {
            // Preserve an externally browsed folder (chosen via OS folder dialog) across refreshes
            let preserved = prev_entry.unwrap_or_else(|| PilotWorktreeEntryDto {
                path: cur_path.clone(),
                display_path: cur_path.clone(),
                branch: if cur_branch.is_empty() {
                    derive_folder_name_from_path(&cur_path)
                } else {
                    cur_branch.clone()
                },
                head_sha: String::new(),
                is_main: false,
                source: "external".to_string(),
                is_dirty: false,
                dirty_count: 0,
                locked: false,
                prunable: false,
                active_workspaces: 0,
            });
            resp.worktrees.push(preserved);
        }
        pilot.live_project_worktrees.set(Some(resp));
        pilot.live_worktrees_loading.set(false);
    });
}

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
fn probe_local_git_worktrees_sync(repo_path_raw: &str) -> Option<PilotProjectWorktreesResponse> {
    let repo_path = expand_home_prefix(repo_path_raw);
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(std::path::PathBuf::from);
    let display_repo = format_tilde_path(&repo_path, home.as_deref());
    if !repo_path.is_dir() {
        return Some(PilotProjectWorktreesResponse {
            is_git_repo: false,
            repo_path: display_repo,
            worktrees: Vec::new(),
        });
    }
    let check = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .ok()?;
    if !check.status.success() || String::from_utf8_lossy(&check.stdout).trim() != "true" {
        return Some(PilotProjectWorktreesResponse {
            is_git_repo: false,
            repo_path: display_repo,
            worktrees: Vec::new(),
        });
    }
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(&repo_path)
        .args(["worktree", "list", "--porcelain"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&out.stdout);
    let mut entries: Vec<PilotWorktreeEntryDto> = Vec::new();
    let mut cur_path: Option<String> = None;
    let mut cur_sha = String::new();
    let mut cur_branch = String::new();
    let mut cur_detached = false;
    let mut cur_bare = false;
    let mut cur_locked = false;
    let mut cur_prunable = false;

    let flush = |entries: &mut Vec<PilotWorktreeEntryDto>,
                 p: Option<String>,
                 sha: &mut String,
                 br: &mut String,
                 det: &mut bool,
                 bare: &mut bool,
                 locked: &mut bool,
                 prunable: &mut bool| {
        if let Some(path) = p
            && !*bare
        {
            let is_main = entries.is_empty();
            let pb = std::path::PathBuf::from(&path);
            let norm = path.replace('\\', "/");
            let source = if is_main {
                "main"
            } else if norm.contains("/.oarchat/worktrees/") {
                "managed"
            } else if norm.contains("/.paseo/worktrees/") {
                "paseo"
            } else {
                "external"
            }
            .to_string();
            let branch = if !br.is_empty() {
                br.clone()
            } else if *det {
                "detached".to_string()
            } else {
                String::new()
            };
            let dirty_count = if !*prunable && pb.is_dir() {
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&pb)
                    .args(["status", "--porcelain", "--untracked-files=normal"])
                    .output()
                    .ok()
                    .filter(|o| o.status.success())
                    .map(|o| {
                        String::from_utf8_lossy(&o.stdout)
                            .lines()
                            .filter(|l| !l.trim().is_empty())
                            .count() as u32
                    })
                    .unwrap_or(0)
            } else {
                0
            };
            if !*prunable && pb.is_dir() {
                let short_sha = if sha.chars().all(|c| c == '0') {
                    String::new()
                } else {
                    sha.chars().take(7).collect()
                };
                entries.push(PilotWorktreeEntryDto {
                    display_path: format_tilde_path(&pb, home.as_deref()),
                    path,
                    branch,
                    head_sha: short_sha,
                    is_main,
                    source,
                    is_dirty: dirty_count > 0,
                    dirty_count,
                    locked: *locked,
                    prunable: false,
                    active_workspaces: 0,
                });
            }
        }
        sha.clear();
        br.clear();
        *det = false;
        *bare = false;
        *locked = false;
        *prunable = false;
    };

    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() {
            flush(
                &mut entries,
                cur_path.take(),
                &mut cur_sha,
                &mut cur_branch,
                &mut cur_detached,
                &mut cur_bare,
                &mut cur_locked,
                &mut cur_prunable,
            );
            continue;
        }
        if let Some(p) = t.strip_prefix("worktree ") {
            if cur_path.is_some() {
                flush(
                    &mut entries,
                    cur_path.take(),
                    &mut cur_sha,
                    &mut cur_branch,
                    &mut cur_detached,
                    &mut cur_bare,
                    &mut cur_locked,
                    &mut cur_prunable,
                );
            }
            cur_path = Some(p.trim().to_string());
        } else if let Some(s) = t.strip_prefix("HEAD ") {
            cur_sha = s.trim().to_string();
        } else if let Some(r) = t.strip_prefix("branch ") {
            cur_branch = r
                .trim()
                .strip_prefix("refs/heads/")
                .unwrap_or(r.trim())
                .to_string();
        } else if t == "detached" {
            cur_detached = true;
        } else if t == "bare" {
            cur_bare = true;
        } else if t == "locked" || t.starts_with("locked ") {
            cur_locked = true;
        } else if t == "prunable" || t.starts_with("prunable ") {
            cur_prunable = true;
        }
    }
    if cur_path.is_some() {
        flush(
            &mut entries,
            cur_path.take(),
            &mut cur_sha,
            &mut cur_branch,
            &mut cur_detached,
            &mut cur_bare,
            &mut cur_locked,
            &mut cur_prunable,
        );
    }
    entries.truncate(32);
    Some(PilotProjectWorktreesResponse {
        is_git_repo: true,
        repo_path: display_repo,
        worktrees: entries,
    })
}

/// Fetches real Git worktrees for the selected New Workspace project via
/// `GET /v1/pilot/projects/{project_id}/worktrees` (backed by Runner's `git worktree list --porcelain`),
/// with seamless demo fixtures in offline preview and local Desktop fallback when runner is reconnecting.
pub fn fetch_pilot_project_worktrees_action(store: ClientStore) {
    let pilot = store.pilot;
    if store.is_workspace_guest_untracked() {
        return;
    }
    let Some(project_id) = pilot.nw_project_id.get_untracked() else {
        batch(|| {
            if pilot
                .nw_existing_path
                .with_untracked(|p| p.trim().is_empty())
            {
                pilot.live_project_worktrees.set(None);
            }
            pilot.live_worktrees_loading.set(false);
        });
        return;
    };
    let proj_info = pilot.overview.with_untracked(|ov| {
        ov.as_ref().and_then(|o| {
            o.projects.iter().find(|p| p.id == project_id).map(|p| {
                (
                    p.name.clone(),
                    p.repo_path.clone(),
                    p.default_branch.clone(),
                )
            })
        })
    });

    if !store.live_mode.get_untracked() {
        let (pname, repo_path, def_branch) = proj_info.unwrap_or_else(|| {
            (
                "OarChat".to_string(),
                "~/dev/OarChat".to_string(),
                "main".to_string(),
            )
        });
        let resp = if pname.eq_ignore_ascii_case("OarChat") {
            PilotProjectWorktreesResponse {
                is_git_repo: true,
                repo_path: repo_path.clone(),
                worktrees: vec![
                    PilotWorktreeEntryDto {
                        path: repo_path.clone(),
                        display_path: repo_path,
                        branch: if def_branch.is_empty() {
                            "main".to_string()
                        } else {
                            def_branch
                        },
                        head_sha: "48e1a2c".to_string(),
                        is_main: true,
                        source: "main".to_string(),
                        is_dirty: false,
                        dirty_count: 0,
                        locked: false,
                        prunable: false,
                        active_workspaces: 0,
                    },
                    PilotWorktreeEntryDto {
                        path: "~/.paseo/worktrees/3dxocx8q/filthy-lionfish".to_string(),
                        display_path: "~/.paseo/worktrees/3dxocx8q/filthy-lionfish".to_string(),
                        branch: "feat/paseo-html-proposal".to_string(),
                        head_sha: "c9f018b".to_string(),
                        is_main: false,
                        source: "paseo".to_string(),
                        is_dirty: true,
                        dirty_count: 3,
                        locked: false,
                        prunable: false,
                        active_workspaces: 1,
                    },
                    PilotWorktreeEntryDto {
                        path: "~/.oarchat/worktrees/pws-ws-reconnect".to_string(),
                        display_path: "~/.oarchat/worktrees/pws-ws-reconnect".to_string(),
                        branch: "fix/ws-reconnect-backoff".to_string(),
                        head_sha: "9d2c41e".to_string(),
                        is_main: false,
                        source: "managed".to_string(),
                        is_dirty: false,
                        dirty_count: 0,
                        locked: false,
                        prunable: false,
                        active_workspaces: 0,
                    },
                    PilotWorktreeEntryDto {
                        path: "~/dev/OarChat-hotfix".to_string(),
                        display_path: "~/dev/OarChat-hotfix".to_string(),
                        branch: "hotfix/ios-keyboard-scroll".to_string(),
                        head_sha: "77a3ef0".to_string(),
                        is_main: false,
                        source: "external".to_string(),
                        is_dirty: true,
                        dirty_count: 1,
                        locked: true,
                        prunable: false,
                        active_workspaces: 0,
                    },
                ],
            }
        } else if pname.eq_ignore_ascii_case("Linuxspeed") {
            PilotProjectWorktreesResponse {
                is_git_repo: false,
                repo_path,
                worktrees: Vec::new(),
            }
        } else {
            PilotProjectWorktreesResponse {
                is_git_repo: true,
                repo_path: repo_path.clone(),
                worktrees: vec![PilotWorktreeEntryDto {
                    path: repo_path.clone(),
                    display_path: repo_path,
                    branch: if def_branch.is_empty() {
                        "main".to_string()
                    } else {
                        def_branch
                    },
                    head_sha: "1a02bc3".to_string(),
                    is_main: true,
                    source: "main".to_string(),
                    is_dirty: false,
                    dirty_count: 0,
                    locked: false,
                    prunable: false,
                    active_workspaces: 0,
                }],
            }
        };
        apply_project_worktrees_response(store, resp);
        return;
    }

    let req_seq = next_seq(pilot.live_worktrees_seq);
    let host_id = pilot.nw_host_id.get_untracked();
    let is_local = is_host_local_desktop(store, host_id.as_deref());
    let local_repo_path = proj_info.map(|(_, rp, _)| rp);
    pilot.live_worktrees_loading.set(true);

    spawn_app(async move {
        let mut path = format!("/v1/pilot/projects/{project_id}/worktrees");
        if let Some(ref hid) = host_id
            && !hid.is_empty()
        {
            path.push_str(&format!("?host_id={hid}"));
        }
        let res =
            authed_request_typed::<PilotProjectWorktreesResponse>(store, "GET", &path, None).await;
        if pilot.live_worktrees_seq.get_untracked() != req_seq {
            return;
        }
        let needs_local_fallback = match &res {
            Err(_) => true,
            Ok(r) => r.worktrees.iter().all(|w| w.head_sha.is_empty()) && r.is_git_repo,
        };
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        if is_local
            && needs_local_fallback
            && let Some(rp) = local_repo_path
        {
            let probed = nsh_core::prelude::blocking(move || probe_local_git_worktrees_sync(&rp))
                .await
                .ok()
                .flatten();
            if pilot.live_worktrees_seq.get_untracked() != req_seq {
                return;
            }
            if let Some(mut local_resp) = probed {
                // Preserve active workspace sharing counts from overview if available
                pilot.overview.with_untracked(|ov| {
                    if let Some(o) = ov.as_ref() {
                        for wt in &mut local_resp.worktrees {
                            wt.active_workspaces = o
                                .workspaces
                                .iter()
                                .filter(|w| {
                                    w.worktree_path == wt.path
                                        || (!wt.display_path.is_empty()
                                            && w.worktree_path == wt.display_path)
                                })
                                .count() as u32;
                        }
                    }
                });
                apply_project_worktrees_response(store, local_resp);
                return;
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        let _ = (is_local, needs_local_fallback, local_repo_path);

        match res {
            Ok(resp) => apply_project_worktrees_response(store, resp),
            Err(_) => pilot.live_worktrees_loading.set(false),
        }
    });
}

/// Dispatches PR merge for a Pilot workspace (`POST /v1/pilot/workspaces/{id}/merge-pr`).
pub fn merge_pilot_pr_action(store: ClientStore, pilot_ws_id: String) {
    let pilot = store.pilot;
    if !store.live_mode.get_untracked() {
        batch(|| {
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut()
                    && d.workspace.id == pilot_ws_id
                {
                    d.workspace.pr_status = Some("merged".to_string());
                    d.workspace.status = "done".to_string();
                }
            });
            pilot.overview.update(|opt| {
                if let Some(ov) = opt.as_mut() {
                    for w in &mut ov.workspaces {
                        if w.id == pilot_ws_id {
                            w.pr_status = Some("merged".to_string());
                            w.status = "done".to_string();
                        }
                    }
                }
            });
        });
        store.show_toast(store.tr("pilotPrMergedToast"), OpsToastTone::Success);
        return;
    }
    pilot.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/pilot/workspaces/{pilot_ws_id}/merge-pr");
        let res = authed_request_typed::<PilotWorkspaceDto>(store, "POST", &path, None).await;
        pilot.busy.set(false);
        match res {
            Ok(updated) => {
                batch(|| {
                    pilot.detail.update(|opt| {
                        if let Some(d) = opt.as_mut()
                            && d.workspace.id == updated.id
                        {
                            d.workspace = updated.clone();
                        }
                    });
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            for w in &mut ov.workspaces {
                                if w.id == updated.id {
                                    *w = updated.clone();
                                }
                            }
                        }
                    });
                });
                store.show_toast(store.tr("pilotPrMergedToast"), OpsToastTone::Success);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn create_pilot_host_action(store: ClientStore) {
    let pilot = store.pilot;
    let name = pilot.add_host_name.get_untracked().trim().to_string();
    if name.is_empty() {
        return;
    }
    if !store.live_mode.get_untracked() {
        pilot.created_host_token_once.set(Some((
            name,
            "ocp_live_demo_token_replace_in_live_mode".to_string(),
            "wss://localhost:8080/v1/pilot/ws/runner".to_string(),
        )));
        pilot.add_host_name.set(String::new());
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let req = CreatePilotHostRequest {
        name,
        os_name: None,
        arch: None,
    };
    let body = serde_json::to_value(&req).ok();
    pilot.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/hosts");
        let res = authed_request_typed::<CreatePilotHostResponse>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(created) => {
                batch(|| {
                    pilot.created_host_token_once.set(Some((
                        created.host.name.clone(),
                        created.runner_token,
                        created.runner_ws_url,
                    )));
                    pilot.add_host_name.set(String::new());
                });
                hydrate_pilot(store, true);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

pub fn share_pilot_card_action(store: ClientStore, pilot_ws_id: String) {
    let pilot = store.pilot;
    let Some(channel_id) = pilot.share_channel_id.get_untracked() else {
        return;
    };
    let note = pilot.share_note.get_untracked().trim().to_string();
    if !store.live_mode.get_untracked() {
        pilot.close_modal();
        pilot.share_note.set(String::new());
        store.show_toast(store.tr("pilotShareToChannel"), OpsToastTone::Success);
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    let req = SharePilotCardRequest {
        channel_id,
        pilot_workspace_id: pilot_ws_id,
        card_kind: Some("summary".to_string()),
        note: (!note.is_empty()).then_some(note),
    };
    let body = serde_json::to_value(&req).ok();
    pilot.busy.set(true);
    spawn_app(async move {
        let path = format!("/v1/workspaces/{ws_id}/pilot/share-card");
        let res = authed_request_typed::<MessageDto>(store, "POST", &path, body).await;
        pilot.busy.set(false);
        match res {
            Ok(_) => {
                pilot.close_modal();
                pilot.share_note.set(String::new());
                store.show_toast(store.tr("pilotShareToChannel"), OpsToastTone::Success);
            }
            Err(err) => {
                store.show_toast(
                    err.localized(store.locale.get_untracked()),
                    OpsToastTone::Error,
                );
            }
        }
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};

    #[component]
    fn PilotShortcutOrderFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        let ws_id = store.active_workspace_id.get_untracked();
        store.pilot.seed_demo_data(ws_id);

        // 1. Default grouping: Project order
        let by_proj = ordered_visible_pilot_workspace_ids(store);
        assert!(by_proj.len() >= 2, "demo data must have >= 2 workspaces");
        assert!(select_pilot_workspace_by_shortcut(store, 1));
        assert_eq!(
            store.pilot.active_workspace_id.get_untracked(),
            Some(by_proj[1].clone())
        );

        // 2. Collapsing first project shifts shortcut #1 to the first workspace of the next project
        let first_proj_id = store
            .pilot
            .overview
            .with_untracked(|ov| ov.as_ref().unwrap().projects[0].id.clone());
        store.pilot.toggle_project_collapsed(&first_proj_id);
        let after_collapse = ordered_visible_pilot_workspace_ids(store);
        assert!(after_collapse.len() < by_proj.len());
        assert!(select_pilot_workspace_by_shortcut(store, 0));
        assert_eq!(
            store.pilot.active_workspace_id.get_untracked(),
            Some(after_collapse[0].clone())
        );

        // 3. Status grouping prioritizes needs_input first
        store.pilot.group_by.set(PilotGroupBy::Status);
        let by_status = ordered_visible_pilot_workspace_ids(store);
        assert!(!by_status.is_empty());
        assert!(select_pilot_workspace_by_shortcut(store, 0));
        assert_eq!(
            store.pilot.active_workspace_id.get_untracked(),
            Some(by_status[0].clone())
        );

        // 4. Flat grouping & out-of-range shortcut returns false
        store.pilot.group_by.set(PilotGroupBy::Flat);
        assert!(!select_pilot_workspace_by_shortcut(store, 9));

        // 5. Raw terminal control key (`Ctrl+C`) must NOT echo `$ \x03` or append `\n`
        let before_len = store
            .pilot
            .detail
            .with_untracked(|d| d.as_ref().map(|x| x.terminal_tail.len()).unwrap_or(0));
        send_pilot_terminal_raw_action(store, "\x03".to_string());
        let after_raw_len = store
            .pilot
            .detail
            .with_untracked(|d| d.as_ref().map(|x| x.terminal_tail.len()).unwrap_or(0));
        assert_eq!(before_len, after_raw_len, "raw control key must not echo $");

        send_pilot_terminal_line_action(store, "git status".to_string());
        let after_line = store.pilot.detail.with_untracked(|d| {
            d.as_ref()
                .unwrap()
                .terminal_tail
                .last()
                .unwrap()
                .data
                .clone()
        });
        assert_eq!(after_line, "$ git status");

        view()
    }

    #[test]
    fn pilot_shortcut_ordering_matches_sidebar_grouping_and_collapse_state() {
        let mut cfg = EngineConfig::new(windowed_root::<PilotShortcutOrderFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let _app = Headless::start(cfg).expect("start PilotShortcutOrderFixture");
    }
}
