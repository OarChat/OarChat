//! Pure Rust ACP (Agent Client Protocol) adapter over JSON-RPC 2.0 NDJSON stdio.
//!
//! Aligns with Paseo's `acp-agent.ts` / `generic-acp-agent.ts`: supports any
//! ACP-compliant coding agent (`opencode acp`, `claude-agent-acp`, custom ACP binaries)
//! through `initialize`, `session/new`, `session/load`, `session/prompt`, `session/update`,
//! and `session/request_permission`.

use super::{
    HarnessAdapter, HarnessEvent, HarnessSession, HarnessSpawnOptions, apply_spawn_env_with_extra,
    enriched_developer_path, find_executable_on_path, probe_cli_version, sanitize_child_env,
};
use crate::process_guard::{configure_isolated_process_group, terminate_process_group};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use oarchat_protocol::{
    PilotHarnessCapabilityDto, PilotModelSpecDto, PilotSignedApprovalDto, PilotThinkingOptionDto,
    default_mode_specs_for_provider, default_model_specs_for_provider, format_pilot_thinking_label,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::warn;

#[derive(Debug, Clone)]
pub struct AcpAdapter {
    pub provider: String,
    pub display: String,
    pub binary: String,
    pub args: Vec<String>,
    pub env: HashMap<String, String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub supports_mcp_servers: bool,
}

impl AcpAdapter {
    pub fn opencode_default() -> Self {
        Self {
            provider: "opencode".to_string(),
            display: "OpenCode".to_string(),
            binary: "opencode".to_string(),
            args: vec!["acp".to_string()],
            env: HashMap::new(),
            models: vec!["default".to_string()],
            modes: vec!["build".to_string(), "plan".to_string()],
            supports_mcp_servers: true,
        }
    }

    pub fn custom(binary: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            provider: "acp".to_string(),
            display: "Generic ACP".to_string(),
            binary: binary.into(),
            args,
            env: HashMap::new(),
            models: vec!["default".to_string()],
            modes: vec!["default".to_string(), "plan".to_string()],
            supports_mcp_servers: true,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AcpPendingPermission {
    pub rpc_id: Value,
    pub allow_once_id: String,
    pub allow_always_id: String,
    pub reject_id: Option<String>,
}

pub struct AcpSession {
    stdin: Arc<Mutex<ChildStdin>>,
    next_id: AtomicI64,
    session_id: Arc<Mutex<String>>,
    pending_perm_rpc_ids: Arc<Mutex<HashMap<String, AcpPendingPermission>>>,
    pending_rpc_waiters: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>,
    pending_prompt_ids: Arc<Mutex<HashMap<i64, Instant>>>,
    child_pid: Option<u32>,
}

impl AcpSession {
    async fn send_json(&self, value: &Value) -> Result<()> {
        let mut line = serde_json::to_string(value)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    fn alloc_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    async fn call_rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.alloc_id();
        let (tx, rx) = oneshot::channel();
        self.pending_rpc_waiters.lock().await.insert(id, tx);
        if let Err(err) = self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            }))
            .await
        {
            self.pending_rpc_waiters.lock().await.remove(&id);
            return Err(err);
        }
        let resp = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| anyhow!("ACP JSON-RPC '{method}' timed out after 10s"))?
            .map_err(|_| anyhow!("ACP JSON-RPC '{method}' closed before responding"))?;
        if let Some(err_obj) = resp.get("error") {
            bail!("ACP JSON-RPC '{method}' returned error: {err_obj}");
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// Parses one incoming NDJSON line from an ACP agent stdout into `HarnessEvent`s.
pub fn parse_acp_stdout_line(
    line: &str,
    default_cwd: &str,
) -> Option<(Option<(String, AcpPendingPermission)>, HarnessEvent)> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let method = val.get("method").and_then(Value::as_str)?;
    let params = val.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "session/update" => {
            let update = params.get("update").unwrap_or(&params);
            let kind = update
                .get("sessionUpdate")
                .or_else(|| update.get("type"))
                .and_then(Value::as_str)
                .unwrap_or("");
            match kind {
                "agent_message_chunk" | "assistant_delta" => {
                    let text = update
                        .get("content")
                        .and_then(|c| c.get("text"))
                        .or_else(|| update.get("text"))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    if text.is_empty() {
                        None
                    } else {
                        Some((None, HarnessEvent::AssistantDelta { text }))
                    }
                }
                "tool_call" | "tool_call_update" => {
                    let tool_name = update
                        .get("title")
                        .or_else(|| update.get("toolName"))
                        .and_then(Value::as_str)
                        .unwrap_or("Tool")
                        .to_string();
                    let command = update
                        .get("rawInput")
                        .and_then(|r| r.get("command").or_else(|| r.get("path")))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    let status = update
                        .get("status")
                        .and_then(Value::as_str)
                        .unwrap_or("running")
                        .to_string();
                    Some((
                        None,
                        HarnessEvent::ToolTrace {
                            tool_name,
                            command,
                            status,
                            duration_ms: None,
                        },
                    ))
                }
                _ => None,
            }
        }
        "session/request_permission" => {
            let rpc_id = val.get("id").cloned().unwrap_or(json!(0));
            let perm_id = format!("acp_perm_{}", uuid::Uuid::new_v4().simple());
            let tool_name = params
                .get("toolCall")
                .and_then(|t| t.get("title"))
                .and_then(Value::as_str)
                .unwrap_or("Shell")
                .to_string();
            let command = params
                .get("toolCall")
                .and_then(|t| t.get("rawInput"))
                .and_then(|r| r.get("command").or_else(|| r.get("path")))
                .and_then(Value::as_str)
                .unwrap_or("tool execution")
                .to_string();
            let mut allow_once_id = "allow_once".to_string();
            let mut allow_always_id = "allow_always".to_string();
            let mut reject_id: Option<String> = None;
            if let Some(opts) = params.get("options").and_then(Value::as_array) {
                for opt in opts {
                    let oid = opt.get("optionId").and_then(Value::as_str).unwrap_or("");
                    let kind = opt.get("kind").and_then(Value::as_str).unwrap_or("");
                    if oid.is_empty() {
                        continue;
                    }
                    match kind {
                        "allow_once" => allow_once_id = oid.to_string(),
                        "allow_always" => allow_always_id = oid.to_string(),
                        "reject_once" | "reject_always" if reject_id.is_none() => {
                            reject_id = Some(oid.to_string());
                        }
                        _ => {}
                    }
                }
            }
            let meta = AcpPendingPermission {
                rpc_id,
                allow_once_id,
                allow_always_id,
                reject_id,
            };
            Some((
                Some((perm_id.clone(), meta)),
                HarnessEvent::PermissionRequest {
                    permission_id: perm_id,
                    tool_name,
                    command,
                    cwd: default_cwd.to_string(),
                },
            ))
        }
        _ => None,
    }
}

#[async_trait]
impl HarnessSession for AcpSession {
    async fn send_prompt(&self, prompt: &str) -> Result<()> {
        let sid = self.session_id.lock().await.clone();
        let req_id = self.alloc_id();
        self.pending_prompt_ids
            .lock()
            .await
            .insert(req_id, Instant::now());
        let req = json!({
            "jsonrpc": "2.0",
            "id": req_id,
            "method": "session/prompt",
            "params": {
                "sessionId": sid,
                "prompt": [{ "type": "text", "text": prompt }],
            }
        });
        if let Err(err) = self.send_json(&req).await {
            self.pending_prompt_ids.lock().await.remove(&req_id);
            return Err(err);
        }
        Ok(())
    }

    async fn resolve_permission(
        &self,
        permission_id: &str,
        decision: &str,
        _signed: Option<&PilotSignedApprovalDto>,
    ) -> Result<()> {
        let perm = self
            .pending_perm_rpc_ids
            .lock()
            .await
            .remove(permission_id)
            .ok_or_else(|| anyhow!("unknown ACP permission_id: {permission_id}"))?;
        let outcome = if decision == "deny" {
            if let Some(ref rej) = perm.reject_id {
                json!({ "outcome": "selected", "optionId": rej })
            } else {
                json!({ "outcome": "cancelled" })
            }
        } else {
            let oid = if decision == "allow_session" {
                perm.allow_always_id
            } else {
                perm.allow_once_id
            };
            json!({ "outcome": "selected", "optionId": oid })
        };
        let resp = json!({
            "jsonrpc": "2.0",
            "id": perm.rpc_id,
            "result": { "outcome": outcome }
        });
        self.send_json(&resp).await
    }

    async fn cancel_turn(&self) -> Result<()> {
        let sid = self.session_id.lock().await.clone();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "method": "session/cancel",
            "params": { "sessionId": sid }
        }))
        .await
    }

    async fn shutdown(&self) -> Result<()> {
        if let Some(pid) = self.child_pid {
            terminate_process_group(pid, 400).await;
        }
        Ok(())
    }
}

/// Parses `<id>\t<Display Name> (<Effort>)` output from `agy models` into grouped
/// Paseo-aligned `PilotModelSpecDto` entries (collapsing effort suffixes like `-low`/`-xhigh`
/// into per-model `thinking_options`).
pub fn parse_agy_models_output(stdout: &str) -> Vec<PilotModelSpecDto> {
    const EFFORT_SUFFIXES: &[(&str, &str)] = &[
        ("-xhigh", "xhigh"),
        ("-high", "high"),
        ("-medium", "medium"),
        ("-low", "low"),
        ("-max", "max"),
        ("-off", "off"),
    ];
    let effort_rank = |id: &str| -> u8 {
        match id {
            "off" => 0,
            "minimal" => 1,
            "low" => 2,
            "medium" => 3,
            "high" => 4,
            "xhigh" => 5,
            "max" => 6,
            _ => 9,
        }
    };
    let effort_desc = |id: &str| -> &'static str {
        match id {
            "off" => "No extra reasoning",
            "low" => "Faster reasoning",
            "medium" => "Balanced reasoning",
            "high" => "Deeper reasoning",
            "xhigh" | "max" => "Maximum reasoning effort",
            _ => "",
        }
    };

    let mut order: Vec<String> = Vec::new();
    let mut grouped: HashMap<String, (String, Vec<String>)> = HashMap::new();

    for line in stdout.lines() {
        let trimmed = line.trim();
        let Some((raw_id, raw_label)) = trimmed.split_once('\t') else {
            continue;
        };
        let raw_id = raw_id.trim();
        let raw_label = raw_label.trim();
        if raw_id.is_empty() || raw_label.is_empty() {
            continue;
        }

        let mut base_id = raw_id.to_string();
        let mut effort: Option<&'static str> = None;
        for &(suffix, eff_id) in EFFORT_SUFFIXES {
            if let Some(stripped) = raw_id.strip_suffix(suffix) {
                base_id = stripped.to_string();
                effort = Some(eff_id);
                break;
            }
        }

        let base_label = if effort.is_some() {
            if let Some((prefix, tail)) = raw_label.rsplit_once(" (")
                && tail.ends_with(')')
            {
                prefix.trim().to_string()
            } else {
                raw_label.to_string()
            }
        } else {
            raw_label.to_string()
        };

        if !grouped.contains_key(&base_id) {
            order.push(base_id.clone());
            grouped.insert(base_id.clone(), (base_label, Vec::new()));
        }
        if let Some(eff) = effort
            && let Some((_, effs)) = grouped.get_mut(&base_id)
            && !effs.iter().any(|e| e == eff)
        {
            effs.push(eff.to_string());
        }
    }

    order
        .into_iter()
        .enumerate()
        .filter_map(|(idx, base_id)| {
            let (label, mut effs) = grouped.remove(&base_id)?;
            effs.sort_by_key(|e| effort_rank(e));
            let default_thinking = if effs.iter().any(|e| e == "high") {
                Some("high".to_string())
            } else if effs.iter().any(|e| e == "medium") {
                Some("medium".to_string())
            } else {
                effs.first().cloned()
            };
            let thinking_options: Vec<PilotThinkingOptionDto> = effs
                .into_iter()
                .map(|eid| {
                    let is_def = default_thinking.as_deref() == Some(eid.as_str());
                    PilotThinkingOptionDto {
                        label: format_pilot_thinking_label(&eid),
                        description: effort_desc(&eid).to_string(),
                        id: eid,
                        is_default: is_def,
                    }
                })
                .collect();
            Some(PilotModelSpecDto {
                id: base_id,
                label,
                is_default: idx == 0,
                context_label: None,
                thinking_options,
                default_thinking_option_id: default_thinking,
            })
        })
        .collect()
}

/// Probes real models from `agy models` (12s cold timeout + 5-minute in-memory TTL cache so
/// periodic runner heartbeats never stall or repeatedly hit the remote model catalog).
pub async fn probe_antigravity_models(binary: &str) -> Vec<PilotModelSpecDto> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<HashMap<String, (Instant, Vec<PilotModelSpecDto>)>>,
    > = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = guard.get(binary)
        && ts.elapsed() < Duration::from_secs(300)
        && !cached.is_empty()
    {
        return cached.clone();
    }

    let Some(resolved) = find_executable_on_path(binary) else {
        return Vec::new();
    };
    let mut cmd = Command::new(resolved);
    cmd.arg("models")
        .env("AGY_CLI_DISABLE_AUTO_UPDATE", "true")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    sanitize_child_env(&mut cmd);
    let dev_path = enriched_developer_path();
    if !dev_path.is_empty() {
        cmd.env("PATH", dev_path);
    }
    let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(12), cmd.output()).await else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_agy_models_output(&stdout);
    if !parsed.is_empty()
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(binary.to_string(), (Instant::now(), parsed.clone()));
    }
    parsed
}

#[async_trait]
impl HarnessAdapter for AcpAdapter {
    fn provider_id(&self) -> &str {
        &self.provider
    }

    fn display_name(&self) -> &str {
        &self.display
    }

    fn protocol_name(&self) -> &'static str {
        "acp"
    }

    async fn probe(&self) -> PilotHarnessCapabilityDto {
        let version = probe_cli_version(&self.binary).await;
        let available = version.is_some();
        let model_specs = if available && self.provider == "antigravity" {
            let live = probe_antigravity_models(&self.binary).await;
            if live.is_empty() {
                default_model_specs_for_provider(
                    &self.provider,
                    self.models.first().map(String::as_str),
                    &self.models,
                )
            } else {
                live
            }
        } else {
            default_model_specs_for_provider(
                &self.provider,
                self.models.first().map(String::as_str),
                &self.models,
            )
        };
        let models: Vec<String> = model_specs.iter().map(|m| m.id.clone()).collect();
        let default_model = model_specs
            .iter()
            .find(|m| m.is_default)
            .or_else(|| model_specs.first())
            .map(|m| m.id.clone());
        let mode_specs = default_mode_specs_for_provider(&self.provider, &self.modes);
        PilotHarnessCapabilityDto {
            provider_id: self.provider.clone(),
            display_name: self.display.clone(),
            protocol: "acp".to_string(),
            available,
            version,
            default_model,
            models,
            modes: self.modes.clone(),
            model_specs,
            mode_specs,
        }
    }

    async fn spawn_session(
        &self,
        opts: HarnessSpawnOptions,
    ) -> Result<(
        Box<dyn HarnessSession>,
        mpsc::UnboundedReceiver<HarnessEvent>,
    )> {
        let bin = find_executable_on_path(&self.binary)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| self.binary.clone());
        let mut cmd = Command::new(&bin);
        cmd.args(&self.args);
        let agy_full_access =
            self.provider == "antigravity" && opts.mode.as_deref() == Some("full-access");
        if agy_full_access {
            cmd.arg("--dangerously-skip-permissions");
        }
        cmd.current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_spawn_env_with_extra(&mut cmd, &opts, &self.env);
        configure_isolated_process_group(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn ACP agent '{}'", self.binary))?;
        let child_pid = child.id();
        let stdin = child.stdin.take().context("ACP stdin missing")?;
        let stdout = child.stdout.take().context("ACP stdout missing")?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::unbounded_channel();
        let pending_perm_rpc_ids = Arc::new(Mutex::new(HashMap::new()));
        let pending_rpc_waiters: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let pending_prompt_ids: Arc<Mutex<HashMap<i64, Instant>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let perm_map_reader = Arc::clone(&pending_perm_rpc_ids);
        let rpc_waiters_reader = Arc::clone(&pending_rpc_waiters);
        let prompt_ids_reader = Arc::clone(&pending_prompt_ids);
        let cwd_str = opts.cwd.display().to_string();

        if let Some(err_stream) = stderr {
            let tx_err = tx.clone();
            tokio::spawn(async move {
                let mut err_lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = err_lines.next_line().await {
                    let t = line.trim();
                    if !t.is_empty() {
                        warn!(harness = "acp", stderr = %t, "ACP stderr");
                        if t.contains("Error") || t.contains("error") {
                            let _ = tx_err.send(HarnessEvent::Error {
                                message: format!("acp stderr: {t}"),
                            });
                        }
                    }
                }
            });
        }

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(val) = serde_json::from_str::<Value>(line.trim())
                    && val.get("method").is_none()
                    && let Some(resp_id) = val.get("id").and_then(Value::as_i64)
                {
                    if let Some(waiter) = rpc_waiters_reader.lock().await.remove(&resp_id) {
                        let _ = waiter.send(val);
                        continue;
                    }
                    if let Some(started_at) = prompt_ids_reader.lock().await.remove(&resp_id) {
                        if let Some(err_obj) = val.get("error") {
                            let msg = err_obj
                                .get("message")
                                .and_then(Value::as_str)
                                .map(ToString::to_string)
                                .unwrap_or_else(|| err_obj.to_string());
                            let _ = tx.send(HarnessEvent::Error { message: msg });
                        } else {
                            let _ = tx.send(HarnessEvent::TurnComplete {
                                worked_secs: started_at.elapsed().as_secs(),
                            });
                        }
                        continue;
                    }
                }
                if let Some((perm_entry, ev)) = parse_acp_stdout_line(&line, &cwd_str) {
                    if let Some((pid, perm_meta)) = perm_entry {
                        perm_map_reader.lock().await.insert(pid, perm_meta);
                    }
                    let _ = tx.send(ev);
                }
            }
            let _ = child.wait().await;
        });

        let session = AcpSession {
            stdin: Arc::new(Mutex::new(stdin)),
            next_id: AtomicI64::new(1),
            session_id: Arc::new(Mutex::new(String::new())),
            pending_perm_rpc_ids,
            pending_rpc_waiters,
            pending_prompt_ids,
            child_pid,
        };

        let _ = session
            .call_rpc(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": { "fs": { "readTextFile": true, "writeTextFile": true } }
                }),
            )
            .await?;

        let mut mcp_servers = Vec::new();
        if self.supports_mcp_servers
            && let Some(ref mcp_cfg_path) = opts.mcp_config_path
            && let Ok(raw) = std::fs::read_to_string(mcp_cfg_path)
            && let Ok(doc) = serde_json::from_str::<Value>(&raw)
            && let Some(srv) = doc.get("mcpServers").and_then(|m| m.get("oarchat-pilot"))
            && let Some(command) = srv.get("command").and_then(Value::as_str)
        {
            let args = srv
                .get("args")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_else(|| vec![json!("mcp-server")]);
            mcp_servers.push(json!({
                "name": "oarchat-pilot",
                "command": command,
                "args": args,
                "env": []
            }));
        }

        let real_sid =
            if let Some(existing_sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
                let res = session
                    .call_rpc(
                        "session/load",
                        json!({
                            "sessionId": existing_sid,
                            "cwd": opts.cwd.display().to_string(),
                            "mcpServers": mcp_servers,
                        }),
                    )
                    .await
                    .unwrap_or_else(|_| json!({ "sessionId": existing_sid }));
                res.get("sessionId")
                    .or_else(|| res.get("session_id"))
                    .and_then(Value::as_str)
                    .unwrap_or(existing_sid)
                    .to_string()
            } else {
                let res = session
                    .call_rpc(
                        "session/new",
                        json!({
                            "cwd": opts.cwd.display().to_string(),
                            "mcpServers": mcp_servers,
                        }),
                    )
                    .await?;
                res.get("sessionId")
                    .or_else(|| res.get("session_id"))
                    .or_else(|| res.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("ACP session/new response missing sessionId: {res}"))?
                    .to_string()
            };
        *session.session_id.lock().await = real_sid.clone();

        if let Some(mode) = opts.mode.as_deref().filter(|m| !m.is_empty())
            && !agy_full_access
        {
            let _ = session
                .call_rpc(
                    "session/set_mode",
                    json!({
                        "sessionId": real_sid,
                        "modeId": mode,
                    }),
                )
                .await;
        }
        if let Some(model) = opts
            .model
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "default")
        {
            let resolved_model = if self.provider == "antigravity"
                && let Some(eff) = opts
                    .thinking_option_id
                    .as_deref()
                    .filter(|t| !t.is_empty() && *t != "off")
                && !model.ends_with(&format!("-{eff}"))
                && !model.contains("orchestrator")
            {
                format!("{model}-{eff}")
            } else {
                model.to_string()
            };
            let _ = session
                .call_rpc(
                    "session/set_model",
                    json!({
                        "sessionId": real_sid,
                        "modelId": resolved_model,
                    }),
                )
                .await;
        }
        if let Some(thinking) = opts.thinking_option_id.as_deref().filter(|t| !t.is_empty()) {
            let _ = session
                .call_rpc(
                    "session/set_config_option",
                    json!({
                        "sessionId": real_sid,
                        "configId": "reasoning_effort",
                        "value": thinking,
                    }),
                )
                .await;
        }

        Ok((Box::new(session), rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_acp_message_chunk_tool_and_permission() {
        let msg_line = r#"{"jsonrpc":"2.0","method":"session/update","params":{"update":{"sessionUpdate":"agent_message_chunk","content":{"text":"Checking diff..."}}}}"#;
        let (_, ev) = parse_acp_stdout_line(msg_line, "/repo").unwrap();
        assert_eq!(
            ev,
            HarnessEvent::AssistantDelta {
                text: "Checking diff...".into()
            }
        );

        let perm_line = r#"{"jsonrpc":"2.0","id":7,"method":"session/request_permission","params":{"toolCall":{"title":"Shell","rawInput":{"command":"cargo test"}},"options":[{"optionId":"allow-once-custom","kind":"allow_once"},{"optionId":"reject-once-custom","kind":"reject_once"}]}}"#;
        let (perm_meta, perm_ev) = parse_acp_stdout_line(perm_line, "/repo").unwrap();
        let meta = perm_meta.unwrap().1;
        assert_eq!(meta.rpc_id, json!(7));
        assert_eq!(meta.allow_once_id, "allow-once-custom");
        assert_eq!(meta.reject_id.as_deref(), Some("reject-once-custom"));
        match perm_ev {
            HarnessEvent::PermissionRequest {
                tool_name,
                command,
                cwd,
                ..
            } => {
                assert_eq!(tool_name, "Shell");
                assert_eq!(command, "cargo test");
                assert_eq!(cwd, "/repo");
            }
            other => panic!("unexpected event: {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn acp_handshake_captures_real_server_session_id() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let mock_bin = tmp.path().join("mock-acp");
        let log_file = tmp.path().join("acp_rpc.log");
        let script = format!(
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               printf '%s\\n' \"$line\" >> '{}'\n\
               case \"$line\" in\n\
                 *'\"method\":\"initialize\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"protocolVersion\":1}}}}\\n' ;;\n\
                 *'\"method\":\"session/new\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"sessionId\":\"acp_real_sid_42\"}}}}\\n' ;;\n\
                 *'\"method\":\"session/prompt\"'*) printf '{{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{{\"update\":{{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{{\"text\":\"ACP_HANDSHAKE_OK\"}}}}}}}}\\n{{\"jsonrpc\":\"2.0\",\"id\":3,\"result\":{{\"stopReason\":\"end_turn\"}}}}\\n' ;;\n\
               esac\n\
             done\n",
            log_file.display()
        );
        std::fs::write(&mock_bin, script).unwrap();
        std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let adapter = AcpAdapter::custom(mock_bin.display().to_string(), vec![]);
        let (session, mut rx) = adapter
            .spawn_session(HarnessSpawnOptions {
                cwd: tmp.path().to_path_buf(),
                model: None,
                thinking_option_id: None,
                mode: None,
                session_id: None,
                mcp_config_path: None,
                shared_cargo_target_dir: None,
            })
            .await
            .unwrap();

        session.send_prompt("run check").await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            ev,
            HarnessEvent::AssistantDelta {
                text: "ACP_HANDSHAKE_OK".into()
            }
        );
        let done_ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(
            matches!(done_ev, HarnessEvent::TurnComplete { .. }),
            "ACP prompt JSON-RPC completion must emit TurnComplete, got: {done_ev:?}"
        );
        session.shutdown().await.unwrap();

        let wire = std::fs::read_to_string(&log_file).unwrap();
        assert!(
            wire.contains("\"sessionId\":\"acp_real_sid_42\""),
            "session/prompt must send the real server-returned sessionId, got: {wire}"
        );
    }

    #[tokio::test]
    async fn live_smoke_test_against_installed_antigravity_acp_if_present() {
        let adapter = crate::harness::resolve_harness_adapter("antigravity", None);
        let cap = adapter.probe().await;
        if !cap.available {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (session, _rx) = adapter
            .spawn_session(HarnessSpawnOptions {
                cwd: tmp.path().to_path_buf(),
                model: Some("gemini-4-neon".to_string()),
                thinking_option_id: Some("xhigh".to_string()),
                mode: Some("full-access".to_string()),
                session_id: None,
                mcp_config_path: None,
                shared_cargo_target_dir: None,
            })
            .await
            .expect("real agy acp initialize + session/new + full-access + set_model handshake must succeed");
        session.shutdown().await.unwrap();
    }

    #[test]
    fn parses_real_agy_models_output_into_grouped_models_with_thinking() {
        let sample = "\
Fetching available models...\n\
gemini-4-neon-high\tGemini Neon (High)\n\
gemini-4-neon-xhigh\tGemini Neon (XHigh)\n\
gemini-4-neon-medium\tGemini Neon (Medium)\n\
gemini-4-neon-low\tGemini Neon (Low)\n\
gemini-pro-orchestrator-neon\tOrchestrator (Neon)\n\
claude-opus-5-5-medium\tClaude Opus 5.5 (Medium)\n\
claude-opus-5-5-high\tClaude Opus 5.5 (High)\n";
        let specs = parse_agy_models_output(sample);
        assert_eq!(specs.len(), 3);
        assert_eq!(specs[0].id, "gemini-4-neon");
        assert_eq!(specs[0].label, "Gemini Neon");
        assert!(specs[0].is_default);
        let eff_ids: Vec<&str> = specs[0]
            .thinking_options
            .iter()
            .map(|o| o.id.as_str())
            .collect();
        assert_eq!(eff_ids, vec!["low", "medium", "high", "xhigh"]);
        assert_eq!(specs[0].thinking_options[3].label, "Extra");
        assert_eq!(specs[0].default_thinking_option_id.as_deref(), Some("high"));

        assert_eq!(specs[1].id, "gemini-pro-orchestrator-neon");
        assert_eq!(specs[1].label, "Orchestrator (Neon)");
        assert!(specs[1].thinking_options.is_empty());

        assert_eq!(specs[2].id, "claude-opus-5-5");
        assert_eq!(specs[2].label, "Claude Opus 5.5");
        assert_eq!(specs[2].thinking_options.len(), 2);
    }
}
