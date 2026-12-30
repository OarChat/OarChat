//! Pure Rust Codex `app-server` stdio JSON-RPC adapter.
//!
//! Directly incorporates the two critical production lessons from Paseo's
//! `providers/codex/app-server-startup.ts` and `app-server-transport.ts`:
//! 1. Per-`CODEX_HOME` serialized startup mutex (`CodexStartupCoordinator`) so concurrent
//!    sessions never corrupt SQLite/auth state on launch.
//! 2. 128 MiB bounded stdout line decoder (`MAX_CODEX_LINE_BYTES`) so huge diff/file
//!    JSON-RPC payloads neither drop silently nor OOM the runner.

use super::{
    HarnessAdapter, HarnessEvent, HarnessSession, HarnessSpawnOptions, apply_spawn_env_with_extra,
    find_executable_on_path, probe_cli_version,
};
use crate::process_guard::{configure_isolated_process_group, terminate_process_group};
use anyhow::{Context, Result, anyhow, bail};
use async_trait::async_trait;
use oarchat_protocol::{
    PilotHarnessCapabilityDto, PilotSignedApprovalDto, default_mode_specs_for_provider,
    default_model_specs_for_provider,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, mpsc, oneshot};
use tracing::warn;

/// 128 MiB line cap matching Paseo's `app-server-transport.ts`.
pub const MAX_CODEX_LINE_BYTES: usize = 128 * 1024 * 1024;

/// Serializes `codex app-server` startup per `CODEX_HOME` directory.
#[derive(Default)]
pub struct CodexStartupCoordinator {
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl CodexStartupCoordinator {
    pub fn global() -> &'static Self {
        static INSTANCE: OnceLock<CodexStartupCoordinator> = OnceLock::new();
        INSTANCE.get_or_init(CodexStartupCoordinator::default)
    }

    pub async fn lock_for_home(&self, codex_home: &str) -> Arc<Mutex<()>> {
        let mut map = self.locks.lock().await;
        map.entry(codex_home.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(())))
            .clone()
    }
}

/// Reads a single `\n`-terminated line up to `max_bytes`, returning an error if exceeded.
pub async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> Result<Option<String>> {
    let mut buf = Vec::new();
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() {
                return Ok(None);
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if let Some(pos) = available.iter().position(|&b| b == b'\n') {
            if buf.len() + pos > max_bytes {
                bail!("Codex app-server line exceeded limit of {max_bytes} bytes");
            }
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            if buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(Some(String::from_utf8_lossy(&buf).into_owned()));
        }
        if buf.len() + available.len() > max_bytes {
            bail!("Codex app-server line exceeded limit of {max_bytes} bytes");
        }
        buf.extend_from_slice(available);
        let len = available.len();
        reader.consume(len);
    }
}

#[derive(Debug, Clone)]
pub struct CodexAppServerAdapter {
    pub provider_id: String,
    pub display_name: String,
    pub binary: String,
    pub env: HashMap<String, String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
}

impl Default for CodexAppServerAdapter {
    fn default() -> Self {
        Self {
            provider_id: "codex".to_string(),
            display_name: "Codex".to_string(),
            binary: "codex".to_string(),
            env: HashMap::new(),
            models: vec![
                "gpt-5.4".to_string(),
                "o3".to_string(),
                "gpt-5.3-codex".to_string(),
            ],
            modes: vec![
                "plan".to_string(),
                "auto".to_string(),
                "default".to_string(),
                "full-access".to_string(),
            ],
        }
    }
}

pub struct CodexAppServerSession {
    stdin: Arc<Mutex<ChildStdin>>,
    next_id: AtomicI64,
    thread_id: Arc<Mutex<String>>,
    pending_perm_rpc_ids: Arc<Mutex<HashMap<String, Value>>>,
    pending_rpc_waiters: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>>,
    child_pid: Option<u32>,
}

impl CodexAppServerSession {
    async fn send_json(&self, val: &Value) -> Result<()> {
        let mut line = serde_json::to_string(val)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    fn alloc_id(&self) -> i64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    /// Sends a JSON-RPC 2.0 request and awaits its matching response object (bounded 10s).
    async fn call_rpc(&self, method: &str, params: Value) -> Result<Value> {
        let id = self.alloc_id();
        let (tx, rx) = oneshot::channel();
        self.pending_rpc_waiters.lock().await.insert(id, tx);
        let send_res = self
            .send_json(&json!({
                "jsonrpc": "2.0",
                "id": id,
                "method": method,
                "params": params,
            }))
            .await;
        if let Err(err) = send_res {
            self.pending_rpc_waiters.lock().await.remove(&id);
            return Err(err);
        }
        let resp = tokio::time::timeout(Duration::from_secs(10), rx)
            .await
            .map_err(|_| anyhow!("Codex JSON-RPC '{method}' timed out after 10s"))?
            .map_err(|_| anyhow!("Codex JSON-RPC '{method}' closed before responding"))?;
        if let Some(err_obj) = resp.get("error") {
            bail!("Codex JSON-RPC '{method}' returned error: {err_obj}");
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

/// Parses one JSON-RPC notification or server request emitted by `codex app-server`.
pub fn parse_codex_app_server_line(
    line: &str,
    default_cwd: &str,
) -> Option<(Option<(String, Value)>, HarnessEvent)> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let method = val.get("method").and_then(Value::as_str)?;
    let params = val.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "item/agentMessage/delta" => {
            let text = params
                .get("delta")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            (!text.is_empty()).then_some((None, HarnessEvent::AssistantDelta { text }))
        }
        "item/commandExecution/started" | "item/commandExecution/completed" => {
            let cmd = params
                .get("command")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let status = if method.ends_with("completed") {
                "ok"
            } else {
                "running"
            };
            Some((
                None,
                HarnessEvent::ToolTrace {
                    tool_name: "Shell".to_string(),
                    command: cmd,
                    status: status.to_string(),
                    duration_ms: params.get("durationMs").and_then(Value::as_u64),
                },
            ))
        }
        "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
            let rpc_id = val.get("id").cloned().unwrap_or(json!(0));
            let perm_id = format!("codex_perm_{}", uuid::Uuid::new_v4().simple());
            let tool_name = if method.contains("fileChange") {
                "FileEdit"
            } else {
                "Shell"
            };
            let command = params
                .get("command")
                .or_else(|| params.get("reason"))
                .and_then(Value::as_str)
                .unwrap_or("command execution")
                .to_string();
            let cwd = params
                .get("cwd")
                .and_then(Value::as_str)
                .unwrap_or(default_cwd)
                .to_string();
            Some((
                Some((perm_id.clone(), rpc_id)),
                HarnessEvent::PermissionRequest {
                    permission_id: perm_id,
                    tool_name: tool_name.to_string(),
                    command,
                    cwd,
                },
            ))
        }
        "turn/completed" => {
            let secs = params
                .get("durationMs")
                .and_then(Value::as_u64)
                .map(|ms| ms / 1000)
                .unwrap_or(0);
            Some((None, HarnessEvent::TurnComplete { worked_secs: secs }))
        }
        _ => None,
    }
}

#[async_trait]
impl HarnessSession for CodexAppServerSession {
    async fn send_prompt(&self, prompt: &str) -> Result<()> {
        let tid = self.thread_id.lock().await.clone();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": self.alloc_id(),
            "method": "turn/start",
            "params": {
                "threadId": tid,
                "input": [{ "type": "text", "text": prompt }]
            }
        }))
        .await
    }

    async fn resolve_permission(
        &self,
        permission_id: &str,
        decision: &str,
        _signed: Option<&PilotSignedApprovalDto>,
    ) -> Result<()> {
        let rpc_id = self
            .pending_perm_rpc_ids
            .lock()
            .await
            .remove(permission_id)
            .ok_or_else(|| anyhow!("unknown Codex permission_id: {permission_id}"))?;
        let codex_decision = match decision {
            "allow_session" => "acceptForSession",
            "deny" => "decline",
            _ => "accept",
        };
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": rpc_id,
            "result": { "decision": codex_decision }
        }))
        .await
    }

    async fn cancel_turn(&self) -> Result<()> {
        let tid = self.thread_id.lock().await.clone();
        self.send_json(&json!({
            "jsonrpc": "2.0",
            "id": self.alloc_id(),
            "method": "turn/interrupt",
            "params": { "threadId": tid }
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

#[async_trait]
impl HarnessAdapter for CodexAppServerAdapter {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn protocol_name(&self) -> &'static str {
        "app_server"
    }

    async fn probe(&self) -> PilotHarnessCapabilityDto {
        let version = probe_cli_version(&self.binary).await;
        let model_specs = default_model_specs_for_provider(
            &self.provider_id,
            self.models.first().map(String::as_str),
            &self.models,
        );
        let mode_specs = default_mode_specs_for_provider(&self.provider_id, &self.modes);
        PilotHarnessCapabilityDto {
            provider_id: self.provider_id.clone(),
            display_name: self.display_name.clone(),
            protocol: "app_server".to_string(),
            available: version.is_some(),
            version,
            default_model: self.models.first().cloned(),
            models: self.models.clone(),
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
        let codex_home = self
            .env
            .get("CODEX_HOME")
            .cloned()
            .or_else(|| std::env::var("CODEX_HOME").ok())
            .unwrap_or_else(|| "default".to_string());
        let startup_lock = CodexStartupCoordinator::global()
            .lock_for_home(&codex_home)
            .await;
        let _startup_guard = startup_lock.lock().await;

        let bin = find_executable_on_path(&self.binary)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| self.binary.clone());
        let mut cmd = Command::new(&bin);
        cmd.args(["app-server", "--listen", "stdio://"])
            .current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_spawn_env_with_extra(&mut cmd, &opts, &self.env);
        configure_isolated_process_group(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn Codex app-server '{}'", self.binary))?;
        let child_pid = child.id();
        let stdin = child.stdin.take().context("codex stdin missing")?;
        let stdout = child.stdout.take().context("codex stdout missing")?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::unbounded_channel();
        let pending_perm_rpc_ids = Arc::new(Mutex::new(HashMap::new()));
        let pending_rpc_waiters: Arc<Mutex<HashMap<i64, oneshot::Sender<Value>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let perm_map_reader = Arc::clone(&pending_perm_rpc_ids);
        let rpc_waiters_reader = Arc::clone(&pending_rpc_waiters);
        let cwd_str = opts.cwd.display().to_string();

        if let Some(err_stream) = stderr {
            let tx_err = tx.clone();
            tokio::spawn(async move {
                let mut err_lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = err_lines.next_line().await {
                    let t = line.trim();
                    if !t.is_empty() {
                        warn!(harness = "codex", stderr = %t, "codex app-server stderr");
                        if t.contains("Error") || t.contains("error") {
                            let _ = tx_err.send(HarnessEvent::Error {
                                message: format!("codex stderr: {t}"),
                            });
                        }
                    }
                }
            });
        }

        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            while let Ok(Some(line)) = read_bounded_line(&mut reader, MAX_CODEX_LINE_BYTES).await {
                if let Ok(val) = serde_json::from_str::<Value>(line.trim())
                    && val.get("method").is_none()
                    && let Some(resp_id) = val.get("id").and_then(Value::as_i64)
                    && let Some(waiter) = rpc_waiters_reader.lock().await.remove(&resp_id)
                {
                    let _ = waiter.send(val);
                    continue;
                }
                if let Some((perm_meta, ev)) = parse_codex_app_server_line(&line, &cwd_str) {
                    if let Some((pid, rpc_id)) = perm_meta {
                        perm_map_reader.lock().await.insert(pid, rpc_id);
                    }
                    let _ = tx.send(ev);
                }
            }
            let _ = child.wait().await;
        });

        let session = CodexAppServerSession {
            stdin: Arc::new(Mutex::new(stdin)),
            next_id: AtomicI64::new(1),
            thread_id: Arc::new(Mutex::new(String::new())),
            pending_perm_rpc_ids,
            pending_rpc_waiters,
            child_pid,
        };

        // 1. JSON-RPC `initialize` request + await response
        let _ = session
            .call_rpc(
                "initialize",
                json!({
                    "clientInfo": { "name": "oarchat-runner", "version": env!("CARGO_PKG_VERSION") }
                }),
            )
            .await?;

        // 2. JSON-RPC `initialized` notification (required by Codex app-server protocol)
        session
            .send_json(&json!({
                "jsonrpc": "2.0",
                "method": "initialized",
                "params": {}
            }))
            .await?;

        // 3. `thread/resume` (for imported session) or `thread/start` + capture real server threadId
        let real_thread_id =
            if let Some(existing_tid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
                let res = session
                    .call_rpc("thread/resume", json!({ "threadId": existing_tid }))
                    .await
                    .unwrap_or_else(|_| json!({ "thread": { "id": existing_tid } }));
                res.get("thread")
                    .and_then(|t| t.get("id"))
                    .or_else(|| res.get("threadId"))
                    .and_then(Value::as_str)
                    .unwrap_or(existing_tid)
                    .to_string()
            } else {
                let (approval_policy, sandbox) = match opts.mode.as_deref() {
                    Some("full-access") => ("never", "danger-full-access"),
                    Some("auto") => ("on-request", "workspace-write"),
                    Some("plan") => ("untrusted", "read-only"),
                    _ => ("on-request", "workspace-write"),
                };
                let mut start_params = json!({
                    "cwd": opts.cwd.display().to_string(),
                    "model": opts.model.unwrap_or_else(|| "gpt-5.4".to_string()),
                    "approvalPolicy": approval_policy,
                    "sandbox": sandbox,
                });
                if let Some(effort) = opts
                    .thinking_option_id
                    .as_deref()
                    .filter(|t| !t.is_empty() && *t != "off")
                    && let Some(obj) = start_params.as_object_mut()
                {
                    obj.insert("reasoningEffort".to_string(), json!(effort));
                }
                let res = session.call_rpc("thread/start", start_params).await?;
                res.get("thread")
                    .and_then(|t| t.get("id"))
                    .or_else(|| res.get("threadId"))
                    .or_else(|| res.get("id"))
                    .and_then(Value::as_str)
                    .ok_or_else(|| anyhow!("Codex thread/start response missing thread id: {res}"))?
                    .to_string()
            };
        *session.thread_id.lock().await = real_thread_id;

        Ok((Box::new(session), rx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn bounded_line_reader_enforces_cap_and_reads_valid_lines() {
        let mut cursor = std::io::Cursor::new(b"{\"ok\":1}\n{\"ok\":2}\n".to_vec());
        let l1 = read_bounded_line(&mut cursor, 64).await.unwrap().unwrap();
        let l2 = read_bounded_line(&mut cursor, 64).await.unwrap().unwrap();
        let eof = read_bounded_line(&mut cursor, 64).await.unwrap();
        assert_eq!(l1, "{\"ok\":1}");
        assert_eq!(l2, "{\"ok\":2}");
        assert!(eof.is_none());

        let mut huge = std::io::Cursor::new(vec![b'a'; 128]);
        let err = read_bounded_line(&mut huge, 64).await.unwrap_err();
        assert!(err.to_string().contains("exceeded limit"));
    }

    #[test]
    fn parses_codex_app_server_delta_tool_and_approval() {
        let delta = r#"{"jsonrpc":"2.0","method":"item/agentMessage/delta","params":{"delta":"Patching reconnect epoch"}}"#;
        let (_, ev) = parse_codex_app_server_line(delta, "/repo").unwrap();
        assert_eq!(
            ev,
            HarnessEvent::AssistantDelta {
                text: "Patching reconnect epoch".into()
            }
        );

        let approval = r#"{"jsonrpc":"2.0","id":"rpc-5","method":"item/commandExecution/requestApproval","params":{"command":"git push","cwd":"/repo/wt"}}"#;
        let (meta, ev2) = parse_codex_app_server_line(approval, "/repo").unwrap();
        assert_eq!(meta.unwrap().1, json!("rpc-5"));
        assert!(matches!(
            ev2,
            HarnessEvent::PermissionRequest { tool_name, command, cwd, .. }
            if tool_name == "Shell" && command == "git push" && cwd == "/repo/wt"
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn codex_handshake_captures_real_server_thread_id_and_sends_initialized() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let mock_bin = tmp.path().join("mock-codex");
        let log_file = tmp.path().join("codex_rpc.log");
        let script = format!(
            "#!/bin/sh\n\
             while IFS= read -r line; do\n\
               printf '%s\\n' \"$line\" >> '{}'\n\
               case \"$line\" in\n\
                 *'\"method\":\"initialize\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"capabilities\":{{}}}}}}\\n' ;;\n\
                 *'\"method\":\"thread/start\"'*) printf '{{\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{{\"thread\":{{\"id\":\"thr_server_real_999\"}}}}}}\\n' ;;\n\
                 *'\"method\":\"turn/start\"'*) printf '{{\"jsonrpc\":\"2.0\",\"method\":\"item/agentMessage/delta\",\"params\":{{\"delta\":\"CODEX_HANDSHAKE_OK\"}}}}\\n' ;;\n\
               esac\n\
             done\n",
            log_file.display()
        );
        std::fs::write(&mock_bin, script).unwrap();
        std::fs::set_permissions(&mock_bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let adapter = CodexAppServerAdapter {
            binary: mock_bin.display().to_string(),
            ..Default::default()
        };
        let (session, mut rx) = adapter
            .spawn_session(HarnessSpawnOptions {
                cwd: tmp.path().to_path_buf(),
                model: Some("gpt-5.4".into()),
                thinking_option_id: None,
                mode: None,
                session_id: None,
                mcp_config_path: None,
                shared_cargo_target_dir: None,
            })
            .await
            .unwrap();

        session.send_prompt("verify handshake").await.unwrap();
        let ev = tokio::time::timeout(Duration::from_secs(3), rx.recv())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            ev,
            HarnessEvent::AssistantDelta {
                text: "CODEX_HANDSHAKE_OK".into()
            }
        );
        session.shutdown().await.unwrap();

        let wire = std::fs::read_to_string(&log_file).unwrap();
        assert!(wire.contains("\"method\":\"initialized\""));
        assert!(
            wire.contains("\"threadId\":\"thr_server_real_999\""),
            "turn/start must send the real server-returned threadId, got: {wire}"
        );
    }
}
