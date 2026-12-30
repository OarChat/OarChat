//! Real-time full-duplex Pilot streaming transport for OarChat Desktop, Mobile, and Web (`wasm32`).
//!
//! Transport priority (strictly offloading all socket/crypto I/O off the NSH Engine thread):
//! 1. Native Desktop same-machine Unix Domain Socket (`uds_local`, `<0.5ms` roundtrip) whenever
//!    the target workspace's `PilotHostDto` advertises an accessible local `uds_path`.
//! 2. Persistent WebSocket (`/v1/pilot/ws/client/{pilot_ws_id}`) with Bearer auth on native and
//!    `web_sys::WebSocket` on `wasm32`, emitting immediate `stream_transport` status transitions.
//! 3. Transparent X25519 + ChaCha20-Poly1305 decryption of Zero-Peek `e2ee_frame` envelopes
//!    with client-side E2EE detail caching so periodic REST polls NEVER wipe decrypted history.

#[cfg(not(target_arch = "wasm32"))]
use crate::live_api::spawn_app;
use crate::local_cache::current_session_generation;
use crate::pilot_api::local_device_identity;
use crate::state::ClientStore;
#[cfg(not(target_arch = "wasm32"))]
use crate::state::{RailView, WorkspaceAppId};
use chrono::{DateTime, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    PilotDiffFileDto, PilotFileEntryDto, PilotPermissionRequestDto, PilotRelayEnvelopeDto,
    PilotTerminalOutputDto, PilotTimelineItemDto, PilotWorkspaceDetailResponse,
};
use oarchat_theme::OpsToastTone;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::Mutex;
#[cfg(not(target_arch = "wasm32"))]
use std::time::Duration;

const MAX_CLIENT_TERMINAL_LINES: usize = 160;
const MAX_CACHED_E2EE_WORKSPACES: usize = 24;

#[derive(Debug, Clone, Default)]
struct LocalE2eeWorkspaceCache {
    timeline: Vec<PilotTimelineItemDto>,
    diff_files: Vec<PilotDiffFileDto>,
    files: Vec<PilotFileEntryDto>,
    terminal_tail: Vec<PilotTerminalOutputDto>,
}

thread_local! {
    static E2EE_DETAIL_CACHE: RefCell<HashMap<String, LocalE2eeWorkspaceCache>> =
        RefCell::new(HashMap::new());
}

/// Clears cached decrypted E2EE frames (e.g. on logout or workspace switch).
pub fn clear_e2ee_detail_cache() {
    E2EE_DETAIL_CACHE.with(|c| c.borrow_mut().clear());
}

/// Records a locally authored E2EE timeline item into the session E2EE cache so workspace
/// switches and periodic REST polls never drop the user's own E2EE prompts.
pub fn record_local_e2ee_timeline_item(pws_id: &str, item: &PilotTimelineItemDto) {
    cache_e2ee_timeline_item(pws_id, item);
}

fn cache_e2ee_timeline_item(pws_id: &str, item: &PilotTimelineItemDto) {
    E2EE_DETAIL_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        if map.len() >= MAX_CACHED_E2EE_WORKSPACES && !map.contains_key(pws_id) {
            if let Some(first_key) = map.keys().next().cloned() {
                map.remove(&first_key);
            }
        }
        let entry = map.entry(pws_id.to_string()).or_default();
        if let Some(existing) = entry.timeline.iter_mut().find(|t| t.id == item.id) {
            *existing = item.clone();
        } else {
            entry.timeline.push(item.clone());
        }
    });
}

fn cache_e2ee_diff(pws_id: &str, diff_files: &[PilotDiffFileDto], files: &[PilotFileEntryDto]) {
    E2EE_DETAIL_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(pws_id.to_string()).or_default();
        entry.diff_files = diff_files.to_vec();
        entry.files = files.to_vec();
    });
}

fn cache_e2ee_terminal_line(pws_id: &str, line: &PilotTerminalOutputDto) {
    E2EE_DETAIL_CACHE.with(|cell| {
        let mut map = cell.borrow_mut();
        let entry = map.entry(pws_id.to_string()).or_default();
        entry.terminal_tail.push(line.clone());
        if entry.terminal_tail.len() > MAX_CLIENT_TERMINAL_LINES {
            let drop_n = entry.terminal_tail.len() - MAX_CLIENT_TERMINAL_LINES;
            entry.terminal_tail.drain(0..drop_n);
        }
    });
}

/// Merges a REST `GET /v1/pilot/workspaces/{id}` response with locally decrypted Zero-Peek E2EE
/// state (and any in-memory live items for the same workspace) so periodic polls or workspace
/// switches NEVER overwrite E2EE assistant replies, tool traces, diffs, or terminal streams.
pub fn merge_rest_detail_with_e2ee_cache(
    prev_detail: Option<&PilotWorkspaceDetailResponse>,
    mut fetched: PilotWorkspaceDetailResponse,
) -> PilotWorkspaceDetailResponse {
    let pws_id = fetched.workspace.id.clone();

    let mut cached = E2EE_DETAIL_CACHE.with(|cell| cell.borrow().get(&pws_id).cloned());
    if let Some(prev) = prev_detail.filter(|p| p.workspace.id == pws_id) {
        let merged_cache = cached.get_or_insert_with(LocalE2eeWorkspaceCache::default);
        for item in &prev.timeline {
            if (item.id.starts_with("pev-stream-")
                || item.id.starts_with("pev-msg-")
                || item.id.starts_with("pev-tool-")
                || item.id.starts_with("pev-e2ee-"))
                && !merged_cache.timeline.iter().any(|t| t.id == item.id)
            {
                merged_cache.timeline.push(item.clone());
            }
        }
        if merged_cache.diff_files.is_empty() && !prev.diff_files.is_empty() {
            merged_cache.diff_files = prev.diff_files.clone();
        }
        if merged_cache.files.is_empty() && !prev.files.is_empty() {
            merged_cache.files = prev.files.clone();
        }
        if merged_cache.terminal_tail.is_empty() && !prev.terminal_tail.is_empty() {
            merged_cache.terminal_tail = prev.terminal_tail.clone();
        }
    }

    if let Some(c) = cached {
        for item in c.timeline {
            if !fetched.timeline.iter().any(|t| t.id == item.id) {
                fetched.timeline.push(item);
            }
        }
        fetched.timeline.sort_by_key(|t| (t.created_at, t.seq));
        if fetched.diff_files.is_empty() && !c.diff_files.is_empty() {
            fetched.diff_files = c.diff_files;
        }
        if fetched.files.is_empty() && !c.files.is_empty() {
            fetched.files = c.files;
        }
        if fetched.terminal_tail.is_empty() && !c.terminal_tail.is_empty() {
            fetched.terminal_tail = c.terminal_tail;
        }
    }

    fetched
}

#[cfg(not(target_arch = "wasm32"))]
enum NativeStreamMsg {
    Connected(String),
    Disconnected,
    Envelope(String, PilotRelayEnvelopeDto),
}

#[cfg(not(target_arch = "wasm32"))]
static ACTIVE_PILOT_OUTBOUND: Mutex<
    Option<(
        u64,
        String,
        tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
    )>,
> = Mutex::new(None);

#[cfg(not(target_arch = "wasm32"))]
fn set_active_outbound(
    seq: u64,
    pilot_ws_id: String,
    tx: tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
) {
    if let Ok(mut guard) = ACTIVE_PILOT_OUTBOUND.lock() {
        *guard = Some((seq, pilot_ws_id, tx));
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn clear_active_outbound_if(seq: u64) {
    if let Ok(mut guard) = ACTIVE_PILOT_OUTBOUND.lock()
        && guard.as_ref().is_some_and(|(s, _, _)| *s == seq)
    {
        *guard = None;
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn is_already_streaming_workspace(pilot_ws_id: &str) -> bool {
    ACTIVE_PILOT_OUTBOUND.lock().ok().is_some_and(|guard| {
        guard
            .as_ref()
            .is_some_and(|(_, ws, tx)| ws == pilot_ws_id && !tx.is_closed())
    })
}

#[cfg(target_arch = "wasm32")]
thread_local! {
    static WASM_ACTIVE_WS: RefCell<Option<(u64, String, web_sys::WebSocket)>> =
        const { RefCell::new(None) };
}

fn build_e2ee_envelope(
    store: ClientStore,
    pilot_ws_id: &str,
    inner_kind: &str,
    payload: Value,
) -> Option<PilotRelayEnvelopeDto> {
    let peer_x25519 = resolve_runner_x25519_for_workspace(store, pilot_ws_id)?;
    let sender_dev = store.pilot.device_key_id.get_untracked()?;
    let ch = local_device_identity()
        .derive_e2ee_channel(&peer_x25519, pilot_ws_id)
        .ok()?;
    let (ct, nonce) = ch
        .encrypt_json(&serde_json::json!({
            "inner_kind": inner_kind,
            "payload": payload,
        }))
        .ok()?;
    Some(PilotRelayEnvelopeDto {
        pilot_workspace_id: pilot_ws_id.to_string(),
        seq: 0,
        kind: "e2ee_frame".to_string(),
        ciphertext_b64: Some(ct),
        nonce_b64: Some(nonce),
        sender_device_id: Some(sender_dev),
        control: None,
        ts: Utc::now(),
    })
}

/// Attempts to transmit an E2EE-encrypted frame (`kind = "e2ee_frame"`) directly over the
/// active UDS or WebSocket stream for `pilot_ws_id`. Returns `true` if queued for instant delivery.
pub fn try_send_e2ee_live_frame(
    store: ClientStore,
    pilot_ws_id: &str,
    inner_kind: &str,
    payload: Value,
) -> bool {
    if store.pilot.stream_transport.get_untracked() == "offline" {
        return false;
    }
    let Some(env) = build_e2ee_envelope(store, pilot_ws_id, inner_kind, payload) else {
        return false;
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(guard) = ACTIVE_PILOT_OUTBOUND.lock()
            && let Some((_, active_ws, tx)) = guard.as_ref()
            && active_ws == pilot_ws_id
        {
            return tx.send(env).is_ok();
        }
        false
    }
    #[cfg(target_arch = "wasm32")]
    {
        let Ok(json) = serde_json::to_string(&env) else {
            return false;
        };
        WASM_ACTIVE_WS.with(|cell| {
            let guard = cell.borrow();
            if let Some((_, active_ws, ws)) = guard.as_ref()
                && active_ws == pilot_ws_id
                && ws.ready_state() == web_sys::WebSocket::OPEN
            {
                return ws.send_with_str(&json).is_ok();
            }
            false
        })
    }
}

fn resolve_runner_x25519_for_workspace(store: ClientStore, pilot_ws_id: &str) -> Option<String> {
    store.pilot.overview.with_untracked(|opt| {
        let ov = opt.as_ref()?;
        let ws = ov.workspaces.iter().find(|w| w.id == pilot_ws_id)?;
        let hid = ws.host_id.as_deref()?;
        ov.hosts
            .iter()
            .find(|h| h.id == hid)
            .and_then(|h| h.runner_x25519_pubkey_b64.clone())
    })
}

#[cfg(not(target_arch = "wasm32"))]
fn resolve_host_uds_path_for_workspace(store: ClientStore, pilot_ws_id: &str) -> Option<String> {
    store.pilot.overview.with_untracked(|opt| {
        let ov = opt.as_ref()?;
        let ws = ov.workspaces.iter().find(|w| w.id == pilot_ws_id)?;
        let hid = ws.host_id.as_deref()?;
        ov.hosts
            .iter()
            .find(|h| h.id == hid)
            .and_then(|h| h.uds_path.clone())
    })
}

fn build_client_ws_url(store: ClientStore, pilot_ws_id: &str) -> Option<String> {
    let base = store.api_base_url.get_untracked();
    let trimmed = base.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        Some(format!("wss://{rest}/v1/pilot/ws/client/{pilot_ws_id}"))
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        Some(format!("ws://{rest}/v1/pilot/ws/client/{pilot_ws_id}"))
    } else {
        None
    }
}

/// Applies an incoming runner/relay envelope directly onto reactive NSH Signals on the Engine thread,
/// transparently decrypting Zero-Peek `e2ee_frame` envelopes when `peer_x25519_pubkey_b64` is known.
pub fn apply_incoming_pilot_envelope(
    store: ClientStore,
    env: PilotRelayEnvelopeDto,
    peer_x25519_override: Option<&str>,
) {
    apply_incoming_pilot_envelope_inner(store, env, peer_x25519_override, false);
}

fn apply_incoming_pilot_envelope_inner(
    store: ClientStore,
    env: PilotRelayEnvelopeDto,
    peer_x25519_override: Option<&str>,
    from_e2ee: bool,
) {
    let pilot = store.pilot;
    let pws_id = env.pilot_workspace_id.clone();

    if env.kind == "e2ee_frame" {
        if peer_x25519_override.is_none()
            && let Some(target) = env
                .sender_device_id
                .as_deref()
                .and_then(|s| s.strip_prefix("runner->"))
            && let Some(my_dev) = pilot.device_key_id.get_untracked()
            && target != my_dev
        {
            return;
        }
        let peer_pk = peer_x25519_override
            .map(ToString::to_string)
            .or_else(|| resolve_runner_x25519_for_workspace(store, &pws_id));
        if let (Some(pk), Some(ct), Some(nonce)) = (
            peer_pk,
            env.ciphertext_b64.as_deref(),
            env.nonce_b64.as_deref(),
        ) && let Ok(ch) = local_device_identity().derive_e2ee_channel(&pk, &pws_id)
            && let Ok(inner) = ch.decrypt_json(ct, nonce)
            && let Some(inner_kind) = inner.get("inner_kind").and_then(Value::as_str)
        {
            let unwrapped = PilotRelayEnvelopeDto {
                pilot_workspace_id: pws_id,
                seq: env.seq,
                kind: inner_kind.to_string(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: env.sender_device_id,
                control: inner.get("payload").cloned(),
                ts: env.ts,
            };
            apply_incoming_pilot_envelope_inner(store, unwrapped, None, true);
        }
        return;
    }

    let Some(ctrl) = env.control else {
        return;
    };

    match env.kind.as_str() {
        "runner_error" => {
            let msg = ctrl
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("Runner error")
                .trim();
            if !msg.is_empty() {
                store.show_toast(msg.to_string(), OpsToastTone::Error);
                pilot.error_msg.set(Some(msg.to_string()));
            }
        }
        "assistant_delta" => {
            let chunk = ctrl.get("content").and_then(Value::as_str).unwrap_or("");
            if chunk.is_empty() {
                return;
            }
            let agent_id = ctrl
                .get("agent_id")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let role_label = ctrl
                .get("role_label")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let mut cached_item: Option<PilotTimelineItemDto> = None;
            pilot.detail.update(|opt| {
                let Some(d) = opt.as_mut() else {
                    return;
                };
                if d.workspace.id != pws_id {
                    return;
                }
                let can_append = d
                    .timeline
                    .last()
                    .is_some_and(|last| last.kind == "assistant" && last.agent_id == agent_id);
                if can_append && let Some(last) = d.timeline.last_mut() {
                    if !last.content.ends_with(chunk) {
                        last.content.push_str(chunk);
                    }
                    cached_item = Some(last.clone());
                } else {
                    let item = PilotTimelineItemDto {
                        id: format!("pev-stream-{}", env.seq),
                        pilot_workspace_id: pws_id.clone(),
                        agent_id,
                        seq: env.seq,
                        kind: "assistant".to_string(),
                        role_label,
                        content: chunk.to_string(),
                        tool_name: None,
                        tool_command: None,
                        tool_status: None,
                        tool_duration_ms: None,
                        permission_id: None,
                        file_path: None,
                        line_number: None,
                        created_at: env.ts,
                    };
                    cached_item = Some(item.clone());
                    d.timeline.push(item);
                }
            });
            if from_e2ee && let Some(ref item) = cached_item {
                cache_e2ee_timeline_item(&pws_id, item);
            }
        }
        "assistant_message" => {
            let content = ctrl.get("content").and_then(Value::as_str).unwrap_or("");
            if content.is_empty() {
                return;
            }
            let agent_id = ctrl
                .get("agent_id")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let role_label = ctrl
                .get("role_label")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let item = PilotTimelineItemDto {
                id: format!("pev-msg-{}", env.seq),
                pilot_workspace_id: pws_id.clone(),
                agent_id,
                seq: env.seq,
                kind: "assistant".to_string(),
                role_label,
                content: content.to_string(),
                tool_name: None,
                tool_command: None,
                tool_status: None,
                tool_duration_ms: None,
                permission_id: None,
                file_path: None,
                line_number: None,
                created_at: env.ts,
            };
            if from_e2ee {
                cache_e2ee_timeline_item(&pws_id, &item);
            }
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut()
                    && d.workspace.id == pws_id
                    && !d.timeline.iter().any(|t| t.id == item.id)
                {
                    d.timeline.push(item);
                }
            });
        }
        "tool_trace" => {
            let item = PilotTimelineItemDto {
                id: format!("pev-tool-{}", env.seq),
                pilot_workspace_id: pws_id.clone(),
                agent_id: ctrl
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                seq: env.seq,
                kind: "tool_trace".to_string(),
                role_label: None,
                content: String::new(),
                tool_name: ctrl
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                tool_command: ctrl
                    .get("tool_command")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                tool_status: ctrl
                    .get("tool_status")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                tool_duration_ms: ctrl.get("tool_duration_ms").and_then(Value::as_u64),
                permission_id: None,
                file_path: None,
                line_number: None,
                created_at: env.ts,
            };
            if from_e2ee {
                cache_e2ee_timeline_item(&pws_id, &item);
            }
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut()
                    && d.workspace.id == pws_id
                    && !d.timeline.iter().any(|t| t.id == item.id)
                {
                    d.timeline.push(item);
                }
            });
        }
        "permission_request" => {
            let id = ctrl
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or("perm_live")
                .to_string();
            let expires_at = ctrl
                .get("expires_at")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
                .map(|dt| dt.with_timezone(&Utc))
                .unwrap_or_else(|| Utc::now() + chrono::Duration::minutes(10));
            let perm = PilotPermissionRequestDto {
                id: id.clone(),
                pilot_workspace_id: pws_id.clone(),
                agent_id: ctrl
                    .get("agent_id")
                    .and_then(Value::as_str)
                    .map(ToString::to_string),
                tool_name: ctrl
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Shell")
                    .to_string(),
                command_preview: ctrl
                    .get("command_preview")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                command_sha256: ctrl
                    .get("command_sha256")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                cwd: ctrl
                    .get("cwd")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                risk_level: ctrl
                    .get("risk_level")
                    .and_then(Value::as_str)
                    .unwrap_or("high")
                    .to_string(),
                status: "pending".to_string(),
                nonce: ctrl
                    .get("nonce")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                expires_at,
                created_at: env.ts,
                resolved_at: None,
                resolved_by_device: None,
            };
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut()
                    && d.workspace.id == pws_id
                    && !d.permissions.iter().any(|p| p.id == id)
                {
                    d.permissions.push(perm);
                    d.workspace.status = "needs_input".to_string();
                    d.workspace.pending_permission_count = d
                        .permissions
                        .iter()
                        .filter(|p| p.status == "pending")
                        .count() as u32;
                }
            });
        }
        "workspace_ready" => {
            let wt_path = ctrl
                .get("worktree_path")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            let real_branch = ctrl
                .get("branch")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(ToString::to_string);
            if wt_path.is_some() || real_branch.is_some() {
                batch(|| {
                    pilot.detail.update(|opt| {
                        if let Some(d) = opt.as_mut()
                            && d.workspace.id == pws_id
                        {
                            if let Some(ref p) = wt_path {
                                d.workspace.worktree_path = p.clone();
                            }
                            if let Some(ref b) = real_branch {
                                d.workspace.branch = b.clone();
                            }
                        }
                    });
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            for w in &mut ov.workspaces {
                                if w.id == pws_id {
                                    if let Some(ref p) = wt_path {
                                        w.worktree_path = p.clone();
                                    }
                                    if let Some(ref b) = real_branch {
                                        w.branch = b.clone();
                                    }
                                }
                            }
                        }
                    });
                });
            }
        }
        "status" => {
            if let Some(st) = ctrl.get("status").and_then(Value::as_str) {
                let worked = ctrl.get("worked_secs").and_then(Value::as_u64);
                let aid = ctrl.get("agent_id").and_then(Value::as_str);
                batch(|| {
                    pilot.detail.update(|opt| {
                        if let Some(d) = opt.as_mut()
                            && d.workspace.id == pws_id
                        {
                            d.workspace.status = st.to_string();
                            for a in &mut d.agents {
                                if aid.is_none_or(|id| a.id == id) {
                                    a.status = st.to_string();
                                    if let Some(w) = worked {
                                        a.worked_secs = w;
                                    }
                                }
                            }
                        }
                    });
                    pilot.overview.update(|opt| {
                        if let Some(ov) = opt.as_mut() {
                            for w in &mut ov.workspaces {
                                if w.id == pws_id {
                                    w.status = st.to_string();
                                }
                            }
                        }
                    });
                });
            }
        }
        "diff_counts" => {
            let adds = ctrl.get("additions").and_then(Value::as_u64).unwrap_or(0) as u32;
            let dels = ctrl.get("deletions").and_then(Value::as_u64).unwrap_or(0) as u32;
            batch(|| {
                pilot.detail.update(|opt| {
                    if let Some(d) = opt.as_mut()
                        && d.workspace.id == pws_id
                    {
                        d.workspace.additions = adds;
                        d.workspace.deletions = dels;
                    }
                });
                pilot.overview.update(|opt| {
                    if let Some(ov) = opt.as_mut() {
                        for w in &mut ov.workspaces {
                            if w.id == pws_id {
                                w.additions = adds;
                                w.deletions = dels;
                            }
                        }
                    }
                });
            });
        }
        "diff_snapshot" => {
            let adds = ctrl.get("additions").and_then(Value::as_u64).unwrap_or(0) as u32;
            let dels = ctrl.get("deletions").and_then(Value::as_u64).unwrap_or(0) as u32;
            let diff_files: Vec<PilotDiffFileDto> = ctrl
                .get("diff_files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let files: Vec<PilotFileEntryDto> = ctrl
                .get("files")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            if from_e2ee {
                cache_e2ee_diff(&pws_id, &diff_files, &files);
            }
            batch(|| {
                pilot.detail.update(|opt| {
                    if let Some(d) = opt.as_mut()
                        && d.workspace.id == pws_id
                    {
                        d.workspace.additions = adds;
                        d.workspace.deletions = dels;
                        d.diff_files = diff_files;
                        d.files = files;
                    }
                });
                pilot.overview.update(|opt| {
                    if let Some(ov) = opt.as_mut() {
                        for w in &mut ov.workspaces {
                            if w.id == pws_id {
                                w.additions = adds;
                                w.deletions = dels;
                            }
                        }
                    }
                });
            });
        }
        "terminal_out" => {
            let data = ctrl.get("data").and_then(Value::as_str).unwrap_or("");
            if data.is_empty() {
                return;
            }
            let stream = ctrl
                .get("stream")
                .and_then(Value::as_str)
                .unwrap_or("stdout")
                .to_string();
            let line = PilotTerminalOutputDto {
                stream,
                data: data.to_string(),
                ts: env.ts,
            };
            if from_e2ee {
                cache_e2ee_terminal_line(&pws_id, &line);
            }
            pilot.detail.update(|opt| {
                if let Some(d) = opt.as_mut()
                    && d.workspace.id == pws_id
                {
                    d.terminal_tail.push(line);
                    if d.terminal_tail.len() > MAX_CLIENT_TERMINAL_LINES {
                        let drop_n = d.terminal_tail.len() - MAX_CLIENT_TERMINAL_LINES;
                        d.terminal_tail.drain(0..drop_n);
                    }
                }
            });
        }
        _ => {}
    }
}

/// Connects a real-time full-duplex stream for `pilot_ws_id`, preferring same-machine
/// local UDS (`<0.5ms`) on Desktop and falling back to `/v1/pilot/ws/client/{id}`
/// across Desktop, Mobile, and Web (`wasm32`).
pub fn connect_pilot_live_stream(store: ClientStore, pilot_ws_id: String) {
    if !store.live_mode.get_untracked() || store.is_workspace_guest_untracked() {
        return;
    }

    let pilot = store.pilot;
    #[cfg(not(target_arch = "wasm32"))]
    if is_already_streaming_workspace(&pilot_ws_id)
        && pilot.stream_transport.get_untracked() != "offline"
    {
        return;
    }
    #[cfg(target_arch = "wasm32")]
    if WASM_ACTIVE_WS.with(|cell| {
        cell.borrow().as_ref().is_some_and(|(_, ws_id, ws)| {
            ws_id == &pilot_ws_id
                && matches!(
                    ws.ready_state(),
                    web_sys::WebSocket::CONNECTING | web_sys::WebSocket::OPEN
                )
        })
    }) {
        return;
    }

    let mut seq = 0u64;
    pilot.stream_seq.update(|n| {
        *n = n.wrapping_add(1);
        seq = *n;
    });
    pilot.stream_transport.set("offline".to_string());

    #[cfg(not(target_arch = "wasm32"))]
    {
        let uds_candidate = resolve_host_uds_path_for_workspace(store, &pilot_ws_id);
        let ws_url = build_client_ws_url(store, &pilot_ws_id);
        let token = store.access_token.get_untracked().unwrap_or_default();
        let sgen = current_session_generation();

        let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel::<NativeStreamMsg>();
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<PilotRelayEnvelopeDto>();
        set_active_outbound(seq, pilot_ws_id.clone(), out_tx);

        let pws_io = pilot_ws_id.clone();
        nsh_core::prelude::background(async move {
            // Priority 1: Same-machine Unix Domain Socket fast path (<0.5ms)
            #[cfg(unix)]
            if let Some(ref uds_str) = uds_candidate
                && std::path::Path::new(uds_str).exists()
                && let Ok(stream) = tokio::net::UnixStream::connect(uds_str).await
            {
                use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
                let (read_half, mut write_half) = stream.into_split();
                let _ = in_tx.send(NativeStreamMsg::Connected("uds_local".to_string()));
                for init_kind in ["subscribe", "diff_request"] {
                    let frame = PilotRelayEnvelopeDto {
                        pilot_workspace_id: pws_io.clone(),
                        seq: 0,
                        kind: init_kind.to_string(),
                        ciphertext_b64: None,
                        nonce_b64: None,
                        sender_device_id: Some("desktop_uds".to_string()),
                        control: None,
                        ts: Utc::now(),
                    };
                    if let Ok(mut line) = serde_json::to_string(&frame) {
                        line.push('\n');
                        let _ = write_half.write_all(line.as_bytes()).await;
                    }
                }
                let mut lines = BufReader::new(read_half).lines();
                loop {
                    tokio::select! {
                        maybe_line = lines.next_line() => {
                            match maybe_line {
                                Ok(Some(line)) => {
                                    if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&line)
                                        && in_tx.send(NativeStreamMsg::Envelope("uds_local".to_string(), env)).is_err()
                                    {
                                        return;
                                    }
                                }
                                _ => break,
                            }
                        }
                        outbound = out_rx.recv() => {
                            match outbound {
                                Some(env) => {
                                    if let Ok(mut line) = serde_json::to_string(&env) {
                                        line.push('\n');
                                        if write_half.write_all(line.as_bytes()).await.is_err() {
                                            break;
                                        }
                                    }
                                }
                                None => return,
                            }
                        }
                    }
                }
                let _ = in_tx.send(NativeStreamMsg::Disconnected);
            }

            // Priority 2: Persistent WebSocket client (`/v1/pilot/ws/client/{pilot_ws_id}`)
            let Some(ws_url) = ws_url else {
                return;
            };
            if token.is_empty() {
                return;
            }
            use futures_util::{SinkExt, StreamExt};
            use tokio_tungstenite::tungstenite::{Message as WsMsg, client::IntoClientRequest};

            let mut backoff_secs = 1u64;
            loop {
                if in_tx.is_closed() {
                    return;
                }
                let Ok(mut req) = ws_url.as_str().into_client_request() else {
                    return;
                };
                if let Ok(hv) = tokio_tungstenite::tungstenite::http::HeaderValue::from_str(
                    &format!("Bearer {token}"),
                ) {
                    req.headers_mut().insert("Authorization", hv);
                }
                if let Ok(Ok((ws_stream, _))) = tokio::time::timeout(
                    Duration::from_secs(10),
                    tokio_tungstenite::connect_async(req),
                )
                .await
                {
                    backoff_secs = 1;
                    let _ = in_tx.send(NativeStreamMsg::Connected("ws_relay".to_string()));
                    let (mut sink, mut stream) = ws_stream.split();
                    let diff_req = PilotRelayEnvelopeDto {
                        pilot_workspace_id: pws_io.clone(),
                        seq: 0,
                        kind: "diff_request".to_string(),
                        ciphertext_b64: None,
                        nonce_b64: None,
                        sender_device_id: None,
                        control: None,
                        ts: Utc::now(),
                    };
                    if let Ok(text) = serde_json::to_string(&diff_req) {
                        let _ = sink.send(WsMsg::Text(text.into())).await;
                    }
                    loop {
                        tokio::select! {
                            incoming = stream.next() => {
                                match incoming {
                                    Some(Ok(WsMsg::Text(text))) => {
                                        if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&text)
                                            && in_tx.send(NativeStreamMsg::Envelope("ws_relay".to_string(), env)).is_err()
                                        {
                                            return;
                                        }
                                    }
                                    Some(Ok(WsMsg::Ping(p))) => {
                                        if sink.send(WsMsg::Pong(p)).await.is_err() {
                                            break;
                                        }
                                    }
                                    Some(Ok(WsMsg::Close(_))) | None | Some(Err(_)) => break,
                                    _ => {}
                                }
                            }
                            outbound = out_rx.recv() => {
                                match outbound {
                                    Some(env) => {
                                        if let Ok(text) = serde_json::to_string(&env)
                                            && sink.send(WsMsg::Text(text.into())).await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                    None => return,
                                }
                            }
                        }
                    }
                    let _ = in_tx.send(NativeStreamMsg::Disconnected);
                }
                tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                backoff_secs = (backoff_secs * 2).min(15);
            }
        });

        // Drain live envelopes on Engine thread safely into NSH Signals
        spawn_app(async move {
            while let Some(msg) = in_rx.recv().await {
                let still_visible = (store.rail_view.get_untracked() == RailView::Apps
                    && store.active_workspace_app.get_untracked() == Some(WorkspaceAppId::Pilot))
                    || pilot.mobile_session_open.get_untracked();
                if current_session_generation() != sgen
                    || pilot.stream_seq.get_untracked() != seq
                    || !still_visible
                    || store.is_workspace_guest_untracked()
                {
                    clear_active_outbound_if(seq);
                    return;
                }
                match msg {
                    NativeStreamMsg::Connected(transport_kind) => {
                        if pilot.stream_transport.get_untracked() != transport_kind {
                            pilot.stream_transport.set(transport_kind);
                        }
                    }
                    NativeStreamMsg::Disconnected => {
                        if pilot.stream_transport.get_untracked() != "offline" {
                            pilot.stream_transport.set("offline".to_string());
                        }
                    }
                    NativeStreamMsg::Envelope(transport_kind, env) => {
                        if pilot.stream_transport.get_untracked() != transport_kind {
                            pilot.stream_transport.set(transport_kind);
                        }
                        apply_incoming_pilot_envelope(store, env, None);
                    }
                }
            }
            clear_active_outbound_if(seq);
        });
    }

    #[cfg(target_arch = "wasm32")]
    {
        use wasm_bindgen::JsCast;
        use wasm_bindgen::closure::Closure;

        let Some(ws_url) = build_client_ws_url(store, &pilot_ws_id) else {
            return;
        };
        let token = store.access_token.get_untracked().unwrap_or_default();
        let protocols = js_sys::Array::new();
        protocols.push(&wasm_bindgen::JsValue::from_str("oarchat.v2"));
        if !token.is_empty() {
            protocols.push(&wasm_bindgen::JsValue::from_str(&format!(
                "oarchat-bearer.{token}"
            )));
        }
        let Ok(ws) = web_sys::WebSocket::new_with_str_sequence(&ws_url, &protocols) else {
            return;
        };

        // Close previous WebSocket if any
        WASM_ACTIVE_WS.with(|cell| {
            if let Some((_, _, old_ws)) =
                cell.borrow_mut()
                    .replace((seq, pilot_ws_id.clone(), ws.clone()))
            {
                let _ = old_ws.close();
            }
        });

        let sgen = current_session_generation();
        let ws_open = ws.clone();
        let pws_open = pilot_ws_id.clone();
        let on_open = Closure::<dyn FnMut()>::new(move || {
            if current_session_generation() == sgen && pilot.stream_seq.get_untracked() == seq {
                pilot.stream_transport.set("ws_relay".to_string());
                let diff_req = PilotRelayEnvelopeDto {
                    pilot_workspace_id: pws_open.clone(),
                    seq: 0,
                    kind: "diff_request".to_string(),
                    ciphertext_b64: None,
                    nonce_b64: None,
                    sender_device_id: None,
                    control: None,
                    ts: Utc::now(),
                };
                if let Ok(text) = serde_json::to_string(&diff_req) {
                    let _ = ws_open.send_with_str(&text);
                }
            }
        });
        ws.set_onopen(Some(on_open.as_ref().unchecked_ref()));
        on_open.forget();

        let on_msg =
            Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
                if current_session_generation() != sgen || pilot.stream_seq.get_untracked() != seq {
                    return;
                }
                if let Some(txt) = ev.data().as_string()
                    && let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&txt)
                {
                    apply_incoming_pilot_envelope(store, env, None);
                }
            });
        ws.set_onmessage(Some(on_msg.as_ref().unchecked_ref()));
        on_msg.forget();

        let on_close = Closure::<dyn FnMut()>::new(move || {
            if pilot.stream_seq.get_untracked() == seq {
                pilot.stream_transport.set("offline".to_string());
            }
        });
        ws.set_onclose(Some(on_close.as_ref().unchecked_ref()));
        on_close.forget();
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_core::PilotDeviceIdentity;
    use serde_json::json;

    #[component]
    fn PilotE2eeStreamFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_en"));
        let ws_id = store.active_workspace_id.get_untracked();
        store.pilot.seed_demo_data(ws_id);

        let runner_id = PilotDeviceIdentity::from_master_seed([88u8; 32]);
        let client_id = local_device_identity();
        let active_pws = store
            .pilot
            .active_workspace_id
            .get_untracked()
            .expect("active demo workspace");

        // Encrypt live assistant token + PTY output + diff using runner X25519 key -> client X25519 key
        let ch = runner_id
            .derive_e2ee_channel(&client_id.x25519_pubkey_b64(), &active_pws)
            .unwrap();
        let (ct_tok, nonce_tok) = ch
            .encrypt_json(&json!({
                "inner_kind": "assistant_delta",
                "payload": {
                    "agent_id": format!("pagent-1-{active_pws}"),
                    "role_label": "claude",
                    "content": "LIVE_E2EE_TOKEN_VERIFIED"
                }
            }))
            .unwrap();

        apply_incoming_pilot_envelope(
            store,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: active_pws.clone(),
                seq: 500,
                kind: "e2ee_frame".into(),
                ciphertext_b64: Some(ct_tok),
                nonce_b64: Some(nonce_tok),
                sender_device_id: Some("runner".into()),
                control: None,
                ts: Utc::now(),
            },
            Some(&runner_id.x25519_pubkey_b64()),
        );

        let (ct_pty, nonce_pty) = ch
            .encrypt_json(&json!({
                "inner_kind": "terminal_out",
                "payload": {
                    "stream": "stdout",
                    "data": "LIVE_PTY_STREAM_OK"
                }
            }))
            .unwrap();
        apply_incoming_pilot_envelope(
            store,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: active_pws.clone(),
                seq: 501,
                kind: "e2ee_frame".into(),
                ciphertext_b64: Some(ct_pty),
                nonce_b64: Some(nonce_pty),
                sender_device_id: Some("runner".into()),
                control: None,
                ts: Utc::now(),
            },
            Some(&runner_id.x25519_pubkey_b64()),
        );

        let detail = store.pilot.detail.get_untracked().expect("detail present");
        assert!(
            detail
                .timeline
                .iter()
                .any(|t| t.content.contains("LIVE_E2EE_TOKEN_VERIFIED")),
            "decrypted E2EE assistant token must update timeline signal"
        );
        assert!(
            detail
                .terminal_tail
                .iter()
                .any(|t| t.data.contains("LIVE_PTY_STREAM_OK")),
            "decrypted E2EE PTY line must update terminal_tail signal"
        );

        // Simulate a 20s REST poll returning an empty Zero-Peek server snapshot and verify
        // `merge_rest_detail_with_e2ee_cache` NEVER wipes decrypted E2EE timeline or PTY!
        let empty_rest = PilotWorkspaceDetailResponse {
            workspace: detail.workspace.clone(),
            agents: detail.agents.clone(),
            timeline: Vec::new(),
            permissions: Vec::new(),
            diff_files: Vec::new(),
            files: Vec::new(),
            terminal_tail: Vec::new(),
        };
        let merged = merge_rest_detail_with_e2ee_cache(Some(&detail), empty_rest);
        assert!(
            merged
                .timeline
                .iter()
                .any(|t| t.content.contains("LIVE_E2EE_TOKEN_VERIFIED")),
            "20s poll refresh must preserve decrypted E2EE timeline"
        );
        assert!(
            merged
                .terminal_tail
                .iter()
                .any(|t| t.data.contains("LIVE_PTY_STREAM_OK")),
            "20s poll refresh must preserve decrypted E2EE terminal tail"
        );

        // Verify `runner_error` surfaces onto `pilot.error_msg`
        apply_incoming_pilot_envelope(
            store,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: active_pws,
                seq: 502,
                kind: "runner_error".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some("oarchat-runner".into()),
                control: Some(json!({ "message": "claude CLI not installed on host" })),
                ts: Utc::now(),
            },
            None,
        );
        assert_eq!(
            store.pilot.error_msg.get_untracked().as_deref(),
            Some("claude CLI not installed on host")
        );

        // Verify `workspace_ready` syncs real worktree_path & branch immediately to detail + overview
        let pws_ready_id = detail.workspace.id.clone();
        apply_incoming_pilot_envelope(
            store,
            PilotRelayEnvelopeDto {
                pilot_workspace_id: pws_ready_id.clone(),
                seq: 503,
                kind: "workspace_ready".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some("oarchat-runner".into()),
                control: Some(json!({
                    "worktree_path": "/repos/OarChat-existing",
                    "branch": "feat/real-head-branch",
                    "created_worktree": false
                })),
                ts: Utc::now(),
            },
            None,
        );
        let updated_detail = store.pilot.detail.get_untracked().unwrap();
        assert_eq!(
            updated_detail.workspace.worktree_path,
            "/repos/OarChat-existing"
        );
        assert_eq!(updated_detail.workspace.branch, "feat/real-head-branch");

        view()
    }

    #[test]
    fn client_stream_decrypts_x25519_e2ee_envelopes_into_reactive_signals() {
        let mut cfg = EngineConfig::new(windowed_root::<PilotE2eeStreamFixture>());
        cfg.viewport = Size::new(Points(800.0), Points(600.0));
        let _app = Headless::start(cfg).expect("start PilotE2eeStreamFixture");
    }
}
