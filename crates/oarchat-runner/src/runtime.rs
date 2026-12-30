//! Live multi-workspace execution engine for `oarchat-runner`.
//!
//! Connects inbound relay/UDS envelopes (plaintext control OR X25519+ChaCha20-Poly1305
//! `e2ee_frame`) to real Git worktrees, real coding harness sessions (`Claude`, `Codex`,
//! `Pi`, `ACP`), persistent interactive Unix PTY sessions (`PtySession`), 60ms stream
//! coalescing, and Zero-Trust Ed25519 permission verification (`PermissionGate`).

use crate::coalescer::{CoalescedChunk, StreamCoalescer};
use crate::crypto::{PermissionGate, RunnerE2eeIdentity, sha256_hex};
use crate::git::{
    WorktreeSpec, collect_worktree_diff, create_worktree, expand_tilde_path, list_project_refs,
    list_workspace_files, list_worktrees, read_git_head_fast, remove_worktree,
    resolve_shared_cargo_target_dir,
};
use crate::harness::{HarnessAdapter, HarnessEvent, HarnessSession, HarnessSpawnOptions};
use crate::pty::PtySession;
use anyhow::{Result, anyhow};
use chrono::{Duration as ChronoDuration, Utc};
use oarchat_protocol::{PilotRelayEnvelopeDto, PilotSignedApprovalDto};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::{Mutex, broadcast};
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct PendingPermission {
    pub permission_id: String,
    pub agent_id: String,
    pub tool_name: String,
    pub command: String,
    pub cwd: String,
    pub nonce: String,
    pub expires_at_unix: i64,
}

struct ActiveWorkspace {
    repo_path: Option<PathBuf>,
    worktree_path: PathBuf,
    created_worktree: bool,
    provider: String,
    model: Option<String>,
    thinking_option_id: Option<String>,
    agent_mode: Option<String>,
    import_session_id: Option<String>,
    sessions: HashMap<String, Arc<Box<dyn HarnessSession>>>,
    pty: Option<Arc<PtySession>>,
    pending_permissions: HashMap<String, PendingPermission>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedWorkspaceRecord {
    pilot_workspace_id: String,
    repo_path: Option<PathBuf>,
    worktree_path: PathBuf,
    created_worktree: bool,
    provider: String,
    model: Option<String>,
    #[serde(default)]
    thinking_option_id: Option<String>,
    agent_mode: Option<String>,
    #[serde(default)]
    import_session_id: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct PersistedRunnerState {
    workspaces: Vec<PersistedWorkspaceRecord>,
}

pub struct RuntimeEngine {
    worktree_root: PathBuf,
    state_path: Option<PathBuf>,
    mcp_config_path: Option<PathBuf>,
    e2ee: Arc<RunnerE2eeIdentity>,
    workspaces: Arc<Mutex<HashMap<String, ActiveWorkspace>>>,
    permission_gate: Arc<Mutex<PermissionGate>>,
    outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    seq: AtomicI64,
}

impl RuntimeEngine {
    pub fn new(
        worktree_root: PathBuf,
        outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    ) -> Arc<Self> {
        let e2ee = RunnerE2eeIdentity::generate().expect("X25519 CSPRNG");
        Self::with_persistence(worktree_root, Arc::new(e2ee), None, None, outbound_tx)
    }

    pub fn with_e2ee(
        worktree_root: PathBuf,
        e2ee: Arc<RunnerE2eeIdentity>,
        outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    ) -> Arc<Self> {
        Self::with_persistence(worktree_root, e2ee, None, None, outbound_tx)
    }

    pub fn with_persistence(
        worktree_root: PathBuf,
        e2ee: Arc<RunnerE2eeIdentity>,
        state_path: Option<PathBuf>,
        mcp_config_path: Option<PathBuf>,
        outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    ) -> Arc<Self> {
        let mut restored = HashMap::new();
        if let Some(ref sp) = state_path
            && let Ok(raw) = std::fs::read_to_string(sp)
            && let Ok(persisted) = serde_json::from_str::<PersistedRunnerState>(&raw)
        {
            for rec in persisted.workspaces {
                if rec.worktree_path.exists() {
                    restored.insert(
                        rec.pilot_workspace_id,
                        ActiveWorkspace {
                            repo_path: rec.repo_path,
                            worktree_path: rec.worktree_path,
                            created_worktree: rec.created_worktree,
                            provider: rec.provider,
                            model: rec.model,
                            thinking_option_id: rec.thinking_option_id,
                            agent_mode: rec.agent_mode,
                            import_session_id: rec.import_session_id,
                            sessions: HashMap::new(),
                            pty: None,
                            pending_permissions: HashMap::new(),
                        },
                    );
                }
            }
            if !restored.is_empty() {
                info!(
                    restored = restored.len(),
                    state = %sp.display(),
                    "restored persisted Pilot workspaces across runner restart"
                );
            }
        }
        Arc::new(Self {
            worktree_root,
            state_path,
            mcp_config_path,
            e2ee,
            workspaces: Arc::new(Mutex::new(restored)),
            permission_gate: Arc::new(Mutex::new(PermissionGate::new())),
            outbound_tx,
            seq: AtomicI64::new(1),
        })
    }

    async fn persist_state_snapshot(&self) {
        let Some(ref path) = self.state_path else {
            return;
        };
        let records: Vec<PersistedWorkspaceRecord> = {
            let map = self.workspaces.lock().await;
            map.iter()
                .map(|(id, ws)| PersistedWorkspaceRecord {
                    pilot_workspace_id: id.clone(),
                    repo_path: ws.repo_path.clone(),
                    worktree_path: ws.worktree_path.clone(),
                    created_worktree: ws.created_worktree,
                    provider: ws.provider.clone(),
                    model: ws.model.clone(),
                    thinking_option_id: ws.thinking_option_id.clone(),
                    agent_mode: ws.agent_mode.clone(),
                    import_session_id: ws.import_session_id.clone(),
                })
                .collect()
        };
        let snap = PersistedRunnerState {
            workspaces: records,
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&snap) {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            let tmp = path.with_extension("json.tmp");
            if std::fs::write(&tmp, &bytes).is_ok() {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
                }
                let _ = std::fs::rename(&tmp, path);
            }
        }
    }

    /// Gracefully terminates every active PTY and harness subprocess group on daemon exit
    /// while preserving persisted workspace metadata for clean restart recovery.
    pub async fn shutdown_all(&self) {
        let (ptys, sessions): (Vec<Arc<PtySession>>, Vec<Arc<Box<dyn HarnessSession>>>) = {
            let mut map = self.workspaces.lock().await;
            let mut p = Vec::new();
            let mut s = Vec::new();
            for ws in map.values_mut() {
                if let Some(pty) = ws.pty.take() {
                    p.push(pty);
                }
                for (_, sess) in ws.sessions.drain() {
                    s.push(sess);
                }
            }
            (p, s)
        };
        for pty in ptys {
            pty.shutdown();
        }
        for sess in sessions {
            let _ = sess.shutdown().await;
        }
    }

    pub fn x25519_pubkey_b64(&self) -> String {
        self.e2ee.pubkey_b64()
    }

    pub async fn active_workspace_count(&self) -> u32 {
        self.workspaces.lock().await.len() as u32
    }

    pub async fn register_trusted_device(&self, device_id: &str, pubkey_b64: &str) -> Result<()> {
        self.permission_gate
            .lock()
            .await
            .register_trusted_device(device_id, pubkey_b64)
    }

    pub async fn register_pending_permission_for_test(
        &self,
        pilot_ws_id: &str,
        perm: PendingPermission,
    ) {
        let mut map = self.workspaces.lock().await;
        if let Some(ws) = map.get_mut(pilot_ws_id) {
            ws.pending_permissions
                .insert(perm.permission_id.clone(), perm);
        }
    }

    fn emit(&self, pilot_workspace_id: &str, kind: &str, control: Value) {
        let env = PilotRelayEnvelopeDto {
            pilot_workspace_id: pilot_workspace_id.to_string(),
            seq: self.seq.fetch_add(1, Ordering::Relaxed),
            kind: kind.to_string(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: Some("oarchat-runner".to_string()),
            control: Some(control),
            ts: Utc::now(),
        };
        let _ = self.outbound_tx.send(env);
    }

    /// Emits a Zero-Peek X25519+ChaCha20-Poly1305 encrypted `e2ee_frame` for every paired
    /// client device that registered an X25519 public key (relay server sees only ciphertext).
    /// Returns `true` when at least one paired E2EE peer received encrypted ciphertext so
    /// callers can suppress plaintext transmission (strict Zero-Peek).
    async fn emit_e2ee_for_peers(
        &self,
        pilot_workspace_id: &str,
        inner_kind: &str,
        payload: &Value,
    ) -> bool {
        let peers = self.permission_gate.lock().await.all_x25519_peers();
        if peers.is_empty() {
            return false;
        }
        let inner = json!({
            "inner_kind": inner_kind,
            "payload": payload,
        });
        let mut emitted = false;
        for (dev_id, peer_x25519) in peers {
            if let Ok(ch) = self.e2ee.derive_channel(&peer_x25519, pilot_workspace_id)
                && let Ok((ct, nonce)) = ch.encrypt_json(&inner)
            {
                let env = PilotRelayEnvelopeDto {
                    pilot_workspace_id: pilot_workspace_id.to_string(),
                    seq: self.seq.fetch_add(1, Ordering::Relaxed),
                    kind: "e2ee_frame".to_string(),
                    ciphertext_b64: Some(ct),
                    nonce_b64: Some(nonce),
                    sender_device_id: Some(format!("runner->{}", dev_id)),
                    control: None,
                    ts: Utc::now(),
                };
                let _ = self.outbound_tx.send(env);
                emitted = true;
            }
        }
        emitted
    }

    /// Strict Zero-Peek emission for sensitive session payloads (`assistant_delta`,
    /// `assistant_message`, `tool_trace`, `terminal_out`, `diff_snapshot`):
    /// - When paired X25519 peers exist, emits ONLY `e2ee_frame` ciphertext (zero plaintext
    ///   ever reaches the relay server, and live clients never see duplicate frames).
    /// - Falls back to plaintext `self.emit` only when no X25519 peer key has been paired yet.
    async fn emit_sensitive(&self, pilot_workspace_id: &str, kind: &str, payload: Value) {
        if !self
            .emit_e2ee_for_peers(pilot_workspace_id, kind, &payload)
            .await
        {
            self.emit(pilot_workspace_id, kind, payload);
        }
    }

    fn adapter_for(&self, provider: &str) -> Box<dyn HarnessAdapter> {
        let cfg_dir = self.state_path.as_deref().and_then(std::path::Path::parent);
        crate::harness::resolve_harness_adapter(provider, cfg_dir)
    }

    pub async fn handle_envelope(self: &Arc<Self>, env: PilotRelayEnvelopeDto) {
        let pws_id = env.pilot_workspace_id.clone();

        // Unwrap Zero-Peek `e2ee_frame` encrypted by a paired client device before dispatching
        if env.kind == "e2ee_frame" {
            match self.decrypt_inbound_e2ee(&env).await {
                Ok((inner_kind, inner_ctrl)) => {
                    let unwrapped = PilotRelayEnvelopeDto {
                        pilot_workspace_id: pws_id,
                        seq: env.seq,
                        kind: inner_kind,
                        ciphertext_b64: None,
                        nonce_b64: None,
                        sender_device_id: env.sender_device_id,
                        control: Some(inner_ctrl),
                        ts: env.ts,
                    };
                    Box::pin(self.handle_envelope(unwrapped)).await;
                }
                Err(err) => {
                    warn!(pilot_workspace_id = %pws_id, "failed to decrypt inbound e2ee_frame: {err:#}");
                    self.emit(
                        &pws_id,
                        "runner_error",
                        json!({ "kind": "e2ee_frame", "message": err.to_string() }),
                    );
                }
            }
            return;
        }

        let ctrl = env.control.clone().unwrap_or(Value::Null);
        let res = match env.kind.as_str() {
            "device_keys_sync" => self.handle_device_keys_sync(&ctrl).await,
            "workspace_create" => self.handle_workspace_create(&pws_id, &ctrl).await,
            "agent_create" => self.handle_agent_create(&pws_id, &ctrl).await,
            "prompt" => self.handle_prompt(&pws_id, &ctrl).await,
            "cancel_turn" => self.handle_cancel_turn(&pws_id, &ctrl).await,
            "permission_resolve" => self.handle_permission_resolve(&pws_id, &ctrl).await,
            "terminal_in" => self.handle_terminal_in(&pws_id, &ctrl).await,
            "diff_request" => self.handle_diff_request(&pws_id).await,
            "refs_request" => self.handle_refs_request(&pws_id, &ctrl).await,
            "worktrees_request" => self.handle_worktrees_request(&pws_id, &ctrl).await,
            "merge_pr" => self.handle_merge_pr(&pws_id, &ctrl).await,
            "workspace_archive" => self.handle_workspace_archive(&pws_id).await,
            other => {
                info!(kind = other, pilot_workspace_id = %pws_id, "ignoring unsupported envelope kind");
                Ok(())
            }
        };
        if let Err(err) = res {
            warn!(kind = %env.kind, pilot_workspace_id = %pws_id, "runner envelope handling error: {err:#}");
            self.emit(
                &pws_id,
                "runner_error",
                json!({
                    "kind": env.kind,
                    "message": err.to_string(),
                }),
            );
        }
    }

    async fn decrypt_inbound_e2ee(&self, env: &PilotRelayEnvelopeDto) -> Result<(String, Value)> {
        let dev_id = env
            .sender_device_id
            .as_deref()
            .ok_or_else(|| anyhow!("e2ee_frame missing sender_device_id"))?;
        let ct = env
            .ciphertext_b64
            .as_deref()
            .ok_or_else(|| anyhow!("e2ee_frame missing ciphertext_b64"))?;
        let nonce = env
            .nonce_b64
            .as_deref()
            .ok_or_else(|| anyhow!("e2ee_frame missing nonce_b64"))?;
        let peer_x25519 = self
            .permission_gate
            .lock()
            .await
            .device_x25519(dev_id)
            .map(ToString::to_string)
            .ok_or_else(|| anyhow!("unpaired X25519 device: {dev_id}"))?;

        let ch = self
            .e2ee
            .derive_channel(&peer_x25519, &env.pilot_workspace_id)?;
        let decrypted = ch.decrypt_json(ct, nonce)?;
        let inner_kind = decrypted
            .get("inner_kind")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("decrypted e2ee_frame missing inner_kind"))?
            .to_string();
        let payload = decrypted.get("payload").cloned().unwrap_or(Value::Null);
        Ok((inner_kind, payload))
    }

    async fn handle_device_keys_sync(&self, ctrl: &Value) -> Result<()> {
        let Some(keys) = ctrl.get("keys").and_then(Value::as_array) else {
            return Ok(());
        };
        let mut gate = self.permission_gate.lock().await;
        for item in keys {
            if let (Some(dev_id), Some(pub_b64)) = (
                item.get("device_id").and_then(Value::as_str),
                item.get("ed25519_pubkey_b64").and_then(Value::as_str),
            ) {
                if let Err(err) = gate.register_trusted_device(dev_id, pub_b64) {
                    warn!(
                        device_id = dev_id,
                        "skipping invalid device pubkey: {err:#}"
                    );
                }
                if let Some(x25519_b64) = item.get("x25519_pubkey_b64").and_then(Value::as_str) {
                    gate.register_device_x25519(dev_id, x25519_b64);
                }
            }
        }
        Ok(())
    }

    async fn handle_workspace_create(self: &Arc<Self>, pws_id: &str, ctrl: &Value) -> Result<()> {
        let repo_path = ctrl
            .get("repo_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_tilde_path);
        let existing_worktree_path = ctrl
            .get("existing_worktree_path")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(expand_tilde_path);
        let isolation = ctrl
            .get("isolation_mode")
            .and_then(Value::as_str)
            .unwrap_or("worktree");
        let mut branch = ctrl
            .get("branch")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("feat/pilot-task")
            .to_string();
        let base_ref = ctrl
            .get("base_ref")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .unwrap_or("main")
            .to_string();
        let ref_mode = ctrl
            .get("ref_mode")
            .and_then(Value::as_str)
            .unwrap_or("branch_off")
            .to_string();
        let pr_number = ctrl
            .get("pr_number")
            .and_then(Value::as_u64)
            .and_then(|n| u32::try_from(n).ok())
            .filter(|&n| n > 0);
        let provider = ctrl
            .get("provider")
            .and_then(Value::as_str)
            .unwrap_or("codex")
            .to_string();
        let model = ctrl
            .get("model")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let thinking_option_id = ctrl
            .get("thinking_option_id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let agent_mode = ctrl
            .get("agent_mode")
            .and_then(Value::as_str)
            .map(ToString::to_string);
        let import_session_id = ctrl
            .get("import_session_id")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToString::to_string);
        let agent_id = ctrl
            .get("agent_id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("pagent-{pws_id}"));

        let (worktree_path, created_worktree) = if isolation == "existing" {
            let target = existing_worktree_path.ok_or_else(|| {
                anyhow!("existing_worktree_path is required when isolation_mode is 'existing'")
            })?;
            if !target.is_dir() {
                return Err(anyhow!(
                    "existing worktree directory does not exist: {}",
                    target.display()
                ));
            }
            let resolved = std::fs::canonicalize(&target).unwrap_or(target);
            if let Ok(head) = read_git_head_fast(&resolved)
                && let Some(real_branch) = head.branch
                && !real_branch.is_empty()
            {
                branch = real_branch;
            }
            // Non-owning mount (aligned with Paseo): archiving NEVER removes this folder on disk!
            (resolved, false)
        } else if let Some(ref repo) = repo_path {
            if isolation == "worktree" && repo.join(".git").exists() {
                let target = self.worktree_root.join(pws_id);
                let created = create_worktree(&WorktreeSpec {
                    repo_path: repo.clone(),
                    worktree_path: target,
                    branch: branch.clone(),
                    base_ref: base_ref.clone(),
                    ref_mode,
                    pr_number,
                })
                .await?;
                if let Ok(head) = read_git_head_fast(&created)
                    && let Some(real_branch) = head.branch
                    && !real_branch.is_empty()
                {
                    branch = real_branch;
                }
                (created, true)
            } else {
                if let Ok(head) = read_git_head_fast(repo)
                    && let Some(real_branch) = head.branch
                    && !real_branch.is_empty()
                {
                    branch = real_branch;
                }
                (repo.clone(), false)
            }
        } else {
            let fallback = self.worktree_root.join(pws_id);
            tokio::fs::create_dir_all(&fallback).await?;
            (fallback, false)
        };

        {
            let mut map = self.workspaces.lock().await;
            map.insert(
                pws_id.to_string(),
                ActiveWorkspace {
                    repo_path: repo_path.clone(),
                    worktree_path: worktree_path.clone(),
                    created_worktree,
                    provider: provider.clone(),
                    model: model.clone(),
                    thinking_option_id: thinking_option_id.clone(),
                    agent_mode: agent_mode.clone(),
                    import_session_id,
                    sessions: HashMap::new(),
                    pty: None,
                    pending_permissions: HashMap::new(),
                },
            );
        }
        self.persist_state_snapshot().await;

        self.emit(
            pws_id,
            "workspace_ready",
            json!({
                "worktree_path": worktree_path.display().to_string(),
                "branch": branch,
                "created_worktree": created_worktree,
            }),
        );

        let _ = self.handle_diff_request(pws_id).await;

        if let Some(prompt) = ctrl
            .get("initial_prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            self.handle_prompt(
                pws_id,
                &json!({
                    "agent_id": agent_id,
                    "provider": provider,
                    "model": model,
                    "thinking_option_id": thinking_option_id,
                    "agent_mode": agent_mode,
                    "prompt": prompt,
                }),
            )
            .await?;
        }
        Ok(())
    }

    async fn ensure_agent_session(
        self: &Arc<Self>,
        pws_id: &str,
        agent_id: &str,
        provider_override: Option<&str>,
        model_override: Option<&str>,
        thinking_override: Option<&str>,
        mode_override: Option<&str>,
    ) -> Result<Arc<Box<dyn HarnessSession>>> {
        let (cwd, repo_path, provider, model, thinking_option_id, agent_mode, import_sid) = {
            let map = self.workspaces.lock().await;
            let ws = map
                .get(pws_id)
                .ok_or_else(|| anyhow!("workspace '{pws_id}' not initialized on runner"))?;
            if let Some(existing) = ws.sessions.get(agent_id) {
                return Ok(Arc::clone(existing));
            }
            (
                ws.worktree_path.clone(),
                ws.repo_path.clone(),
                provider_override.unwrap_or(&ws.provider).to_string(),
                model_override
                    .map(ToString::to_string)
                    .or_else(|| ws.model.clone()),
                thinking_override
                    .map(ToString::to_string)
                    .or_else(|| ws.thinking_option_id.clone()),
                mode_override
                    .map(ToString::to_string)
                    .or_else(|| ws.agent_mode.clone()),
                ws.import_session_id.clone(),
            )
        };

        let shared_cargo_target_dir = repo_path
            .as_deref()
            .or(Some(cwd.as_path()))
            .and_then(resolve_shared_cargo_target_dir);
        let adapter = self.adapter_for(&provider);
        let (session, rx) = adapter
            .spawn_session(HarnessSpawnOptions {
                cwd,
                model,
                thinking_option_id,
                mode: agent_mode,
                session_id: import_sid,
                mcp_config_path: self.mcp_config_path.clone(),
                shared_cargo_target_dir,
            })
            .await?;
        let arc_sess = Arc::new(session);

        {
            let mut map = self.workspaces.lock().await;
            if let Some(ws) = map.get_mut(pws_id) {
                ws.sessions
                    .insert(agent_id.to_string(), Arc::clone(&arc_sess));
            }
        }

        let engine = Arc::clone(self);
        let pws_owned = pws_id.to_string();
        let aid_owned = agent_id.to_string();
        let prov_owned = provider.clone();
        tokio::spawn(async move {
            engine
                .pump_harness_events(pws_owned, aid_owned, prov_owned, rx)
                .await;
        });

        Ok(arc_sess)
    }

    async fn pump_harness_events(
        self: Arc<Self>,
        pws_id: String,
        agent_id: String,
        provider: String,
        mut rx: tokio::sync::mpsc::UnboundedReceiver<HarnessEvent>,
    ) {
        let mut coalescer = StreamCoalescer::default_window();
        let mut tick = tokio::time::interval(Duration::from_millis(60));
        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if let Some(chunk) = coalescer.flush_if_due(Instant::now()) {
                        self.emit_coalesced(&pws_id, &provider, chunk).await;
                    }
                }
                maybe_ev = rx.recv() => {
                    let Some(ev) = maybe_ev else {
                        if let Some(chunk) = coalescer.flush() {
                            self.emit_coalesced(&pws_id, &provider, chunk).await;
                        }
                        break;
                    };
                    match ev {
                        HarnessEvent::AssistantDelta { text } => {
                            for c in coalescer.push(CoalescedChunk::AssistantText { agent_id: agent_id.clone(), text }, Instant::now()) {
                                self.emit_coalesced(&pws_id, &provider, c).await;
                            }
                        }
                        HarnessEvent::AssistantMessage { text } => {
                            if let Some(c) = coalescer.flush() {
                                self.emit_coalesced(&pws_id, &provider, c).await;
                            }
                            let payload = json!({
                                "agent_id": agent_id,
                                "role_label": provider,
                                "content": text,
                            });
                            self.emit_sensitive(&pws_id, "assistant_message", payload)
                                .await;
                        }
                        HarnessEvent::ToolTrace { tool_name, command, status, duration_ms } => {
                            for c in coalescer.push(CoalescedChunk::ToolEvent { agent_id: agent_id.clone(), tool_name, command, status, duration_ms }, Instant::now()) {
                                self.emit_coalesced(&pws_id, &provider, c).await;
                            }
                        }
                        HarnessEvent::PermissionRequest { permission_id, tool_name, command, cwd } => {
                            for c in coalescer.push(CoalescedChunk::PermissionRequired { agent_id: agent_id.clone(), permission_id, tool_name, command, cwd }, Instant::now()) {
                                self.emit_coalesced(&pws_id, &provider, c).await;
                            }
                        }
                        HarnessEvent::StatusChanged { status } => {
                            self.emit(&pws_id, "status", json!({
                                "agent_id": agent_id,
                                "status": status,
                            }));
                        }
                        HarnessEvent::TurnComplete { worked_secs } => {
                            for c in coalescer.push(CoalescedChunk::TurnComplete { agent_id: agent_id.clone(), worked_secs }, Instant::now()) {
                                self.emit_coalesced(&pws_id, &provider, c).await;
                            }
                            let _ = self.handle_diff_request(&pws_id).await;
                        }
                        HarnessEvent::Error { message } => {
                            self.emit(&pws_id, "runner_error", json!({
                                "agent_id": agent_id,
                                "message": message,
                            }));
                        }
                    }
                }
            }
        }
    }

    async fn emit_coalesced(&self, pws_id: &str, provider: &str, chunk: CoalescedChunk) {
        match chunk {
            CoalescedChunk::AssistantText { agent_id, text } => {
                let payload = json!({
                    "agent_id": agent_id,
                    "role_label": provider,
                    "content": text,
                });
                self.emit_sensitive(pws_id, "assistant_delta", payload)
                    .await;
            }
            CoalescedChunk::ToolEvent {
                agent_id,
                tool_name,
                command,
                status,
                duration_ms,
            } => {
                let payload = json!({
                    "agent_id": agent_id,
                    "tool_name": tool_name,
                    "tool_command": command,
                    "tool_status": status,
                    "tool_duration_ms": duration_ms,
                });
                self.emit_sensitive(pws_id, "tool_trace", payload).await;
            }
            CoalescedChunk::PermissionRequired {
                agent_id,
                permission_id,
                tool_name,
                command,
                cwd,
            } => {
                let nonce = format!("nonce-{}", uuid::Uuid::new_v4().simple());
                let expires_at = Utc::now() + ChronoDuration::minutes(10);
                let cmd_sha = sha256_hex(&command);
                {
                    let mut map = self.workspaces.lock().await;
                    if let Some(ws) = map.get_mut(pws_id) {
                        ws.pending_permissions.insert(
                            permission_id.clone(),
                            PendingPermission {
                                permission_id: permission_id.clone(),
                                agent_id: agent_id.clone(),
                                tool_name: tool_name.clone(),
                                command: command.clone(),
                                cwd: cwd.clone(),
                                nonce: nonce.clone(),
                                expires_at_unix: expires_at.timestamp(),
                            },
                        );
                    }
                }
                self.emit(
                    pws_id,
                    "permission_request",
                    json!({
                        "id": permission_id,
                        "agent_id": agent_id,
                        "tool_name": tool_name,
                        "command_preview": command,
                        "command_sha256": cmd_sha,
                        "cwd": cwd,
                        "risk_level": "high",
                        "nonce": nonce,
                        "expires_at": expires_at.to_rfc3339(),
                    }),
                );
            }
            CoalescedChunk::TurnComplete {
                agent_id,
                worked_secs,
            } => {
                self.emit(
                    pws_id,
                    "status",
                    json!({
                        "agent_id": agent_id,
                        "status": "review",
                        "worked_secs": worked_secs,
                    }),
                );
            }
        }
    }

    async fn handle_agent_create(self: &Arc<Self>, pws_id: &str, ctrl: &Value) -> Result<()> {
        let agent_id = ctrl
            .get("agent_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing agent_id"))?;
        let provider = ctrl.get("provider").and_then(Value::as_str);
        let model = ctrl.get("model").and_then(Value::as_str);
        let thinking = ctrl.get("thinking_option_id").and_then(Value::as_str);
        let mode = ctrl.get("agent_mode").and_then(Value::as_str);
        let _ = self
            .ensure_agent_session(pws_id, agent_id, provider, model, thinking, mode)
            .await?;
        Ok(())
    }

    async fn handle_prompt(self: &Arc<Self>, pws_id: &str, ctrl: &Value) -> Result<()> {
        let prompt = ctrl
            .get("prompt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| anyhow!("empty prompt"))?;
        let agent_id = ctrl
            .get("agent_id")
            .and_then(Value::as_str)
            .map(ToString::to_string)
            .unwrap_or_else(|| format!("pagent-{pws_id}"));
        let provider = ctrl.get("provider").and_then(Value::as_str);
        let model = ctrl.get("model").and_then(Value::as_str);
        let thinking = ctrl.get("thinking_option_id").and_then(Value::as_str);
        let mode = ctrl.get("agent_mode").and_then(Value::as_str);

        let full_prompt = if let Some(fp) = ctrl.get("steer_file_path").and_then(Value::as_str) {
            if let Some(ln) = ctrl.get("steer_line").and_then(Value::as_u64) {
                format!("[Steer {fp}:{ln}] {prompt}")
            } else {
                format!("[Steer {fp}] {prompt}")
            }
        } else {
            prompt.to_string()
        };

        let sess = self
            .ensure_agent_session(pws_id, &agent_id, provider, model, thinking, mode)
            .await?;
        self.emit(
            pws_id,
            "status",
            json!({ "agent_id": agent_id, "status": "working" }),
        );
        sess.send_prompt(&full_prompt).await
    }

    async fn handle_cancel_turn(&self, pws_id: &str, ctrl: &Value) -> Result<()> {
        let target_agent = ctrl.get("agent_id").and_then(Value::as_str);
        let sessions: Vec<(String, Arc<Box<dyn HarnessSession>>)> = {
            let map = self.workspaces.lock().await;
            let Some(ws) = map.get(pws_id) else {
                return Ok(());
            };
            ws.sessions
                .iter()
                .filter(|(id, _)| target_agent.is_none_or(|t| t == id.as_str()))
                .map(|(id, s)| (id.clone(), Arc::clone(s)))
                .collect()
        };
        for (aid, sess) in sessions {
            let _ = sess.cancel_turn().await;
            self.emit(
                pws_id,
                "status",
                json!({ "agent_id": aid, "status": "idle" }),
            );
        }
        Ok(())
    }

    async fn handle_permission_resolve(&self, pws_id: &str, ctrl: &Value) -> Result<()> {
        let perm_id = ctrl
            .get("permission_id")
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow!("missing permission_id"))?;
        let decision = ctrl
            .get("decision")
            .and_then(Value::as_str)
            .unwrap_or("deny");
        let signed: Option<PilotSignedApprovalDto> = ctrl
            .get("signed_approval")
            .and_then(|v| serde_json::from_value(v.clone()).ok());

        let (pending, session) = {
            let map = self.workspaces.lock().await;
            let ws = map
                .get(pws_id)
                .ok_or_else(|| anyhow!("workspace '{pws_id}' not found on runner"))?;
            let pending = ws
                .pending_permissions
                .get(perm_id)
                .cloned()
                .ok_or_else(|| anyhow!("unknown pending permission '{perm_id}'"))?;
            let sess = ws.sessions.get(&pending.agent_id).cloned();
            (pending, sess)
        };

        if decision != "deny" {
            let approval = signed.as_ref().ok_or_else(|| {
                anyhow!("Zero-Trust refusal: missing Ed25519 signed_approval for '{perm_id}'")
            })?;
            let mut gate = self.permission_gate.lock().await;
            gate.verify_now(
                approval,
                &pending.permission_id,
                &pending.command,
                &pending.cwd,
                &pending.nonce,
            )?;
        }

        {
            let mut map = self.workspaces.lock().await;
            if let Some(ws) = map.get_mut(pws_id) {
                ws.pending_permissions.remove(perm_id);
            }
        }

        if let Some(sess) = session {
            sess.resolve_permission(perm_id, decision, signed.as_ref())
                .await?;
        }
        self.emit(
            pws_id,
            "permission_resolved",
            json!({
                "permission_id": perm_id,
                "decision": decision,
                "verified_ed25519": decision != "deny",
            }),
        );
        Ok(())
    }

    async fn ensure_workspace_pty(
        self: &Arc<Self>,
        pws_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<Arc<PtySession>> {
        let cwd = {
            let map = self.workspaces.lock().await;
            let ws = map
                .get(pws_id)
                .ok_or_else(|| anyhow!("workspace '{pws_id}' not initialized on runner"))?;
            if let Some(existing) = ws.pty.as_ref() {
                let _ = existing.resize(cols, rows);
                return Ok(Arc::clone(existing));
            }
            ws.worktree_path.clone()
        };

        let (pty, mut rx) = PtySession::spawn(&cwd, cols, rows)?;
        let arc_pty = Arc::new(pty);
        {
            let mut map = self.workspaces.lock().await;
            if let Some(ws) = map.get_mut(pws_id) {
                ws.pty = Some(Arc::clone(&arc_pty));
            }
        }

        let engine = Arc::clone(self);
        let pws_owned = pws_id.to_string();
        tokio::spawn(async move {
            while let Some(chunk) = rx.recv().await {
                let payload = json!({ "stream": "stdout", "data": chunk });
                engine
                    .emit_sensitive(&pws_owned, "terminal_out", payload)
                    .await;
            }
        });

        Ok(arc_pty)
    }

    async fn handle_terminal_in(self: &Arc<Self>, pws_id: &str, ctrl: &Value) -> Result<()> {
        let raw_data = ctrl.get("data").and_then(Value::as_str).unwrap_or("");
        let cols = ctrl.get("cols").and_then(Value::as_u64).unwrap_or(120) as u16;
        let rows = ctrl.get("rows").and_then(Value::as_u64).unwrap_or(32) as u16;

        let pty = self.ensure_workspace_pty(pws_id, cols, rows).await?;
        if !raw_data.is_empty() {
            pty.write_input(raw_data)?;
        }
        Ok(())
    }

    async fn handle_diff_request(&self, pws_id: &str) -> Result<()> {
        let cwd = {
            let map = self.workspaces.lock().await;
            let Some(ws) = map.get(pws_id) else {
                return Ok(());
            };
            ws.worktree_path.clone()
        };
        if !cwd.join(".git").exists() {
            return Ok(());
        }
        let diff_files = collect_worktree_diff(&cwd).await.unwrap_or_default();
        let additions: u32 = diff_files.iter().map(|f| f.additions).sum();
        let deletions: u32 = diff_files.iter().map(|f| f.deletions).sum();
        let files = list_workspace_files(&cwd).await.unwrap_or_default();
        let payload = json!({
            "additions": additions,
            "deletions": deletions,
            "diff_files": diff_files,
            "files": files,
        });
        if self
            .emit_e2ee_for_peers(pws_id, "diff_snapshot", &payload)
            .await
        {
            // Zero-Peek metadata-only counts (zero filenames or source code hunks on relay)
            self.emit(
                pws_id,
                "diff_counts",
                json!({
                    "additions": additions,
                    "deletions": deletions,
                }),
            );
        } else {
            self.emit(pws_id, "diff_snapshot", payload);
        }
        Ok(())
    }

    async fn handle_refs_request(&self, pws_id: &str, ctrl: &Value) -> Result<()> {
        let path = ctrl
            .get("repo_path")
            .and_then(Value::as_str)
            .map(expand_tilde_path);
        let default_hint = ctrl
            .get("default_branch")
            .and_then(Value::as_str)
            .unwrap_or("main");
        let resolved = match path {
            Some(p) => p,
            None => {
                let map = self.workspaces.lock().await;
                match map
                    .get(pws_id)
                    .and_then(|w| w.repo_path.clone().or(Some(w.worktree_path.clone())))
                {
                    Some(p) => p,
                    None => {
                        let empty = oarchat_protocol::PilotProjectRefsResponse::default();
                        self.emit(
                            pws_id,
                            "refs_snapshot",
                            serde_json::to_value(&empty).unwrap_or_else(|_| json!({})),
                        );
                        return Ok(());
                    }
                }
            }
        };
        let resp = match list_project_refs(&resolved, default_hint).await {
            Ok(r) => r,
            Err(err) => {
                warn!(path = %resolved.display(), "list_project_refs failed: {err:#}");
                oarchat_protocol::PilotProjectRefsResponse {
                    default_branch: default_hint.to_string(),
                    ..Default::default()
                }
            }
        };
        self.emit(
            pws_id,
            "refs_snapshot",
            serde_json::to_value(&resp).unwrap_or_else(|_| json!({})),
        );
        Ok(())
    }

    async fn handle_worktrees_request(&self, pws_id: &str, ctrl: &Value) -> Result<()> {
        let path = ctrl
            .get("repo_path")
            .and_then(Value::as_str)
            .map(expand_tilde_path);
        let resolved = match path {
            Some(p) => p,
            None => {
                let map = self.workspaces.lock().await;
                match map
                    .get(pws_id)
                    .and_then(|w| w.repo_path.clone().or(Some(w.worktree_path.clone())))
                {
                    Some(p) => p,
                    None => {
                        let empty = oarchat_protocol::PilotProjectWorktreesResponse::default();
                        self.emit(
                            pws_id,
                            "worktrees_snapshot",
                            serde_json::to_value(&empty).unwrap_or_else(|_| json!({})),
                        );
                        return Ok(());
                    }
                }
            }
        };
        // Always emit `worktrees_snapshot` even on git error so backend waiters resolve immediately
        // instead of stalling until timeout.
        let resp = match list_worktrees(&resolved, Some(&self.worktree_root)).await {
            Ok(r) => r,
            Err(err) => {
                warn!(path = %resolved.display(), "list_worktrees failed: {err:#}");
                oarchat_protocol::PilotProjectWorktreesResponse {
                    is_git_repo: false,
                    repo_path: resolved.display().to_string(),
                    worktrees: Vec::new(),
                }
            }
        };
        self.emit(
            pws_id,
            "worktrees_snapshot",
            serde_json::to_value(&resp).unwrap_or_else(|_| json!({})),
        );
        Ok(())
    }

    async fn handle_merge_pr(&self, pws_id: &str, ctrl: &Value) -> Result<()> {
        let cwd = {
            let map = self.workspaces.lock().await;
            let Some(ws) = map.get(pws_id) else {
                return Ok(());
            };
            ws.worktree_path.clone()
        };
        let pr_num = ctrl.get("pr_number").and_then(Value::as_u64);
        let mut cmd = tokio::process::Command::new("gh");
        cmd.current_dir(&cwd).args(["pr", "merge", "--merge"]);
        if let Some(n) = pr_num {
            cmd.arg(n.to_string());
        }
        let out = cmd.output().await;
        match out {
            Ok(o) if o.status.success() => {
                self.emit(pws_id, "status", json!({ "status": "done" }));
                let _ = self.handle_diff_request(pws_id).await;
            }
            Ok(o) => {
                let err = String::from_utf8_lossy(&o.stderr).trim().to_string();
                self.emit(
                    pws_id,
                    "runner_error",
                    json!({
                        "kind": "merge_pr",
                        "message": if err.is_empty() { "gh pr merge failed".to_string() } else { err }
                    }),
                );
            }
            Err(err) => {
                self.emit(
                    pws_id,
                    "runner_error",
                    json!({ "kind": "merge_pr", "message": format!("gh CLI unavailable: {err}") }),
                );
            }
        }
        Ok(())
    }

    async fn handle_workspace_archive(&self, pws_id: &str) -> Result<()> {
        let removed = { self.workspaces.lock().await.remove(pws_id) };
        let Some(ws) = removed else {
            return Ok(());
        };
        if let Some(pty) = ws.pty {
            pty.shutdown();
        }
        for (_, sess) in ws.sessions {
            let _ = sess.shutdown().await;
        }
        if ws.created_worktree
            && let Some(ref repo) = ws.repo_path
        {
            let _ = remove_worktree(repo, &ws.worktree_path, true).await;
        }
        self.persist_state_snapshot().await;
        self.emit(
            pws_id,
            "workspace_archived",
            json!({ "worktree_removed": ws.created_worktree }),
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crypto::DeviceApprovalSigner;
    use std::process::Command as StdCommand;

    #[tokio::test]
    async fn runtime_engine_runs_full_worktree_pty_e2ee_ed25519_and_archive_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt_root = tmp.path().join("worktrees");
        std::fs::create_dir_all(&repo).unwrap();

        let run_git = |args: &[&str]| {
            let st = StdCommand::new("git")
                .current_dir(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "OarChat Test")
                .env("GIT_AUTHOR_EMAIL", "test@oarchat.local")
                .env("GIT_COMMITTER_NAME", "OarChat Test")
                .env("GIT_COMMITTER_EMAIL", "test@oarchat.local")
                .status()
                .unwrap();
            assert!(st.success());
        };
        run_git(&["init", "-b", "main"]);
        std::fs::write(repo.join("lib.rs"), "pub fn v() -> u32 { 1 }\n").unwrap();
        run_git(&["add", "lib.rs"]);
        run_git(&["commit", "-m", "init"]);

        let (out_tx, mut out_rx) = broadcast::channel(128);
        let engine = RuntimeEngine::new(wt_root.clone(), out_tx);
        let signer = DeviceApprovalSigner::generate("dev_mbp").unwrap();
        let client_e2ee = RunnerE2eeIdentity::from_secret_bytes([55u8; 32]);

        // 1. Sync trusted Ed25519 + X25519 device keys
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "*".into(),
                seq: 1,
                kind: "device_keys_sync".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({
                    "keys": [{
                        "device_id": "dev_mbp",
                        "ed25519_pubkey_b64": signer.pubkey_b64(),
                        "x25519_pubkey_b64": client_e2ee.pubkey_b64()
                    }]
                })),
                ts: Utc::now(),
            })
            .await;

        // 2. Create real CoW worktree workspace
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_e2e".into(),
                seq: 2,
                kind: "workspace_create".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({
                    "repo_path": repo.display().to_string(),
                    "isolation_mode": "worktree",
                    "branch": "feat/runtime-e2e",
                    "base_ref": "main",
                    "ref_mode": "branch_off",
                    "provider": "pi"
                })),
                ts: Utc::now(),
            })
            .await;

        let ready = out_rx.recv().await.unwrap();
        assert_eq!(ready.kind, "workspace_ready");
        let wt_path = PathBuf::from(
            ready.control.as_ref().unwrap()["worktree_path"]
                .as_str()
                .unwrap(),
        );
        assert!(wt_path.exists());

        // 3. Send an E2EE-encrypted `terminal_in` envelope into the real interactive PTY!
        let ch = client_e2ee
            .derive_channel(&engine.x25519_pubkey_b64(), "pws_e2e")
            .unwrap();
        let (ct, nonce) = ch
            .encrypt_json(&json!({
                "inner_kind": "terminal_in",
                "payload": {
                    "data": "printf 'pub fn v() -> u32 { 2 }\\n' > lib.rs && echo \"PTY_\"\"E2EE_OK\"\n"
                }
            }))
            .unwrap();
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_e2e".into(),
                seq: 3,
                kind: "e2ee_frame".into(),
                ciphertext_b64: Some(ct),
                nonce_b64: Some(nonce),
                sender_device_id: Some("dev_mbp".into()),
                control: None,
                ts: Utc::now(),
            })
            .await;

        // Wait for encrypted `e2ee_frame` PTY output containing `PTY_E2EE_OK` AND prove zero plaintext leak
        let mut saw_e2ee_pty = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
        while tokio::time::Instant::now() < deadline && !saw_e2ee_pty {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(Duration::from_millis(200), out_rx.recv()).await
            {
                assert_ne!(
                    ev.kind, "terminal_out",
                    "Zero-Peek violated: plaintext terminal_out emitted while X25519 peer is paired"
                );
                if ev.kind == "e2ee_frame"
                    && let (Some(c), Some(n)) =
                        (ev.ciphertext_b64.as_deref(), ev.nonce_b64.as_deref())
                    && let Ok(pt) = ch.decrypt_json(c, n)
                    && pt["inner_kind"] == "terminal_out"
                    && pt["payload"]["data"]
                        .as_str()
                        .is_some_and(|s| s.contains("PTY_E2EE_OK"))
                {
                    saw_e2ee_pty = true;
                }
            }
        }
        assert!(saw_e2ee_pty, "expected E2EE decrypted PTY output");

        // 4. Verify live git diff reflects PTY edit strictly via E2EE (zero plaintext hunks on relay)
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_e2e".into(),
                seq: 4,
                kind: "diff_request".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: None,
                ts: Utc::now(),
            })
            .await;
        let mut saw_e2ee_diff = false;
        let mut saw_counts = false;
        let deadline2 = tokio::time::Instant::now() + Duration::from_secs(2);
        while tokio::time::Instant::now() < deadline2 && !(saw_e2ee_diff && saw_counts) {
            if let Ok(Ok(ev)) =
                tokio::time::timeout(Duration::from_millis(150), out_rx.recv()).await
            {
                assert_ne!(
                    ev.kind, "diff_snapshot",
                    "Zero-Peek violated: plaintext diff_snapshot emitted while X25519 peer is paired"
                );
                if ev.kind == "diff_counts" && ev.control.as_ref().unwrap()["additions"] == 1 {
                    saw_counts = true;
                } else if ev.kind == "e2ee_frame"
                    && let (Some(c), Some(n)) =
                        (ev.ciphertext_b64.as_deref(), ev.nonce_b64.as_deref())
                    && let Ok(pt) = ch.decrypt_json(c, n)
                    && pt["inner_kind"] == "diff_snapshot"
                    && pt["payload"]["additions"] == 1
                {
                    saw_e2ee_diff = true;
                }
            }
        }
        assert!(
            saw_e2ee_diff,
            "expected E2EE decrypted diff_snapshot with +1"
        );
        assert!(saw_counts, "expected metadata-only diff_counts with +1");

        // 5. Test real Ed25519 PermissionGate enforcement through RuntimeEngine
        let cmd = "git push -u origin feat/runtime-e2e";
        let cwd = wt_path.display().to_string();
        engine
            .register_pending_permission_for_test(
                "pws_e2e",
                PendingPermission {
                    permission_id: "perm_e2e".into(),
                    agent_id: "pagent-pws_e2e".into(),
                    tool_name: "Shell".into(),
                    command: cmd.into(),
                    cwd: cwd.clone(),
                    nonce: "n-e2e-1".into(),
                    expires_at_unix: Utc::now().timestamp() + 300,
                },
            )
            .await;

        let signed = signer.sign_approval(
            "perm_e2e",
            "allow",
            cmd,
            &cwd,
            "n-e2e-1",
            Utc::now().timestamp() + 300,
        );
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_e2e".into(),
                seq: 5,
                kind: "permission_resolve".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: Some("dev_mbp".into()),
                control: Some(json!({
                    "permission_id": "perm_e2e",
                    "decision": "allow",
                    "signed_approval": signed,
                })),
                ts: Utc::now(),
            })
            .await;

        // 6. Archive workspace shuts down PTY and removes worktree cleanly
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_e2e".into(),
                seq: 6,
                kind: "workspace_archive".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({ "teardown_worktree": true })),
                ts: Utc::now(),
            })
            .await;
        assert!(!wt_path.exists());
    }

    #[tokio::test]
    async fn runtime_engine_persists_and_restores_workspaces_across_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let wt_root = tmp.path().join("worktrees");
        let state_path = tmp.path().join("runner_state.json");
        let key_path = tmp.path().join("runner_x25519.key");

        let (out_tx, _) = broadcast::channel(32);
        let id1 = Arc::new(RunnerE2eeIdentity::load_or_create(&key_path).unwrap());
        let eng1 = RuntimeEngine::with_persistence(
            wt_root.clone(),
            Arc::clone(&id1),
            Some(state_path.clone()),
            None,
            out_tx.clone(),
        );

        eng1.handle_envelope(PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_persist_1".into(),
            seq: 1,
            kind: "workspace_create".into(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: None,
            control: Some(json!({
                "provider": "pi",
                "isolation_mode": "direct"
            })),
            ts: Utc::now(),
        })
        .await;
        assert_eq!(eng1.active_workspace_count().await, 1);
        assert!(state_path.exists());

        // Simulate clean daemon stop + fresh startup reading persisted key & workspace state
        eng1.shutdown_all().await;
        drop(eng1);

        let id2 = Arc::new(RunnerE2eeIdentity::load_or_create(&key_path).unwrap());
        assert_eq!(id1.pubkey_b64(), id2.pubkey_b64());
        let eng2 = RuntimeEngine::with_persistence(wt_root, id2, Some(state_path), None, out_tx);
        assert_eq!(
            eng2.active_workspace_count().await,
            1,
            "restarted runner must restore surviving workspaces automatically"
        );
    }

    #[tokio::test]
    async fn runtime_engine_mounts_existing_worktree_safely_and_preserves_dir_on_archive() {
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let wt_root = tmp.path().join("managed");
        std::fs::create_dir_all(&repo).unwrap();

        let run_git = |args: &[&str]| {
            let st = StdCommand::new("git")
                .current_dir(&repo)
                .args(args)
                .env("GIT_AUTHOR_NAME", "OarChat Test")
                .env("GIT_AUTHOR_EMAIL", "test@oarchat.local")
                .env("GIT_COMMITTER_NAME", "OarChat Test")
                .env("GIT_COMMITTER_EMAIL", "test@oarchat.local")
                .status()
                .unwrap();
            assert!(st.success());
        };
        run_git(&["init", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "root\n").unwrap();
        run_git(&["add", "README.md"]);
        run_git(&["commit", "-m", "init"]);

        // Create an externally managed worktree on disk
        let ext_wt = tmp.path().join("external-feature-wt");
        create_worktree(&WorktreeSpec {
            repo_path: repo.clone(),
            worktree_path: ext_wt.clone(),
            branch: "feat/reuse-me".to_string(),
            base_ref: "main".to_string(),
            ref_mode: "branch_off".to_string(),
            pr_number: None,
        })
        .await
        .unwrap();
        let ext_canon = std::fs::canonicalize(&ext_wt).unwrap();

        let (out_tx, mut out_rx) = broadcast::channel(64);
        let engine = RuntimeEngine::new(wt_root, out_tx);

        // 1. Discover worktrees via `worktrees_request`
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "wtreq:1".into(),
                seq: 1,
                kind: "worktrees_request".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({ "repo_path": repo.display().to_string() })),
                ts: Utc::now(),
            })
            .await;
        let snap_ev = out_rx.recv().await.unwrap();
        assert_eq!(snap_ev.kind, "worktrees_snapshot");
        assert_eq!(snap_ev.pilot_workspace_id, "wtreq:1");
        let parsed: oarchat_protocol::PilotProjectWorktreesResponse =
            serde_json::from_value(snap_ev.control.unwrap()).unwrap();
        assert!(parsed.is_git_repo);
        assert_eq!(parsed.worktrees.len(), 2);

        // 2. Attach workspace to existing worktree (non-owning mount!)
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_existing_1".into(),
                seq: 2,
                kind: "workspace_create".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({
                    "repo_path": repo.display().to_string(),
                    "isolation_mode": "existing",
                    "existing_worktree_path": ext_wt.display().to_string(),
                    "branch": "stale-placeholder",
                    "provider": "pi"
                })),
                ts: Utc::now(),
            })
            .await;
        let ready = out_rx.recv().await.unwrap();
        assert_eq!(ready.kind, "workspace_ready");
        let ctrl = ready.control.unwrap();
        assert_eq!(
            ctrl["worktree_path"].as_str().unwrap(),
            ext_canon.display().to_string()
        );
        assert_eq!(
            ctrl["branch"].as_str().unwrap(),
            "feat/reuse-me",
            "Runner must report real checked-out branch from existing worktree HEAD"
        );
        assert_eq!(ctrl["created_worktree"], false);

        // 3. Archive MUST NOT delete the existing worktree folder on disk!
        engine
            .handle_envelope(PilotRelayEnvelopeDto {
                pilot_workspace_id: "pws_existing_1".into(),
                seq: 3,
                kind: "workspace_archive".into(),
                ciphertext_b64: None,
                nonce_b64: None,
                sender_device_id: None,
                control: Some(json!({ "teardown_worktree": false })),
                ts: Utc::now(),
            })
            .await;
        assert!(
            ext_wt.exists(),
            "Archiving a workspace attached to an existing worktree MUST NEVER remove the directory on disk"
        );
    }
}
