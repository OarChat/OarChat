//! Pure Rust Claude Code adapter speaking NDJSON `stream-json` over stdio
//! with `--permission-prompt-tool stdio`, mirroring Paseo's `providers/claude/query.ts`
//! without needing Node.js or `@anthropic-ai/claude-agent-sdk`.

use super::{
    HarnessAdapter, HarnessEvent, HarnessSession, HarnessSpawnOptions, apply_spawn_env_with_extra,
    find_executable_on_path, probe_cli_version,
};
use crate::process_guard::{configure_isolated_process_group, terminate_process_group};
use anyhow::{Context, Result};
use async_trait::async_trait;
use oarchat_protocol::{
    PilotHarnessCapabilityDto, PilotSignedApprovalDto, default_mode_specs_for_provider,
    default_model_specs_for_provider,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, Command};
use tokio::sync::{Mutex, mpsc};
use tracing::warn;

#[derive(Debug, Clone)]
pub struct ClaudeStreamAdapter {
    pub provider_id: String,
    pub display_name: String,
    pub binary: String,
    pub env: HashMap<String, String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
    pub disallowed_tools: Vec<String>,
}

impl Default for ClaudeStreamAdapter {
    fn default() -> Self {
        Self {
            provider_id: "claude".to_string(),
            display_name: "Claude Code".to_string(),
            binary: "claude".to_string(),
            env: HashMap::new(),
            models: vec![
                "claude-opus-4-6".to_string(),
                "claude-sonnet-4-6".to_string(),
                "claude-haiku-4-5".to_string(),
            ],
            modes: vec![
                "plan".to_string(),
                "accept-edits".to_string(),
                "auto".to_string(),
                "default".to_string(),
            ],
            disallowed_tools: Vec::new(),
        }
    }
}

pub struct ClaudeStreamSession {
    stdin: Arc<Mutex<ChildStdin>>,
    child_pid: Option<u32>,
}

impl ClaudeStreamSession {
    async fn write_ndjson(&self, val: &Value) -> Result<()> {
        let mut line = serde_json::to_string(val)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }
}

/// Builds the exact Claude Code `control_response` payload answering a `can_use_tool` control_request.
pub fn build_claude_control_response(request_id: &str, decision: &str) -> Value {
    let behavior = if decision == "deny" { "deny" } else { "allow" };
    json!({
        "type": "control_response",
        "response": {
            "subtype": "success",
            "request_id": request_id,
            "response": {
                "behavior": behavior,
                "message": if behavior == "deny" { "Denied by OarChat Pilot operator" } else { "Approved via Ed25519 signature" }
            }
        }
    })
}

/// Parses one NDJSON line emitted by `claude --output-format stream-json --verbose`.
pub fn parse_claude_stream_line(line: &str, default_cwd: &str) -> Vec<HarnessEvent> {
    let Ok(val) = serde_json::from_str::<Value>(line.trim()) else {
        return Vec::new();
    };
    let msg_type = val.get("type").and_then(Value::as_str).unwrap_or("");
    let mut out = Vec::new();

    match msg_type {
        "control_request" => {
            let req_id = val
                .get("request_id")
                .and_then(Value::as_str)
                .unwrap_or("req_unknown")
                .to_string();
            let req = val.get("request").unwrap_or(&Value::Null);
            let subtype = req.get("subtype").and_then(Value::as_str).unwrap_or("");
            if subtype == "can_use_tool" {
                let tool_name = req
                    .get("tool_name")
                    .and_then(Value::as_str)
                    .unwrap_or("Bash")
                    .to_string();
                let input = req.get("input").unwrap_or(&Value::Null);
                let command = input
                    .get("command")
                    .or_else(|| input.get("file_path"))
                    .and_then(Value::as_str)
                    .map(ToString::to_string)
                    .unwrap_or_else(|| input.to_string());
                out.push(HarnessEvent::PermissionRequest {
                    permission_id: req_id,
                    tool_name,
                    command,
                    cwd: default_cwd.to_string(),
                });
            }
        }
        "assistant" => {
            if let Some(blocks) = val
                .get("message")
                .and_then(|m| m.get("content"))
                .and_then(Value::as_array)
            {
                for block in blocks {
                    let btype = block.get("type").and_then(Value::as_str).unwrap_or("");
                    if btype == "text" {
                        if let Some(text) = block.get("text").and_then(Value::as_str) {
                            if !text.is_empty() {
                                out.push(HarnessEvent::AssistantMessage {
                                    text: text.to_string(),
                                });
                            }
                        }
                    } else if btype == "tool_use" {
                        let tool_name = block
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("Tool")
                            .to_string();
                        let input = block.get("input").unwrap_or(&Value::Null);
                        let command = input
                            .get("command")
                            .or_else(|| input.get("file_path"))
                            .or_else(|| input.get("pattern"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        out.push(HarnessEvent::ToolTrace {
                            tool_name,
                            command,
                            status: "running".to_string(),
                            duration_ms: None,
                        });
                    }
                }
            }
        }
        "stream_event" => {
            if let Some(text) = val
                .get("event")
                .and_then(|e| e.get("delta"))
                .and_then(|d| d.get("text"))
                .and_then(Value::as_str)
            {
                if !text.is_empty() {
                    out.push(HarnessEvent::AssistantDelta {
                        text: text.to_string(),
                    });
                }
            }
        }
        "result" => {
            let duration_ms = val.get("duration_ms").and_then(Value::as_u64).unwrap_or(0);
            out.push(HarnessEvent::TurnComplete {
                worked_secs: duration_ms / 1000,
            });
        }
        _ => {}
    }

    out
}

#[async_trait]
impl HarnessSession for ClaudeStreamSession {
    async fn send_prompt(&self, prompt: &str) -> Result<()> {
        let payload = json!({
            "type": "user",
            "message": {
                "role": "user",
                "content": prompt
            }
        });
        self.write_ndjson(&payload).await
    }

    async fn resolve_permission(
        &self,
        permission_id: &str,
        decision: &str,
        _signed: Option<&PilotSignedApprovalDto>,
    ) -> Result<()> {
        let payload = build_claude_control_response(permission_id, decision);
        self.write_ndjson(&payload).await
    }

    async fn cancel_turn(&self) -> Result<()> {
        self.write_ndjson(&json!({
            "type": "control_request",
            "request_id": format!("int_{}", uuid::Uuid::new_v4().simple()),
            "request": { "subtype": "interrupt" }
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
impl HarnessAdapter for ClaudeStreamAdapter {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn protocol_name(&self) -> &'static str {
        "stream_json"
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
            protocol: "stream_json".to_string(),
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
        let bin = find_executable_on_path(&self.binary)
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| self.binary.clone());
        let mut cmd = Command::new(&bin);
        cmd.args([
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--permission-prompt-tool",
            "stdio",
        ]);
        if let Some(model) = opts.model.as_deref().filter(|m| !m.is_empty()) {
            cmd.args(["--model", model]);
        }
        if let Some(effort) = opts
            .thinking_option_id
            .as_deref()
            .filter(|t| matches!(*t, "low" | "medium" | "high" | "max"))
        {
            cmd.args(["--effort", effort]);
        }
        if let Some(mode) = opts.mode.as_deref().filter(|m| !m.is_empty()) {
            let cli_mode = match mode {
                "accept-edits" => "acceptEdits",
                "full-access" | "auto" => "bypassPermissions",
                other => other,
            };
            cmd.args(["--permission-mode", cli_mode]);
        }
        if !self.disallowed_tools.is_empty() {
            cmd.args(["--disallowedTools", &self.disallowed_tools.join(",")]);
        }
        if let Some(sid) = opts.session_id.as_deref().filter(|s| !s.is_empty()) {
            cmd.args(["--resume", sid]);
        }
        if let Some(ref mcp_cfg) = opts.mcp_config_path
            && mcp_cfg.exists()
        {
            cmd.arg("--mcp-config").arg(mcp_cfg);
        }
        cmd.current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_spawn_env_with_extra(&mut cmd, &opts, &self.env);
        configure_isolated_process_group(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn Claude CLI '{}'", self.binary))?;
        let child_pid = child.id();
        let stdin = child.stdin.take().context("claude stdin missing")?;
        let stdout = child.stdout.take().context("claude stdout missing")?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::unbounded_channel();
        let cwd_str = opts.cwd.display().to_string();

        if let Some(err_stream) = stderr {
            let tx_err = tx.clone();
            tokio::spawn(async move {
                let mut err_lines = BufReader::new(err_stream).lines();
                let mut buf = Vec::new();
                while let Ok(Some(line)) = err_lines.next_line().await {
                    let t = line.trim();
                    if !t.is_empty() {
                        warn!(harness = "claude", stderr = %t, "claude stderr");
                        if buf.len() < 8 {
                            buf.push(t.to_string());
                        }
                    }
                }
                if !buf.is_empty() {
                    let _ = tx_err.send(HarnessEvent::Error {
                        message: format!("claude stderr: {}", buf.join(" | ")),
                    });
                }
            });
        }

        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                for ev in parse_claude_stream_line(&line, &cwd_str) {
                    let _ = tx.send(ev);
                }
            }
            if let Ok(status) = child.wait().await
                && !status.success()
            {
                let _ = tx.send(HarnessEvent::Error {
                    message: format!("claude exited with status {status}"),
                });
            }
        });

        Ok((
            Box::new(ClaudeStreamSession {
                stdin: Arc::new(Mutex::new(stdin)),
                child_pid,
            }),
            rx,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_recorded_claude_stream_json_turn_with_can_use_tool() {
        let lines = [
            r#"{"type":"stream_event","event":{"delta":{"text":"Inspecting ws reconnect..."}}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash","input":{"command":"cargo test -p oarchat-server"}}]}}"#,
            r#"{"type":"control_request","request_id":"req_99","request":{"subtype":"can_use_tool","tool_name":"Bash","input":{"command":"git push -u origin fix/ws"}}}"#,
            r#"{"type":"result","duration_ms":108000}"#,
        ];

        let mut events = Vec::new();
        for line in lines {
            events.extend(parse_claude_stream_line(line, "/worktrees/oarchat"));
        }

        assert_eq!(events.len(), 4);
        assert_eq!(
            events[0],
            HarnessEvent::AssistantDelta {
                text: "Inspecting ws reconnect...".into()
            }
        );
        assert!(matches!(
            &events[1],
            HarnessEvent::ToolTrace { tool_name, .. } if tool_name == "Bash"
        ));
        assert!(matches!(
            &events[2],
            HarnessEvent::PermissionRequest { permission_id, command, .. }
            if permission_id == "req_99" && command == "git push -u origin fix/ws"
        ));
        assert_eq!(events[3], HarnessEvent::TurnComplete { worked_secs: 108 });

        let resp = build_claude_control_response("req_99", "allow");
        assert_eq!(resp["response"]["request_id"], "req_99");
        assert_eq!(resp["response"]["response"]["behavior"], "allow");
    }
}
