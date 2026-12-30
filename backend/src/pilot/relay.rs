//! Blind E2EE WebSocket relay hub, live runner workspace snapshot cache,
//! and Paseo-style attention-aware push suppression.

use oarchat_protocol::{
    PilotDiffFileDto, PilotFileEntryDto, PilotProjectRefsResponse, PilotProjectWorktreesResponse,
    PilotRelayEnvelopeDto, PilotTerminalOutputDto,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Mutex;
use tokio::sync::{broadcast, oneshot};
use uuid::Uuid;

const RELAY_CHANNEL_CAPACITY: usize = 256;
const MAX_TERMINAL_TAIL_LINES: usize = 120;
const MAX_E2EE_REPLAY_FRAMES: usize = 200;

/// Strict allowlist guard for inbound Client -> Runner WebSocket frames.
///
/// Prevents authenticated clients from injecting privileged runner control frames
/// (such as `device_keys_sync` to forge Ed25519 keys, or `workspace_create` /
/// `workspace_archive` / cross-workspace commands bypassing REST RBAC).
pub fn sanitize_client_ws_envelope(
    expected_pilot_ws_id: &str,
    env: PilotRelayEnvelopeDto,
) -> Option<PilotRelayEnvelopeDto> {
    if env.pilot_workspace_id != expected_pilot_ws_id {
        return None;
    }
    match env.kind.as_str() {
        "e2ee_frame" => {
            if env.ciphertext_b64.as_deref().is_none_or(str::is_empty)
                || env.nonce_b64.as_deref().is_none_or(str::is_empty)
                || env.sender_device_id.as_deref().is_none_or(str::is_empty)
            {
                return None;
            }
            Some(PilotRelayEnvelopeDto {
                pilot_workspace_id: expected_pilot_ws_id.to_string(),
                seq: env.seq,
                kind: "e2ee_frame".to_string(),
                ciphertext_b64: env.ciphertext_b64,
                nonce_b64: env.nonce_b64,
                sender_device_id: env.sender_device_id,
                control: None,
                ts: env.ts,
            })
        }
        "diff_request" | "cancel_turn" => Some(PilotRelayEnvelopeDto {
            pilot_workspace_id: expected_pilot_ws_id.to_string(),
            seq: env.seq,
            kind: env.kind,
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: None,
            control: None,
            ts: env.ts,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct PilotWorkspaceLiveSnapshot {
    pub diff_files: Vec<PilotDiffFileDto>,
    pub files: Vec<PilotFileEntryDto>,
    pub terminal_tail: Vec<PilotTerminalOutputDto>,
}

/// In-memory routing hub connecting outbound `oarchat-runner` daemons and
/// Desktop/Mobile Pilot viewers. Never decrypts `ciphertext_b64`.
#[derive(Default)]
pub struct PilotRelayHub {
    /// Connected runner outbound sinks keyed by `host_id`.
    runners: Mutex<HashMap<String, broadcast::Sender<PilotRelayEnvelopeDto>>>,
    /// Subscribed workspace client viewers keyed by `pilot_workspace_id`.
    workspace_clients: Mutex<HashMap<String, broadcast::Sender<PilotRelayEnvelopeDto>>>,
    /// Active focused clients keyed by `pilot_workspace_id` -> set of `(user_id, client_id)`.
    focused_clients: Mutex<HashMap<String, HashSet<(Uuid, String)>>>,
    /// Live workspace diff/file/terminal snapshots streamed from connected runners.
    live_snapshots: Mutex<HashMap<String, PilotWorkspaceLiveSnapshot>>,
    /// Blind Zero-Peek ciphertext replay ring buffer (`kind = "e2ee_frame"` only)
    /// so reconnecting or workspace-switching clients restore live encrypted history
    /// without the server ever seeing plaintext.
    e2ee_replay: Mutex<HashMap<String, VecDeque<PilotRelayEnvelopeDto>>>,
    /// Pending one-shot waiters for live `refs_snapshot` responses keyed by request key.
    refs_waiters: Mutex<HashMap<String, Vec<oneshot::Sender<PilotProjectRefsResponse>>>>,
    /// Pending one-shot waiters for live `worktrees_snapshot` responses keyed by request key.
    worktrees_waiters: Mutex<HashMap<String, Vec<oneshot::Sender<PilotProjectWorktreesResponse>>>>,
}

impl PilotRelayHub {
    pub fn register_runner(&self, host_id: &str) -> broadcast::Receiver<PilotRelayEnvelopeDto> {
        let mut map = self.runners.lock().unwrap_or_else(|e| e.into_inner());
        let tx = map
            .entry(host_id.to_string())
            .or_insert_with(|| broadcast::channel(RELAY_CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub fn unregister_runner(&self, host_id: &str) {
        let mut map = self.runners.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tx) = map.get(host_id)
            && tx.receiver_count() == 0
        {
            map.remove(host_id);
        }
    }

    pub fn is_runner_connected(&self, host_id: &str) -> bool {
        let map = self.runners.lock().unwrap_or_else(|e| e.into_inner());
        map.get(host_id).is_some_and(|tx| tx.receiver_count() > 0)
    }

    /// Sends a control or blind E2EE envelope to a connected `oarchat-runner`.
    pub fn send_to_runner(&self, host_id: &str, envelope: PilotRelayEnvelopeDto) -> bool {
        let map = self.runners.lock().unwrap_or_else(|e| e.into_inner());
        let Some(tx) = map.get(host_id) else {
            return false;
        };
        tx.send(envelope).is_ok()
    }

    pub fn subscribe_workspace(
        &self,
        pilot_workspace_id: &str,
    ) -> broadcast::Receiver<PilotRelayEnvelopeDto> {
        let mut map = self
            .workspace_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let tx = map
            .entry(pilot_workspace_id.to_string())
            .or_insert_with(|| broadcast::channel(RELAY_CHANNEL_CAPACITY).0);
        tx.subscribe()
    }

    pub fn broadcast_to_workspace_clients(&self, envelope: PilotRelayEnvelopeDto) -> usize {
        let map = self
            .workspace_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(tx) = map.get(&envelope.pilot_workspace_id) else {
            return 0;
        };
        tx.send(envelope).unwrap_or(0)
    }

    pub fn update_diff_snapshot(
        &self,
        pilot_workspace_id: &str,
        diff_files: Vec<PilotDiffFileDto>,
        files: Vec<PilotFileEntryDto>,
    ) {
        let mut map = self
            .live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let snap = map.entry(pilot_workspace_id.to_string()).or_default();
        snap.diff_files = diff_files;
        snap.files = files;
    }

    pub fn push_terminal_output(&self, pilot_workspace_id: &str, entry: PilotTerminalOutputDto) {
        let mut map = self
            .live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let snap = map.entry(pilot_workspace_id.to_string()).or_default();
        snap.terminal_tail.push(entry);
        if snap.terminal_tail.len() > MAX_TERMINAL_TAIL_LINES {
            let overflow = snap.terminal_tail.len() - MAX_TERMINAL_TAIL_LINES;
            snap.terminal_tail.drain(0..overflow);
        }
    }

    pub fn get_workspace_snapshot(&self, pilot_workspace_id: &str) -> PilotWorkspaceLiveSnapshot {
        let map = self
            .live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.get(pilot_workspace_id).cloned().unwrap_or_default()
    }

    pub fn remove_workspace_snapshot(&self, pilot_workspace_id: &str) {
        let mut map = self
            .live_snapshots
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.remove(pilot_workspace_id);
        let mut e2ee = self.e2ee_replay.lock().unwrap_or_else(|e| e.into_inner());
        e2ee.remove(pilot_workspace_id);
    }

    /// Buffers an opaque `e2ee_frame` ciphertext envelope for Zero-Peek replay to reconnecting clients.
    pub fn record_e2ee_frame(&self, envelope: PilotRelayEnvelopeDto) {
        if envelope.kind != "e2ee_frame" {
            return;
        }
        let mut map = self.e2ee_replay.lock().unwrap_or_else(|e| e.into_inner());
        let q = map.entry(envelope.pilot_workspace_id.clone()).or_default();
        q.push_back(envelope);
        while q.len() > MAX_E2EE_REPLAY_FRAMES {
            q.pop_front();
        }
    }

    pub fn replay_e2ee_frames(&self, pilot_workspace_id: &str) -> Vec<PilotRelayEnvelopeDto> {
        let map = self.e2ee_replay.lock().unwrap_or_else(|e| e.into_inner());
        map.get(pilot_workspace_id)
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn register_refs_waiter(
        &self,
        request_key: &str,
    ) -> oneshot::Receiver<PilotProjectRefsResponse> {
        let (tx, rx) = oneshot::channel();
        let mut map = self.refs_waiters.lock().unwrap_or_else(|e| e.into_inner());
        map.entry(request_key.to_string()).or_default().push(tx);
        rx
    }

    pub fn resolve_refs_waiters(&self, request_key: &str, resp: PilotProjectRefsResponse) {
        let senders = {
            let mut map = self.refs_waiters.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(request_key).unwrap_or_default()
        };
        for tx in senders {
            let _ = tx.send(resp.clone());
        }
    }

    pub fn register_worktrees_waiter(
        &self,
        request_key: &str,
    ) -> oneshot::Receiver<PilotProjectWorktreesResponse> {
        let (tx, rx) = oneshot::channel();
        let mut map = self
            .worktrees_waiters
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        map.entry(request_key.to_string()).or_default().push(tx);
        rx
    }

    pub fn resolve_worktrees_waiters(
        &self,
        request_key: &str,
        resp: PilotProjectWorktreesResponse,
    ) {
        let senders = {
            let mut map = self
                .worktrees_waiters
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            map.remove(request_key).unwrap_or_default()
        };
        for tx in senders {
            let _ = tx.send(resp.clone());
        }
    }

    /// Updates Paseo-style focus tracking for a user's Desktop/Mobile client.
    pub fn set_client_focus(
        &self,
        pilot_workspace_id: &str,
        user_id: Uuid,
        client_id: &str,
        focused: bool,
    ) {
        let mut map = self
            .focused_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if focused {
            map.entry(pilot_workspace_id.to_string())
                .or_default()
                .insert((user_id, client_id.to_string()));
        } else if let Some(set) = map.get_mut(pilot_workspace_id) {
            set.remove(&(user_id, client_id.to_string()));
            if set.is_empty() {
                map.remove(pilot_workspace_id);
            }
        }
    }

    /// Returns `true` if a mobile push alert should be sent for `user_id` on `pilot_workspace_id`.
    /// Suppresses notifications whenever `user_id` is already actively focused on that workspace.
    pub fn should_push_attention(&self, pilot_workspace_id: &str, user_id: Uuid) -> bool {
        let map = self
            .focused_clients
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        !map.get(pilot_workspace_id)
            .is_some_and(|set| set.iter().any(|(uid, _)| *uid == user_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn suppresses_push_when_user_is_focused_on_desktop() {
        let hub = PilotRelayHub::default();
        let uid = Uuid::new_v4();
        assert!(hub.should_push_attention("pws_1", uid));

        hub.set_client_focus("pws_1", uid, "desktop-mac", true);
        assert!(!hub.should_push_attention("pws_1", uid));

        hub.set_client_focus("pws_1", uid, "desktop-mac", false);
        assert!(hub.should_push_attention("pws_1", uid));
    }

    #[test]
    fn relays_blind_e2ee_envelope_and_caches_live_snapshots() {
        let hub = PilotRelayHub::default();
        let mut runner_rx = hub.register_runner("phost_1");
        let mut client_rx = hub.subscribe_workspace("pws_1");
        assert!(hub.is_runner_connected("phost_1"));

        let env = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_1".into(),
            seq: 7,
            kind: "e2ee_frame".into(),
            ciphertext_b64: Some("ZW5jcnlwdGVk".into()),
            nonce_b64: Some("bm9uY2U=".into()),
            sender_device_id: Some("dev_1".into()),
            control: None,
            ts: Utc::now(),
        };
        assert!(hub.send_to_runner("phost_1", env.clone()));
        assert_eq!(runner_rx.try_recv().unwrap(), env);

        assert_eq!(hub.broadcast_to_workspace_clients(env.clone()), 1);
        assert_eq!(client_rx.try_recv().unwrap(), env);

        hub.push_terminal_output(
            "pws_1",
            PilotTerminalOutputDto {
                stream: "stdout".into(),
                data: "tests passed".into(),
                ts: Utc::now(),
            },
        );
        let snap = hub.get_workspace_snapshot("pws_1");
        assert_eq!(snap.terminal_tail.len(), 1);
        assert_eq!(snap.terminal_tail[0].data, "tests passed");

        // Blind ciphertext replay buffer preserves opaque frames
        hub.record_e2ee_frame(env.clone());
        let replayed = hub.replay_e2ee_frames("pws_1");
        assert_eq!(replayed.len(), 1);
        assert_eq!(replayed[0].ciphertext_b64, env.ciphertext_b64);

        // Worktrees one-shot waiter resolves cleanly on runner `worktrees_snapshot`
        let mut wt_rx = hub.register_worktrees_waiter("wt:pproj-1:req1");
        hub.resolve_worktrees_waiters(
            "wt:pproj-1:req1",
            PilotProjectWorktreesResponse {
                is_git_repo: true,
                repo_path: "~/dev/OarChat".into(),
                worktrees: Vec::new(),
            },
        );
        let resolved = wt_rx.try_recv().unwrap();
        assert!(resolved.is_git_repo);
        assert_eq!(resolved.repo_path, "~/dev/OarChat");
    }

    #[test]
    fn client_ws_sanitizer_blocks_device_key_injection_and_cross_workspace_frames() {
        let forged_key_sync = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_1".into(),
            seq: 1,
            kind: "device_keys_sync".into(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: None,
            control: Some(serde_json::json!({ "keys": [] })),
            ts: Utc::now(),
        };
        assert!(
            sanitize_client_ws_envelope("pws_1", forged_key_sync).is_none(),
            "device_keys_sync injection from client WS must be blocked"
        );

        let cross_ws = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_other".into(),
            seq: 2,
            kind: "e2ee_frame".into(),
            ciphertext_b64: Some("ct".into()),
            nonce_b64: Some("nonce".into()),
            sender_device_id: Some("pdev_1".into()),
            control: None,
            ts: Utc::now(),
        };
        assert!(
            sanitize_client_ws_envelope("pws_1", cross_ws).is_none(),
            "cross-workspace frame must be blocked"
        );

        let valid_e2ee = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_1".into(),
            seq: 3,
            kind: "e2ee_frame".into(),
            ciphertext_b64: Some("ct".into()),
            nonce_b64: Some("nonce".into()),
            sender_device_id: Some("pdev_1".into()),
            control: Some(serde_json::json!({ "injected": true })),
            ts: Utc::now(),
        };
        let sanitized = sanitize_client_ws_envelope("pws_1", valid_e2ee).unwrap();
        assert_eq!(sanitized.kind, "e2ee_frame");
        assert!(
            sanitized.control.is_none(),
            "control must be stripped on e2ee_frame"
        );

        let valid_diff = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_1".into(),
            seq: 4,
            kind: "diff_request".into(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: None,
            control: None,
            ts: Utc::now(),
        };
        assert!(sanitize_client_ws_envelope("pws_1", valid_diff).is_some());
    }
}
