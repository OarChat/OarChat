//! Pure Rust `pi --mode rpc` JSONL adapter.
//!
//! Aligns with Pi's official RPC mode (`pi --mode rpc --no-session` / `--session`)
//! and can be live-verified against any installed `pi` CLI binary.

use super::{
    HarnessAdapter, HarnessEvent, HarnessSession, HarnessSpawnOptions, apply_spawn_env_with_extra,
    enriched_developer_path, find_executable_on_path, probe_cli_version, sanitize_child_env,
};
use crate::process_guard::{configure_isolated_process_group, terminate_process_group};
use anyhow::{Context, Result};
use async_trait::async_trait;
use oarchat_protocol::{
    PilotHarnessCapabilityDto, PilotModelSpecDto, PilotSignedApprovalDto, PilotThinkingOptionDto,
    default_mode_specs_for_provider, default_model_specs_for_provider,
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
pub struct PiRpcAdapter {
    pub provider_id: String,
    pub display_name: String,
    pub binary: String,
    pub env: HashMap<String, String>,
    pub models: Vec<String>,
    pub modes: Vec<String>,
}

impl Default for PiRpcAdapter {
    fn default() -> Self {
        Self {
            provider_id: "pi".to_string(),
            display_name: "Pi".to_string(),
            binary: "pi".to_string(),
            env: HashMap::new(),
            models: vec!["default".to_string()],
            modes: Vec::new(),
        }
    }
}

fn title_case_model_slug(slug: &str) -> String {
    slug.split(['-', '_'])
        .filter(|s| !s.is_empty())
        .map(|part| match part.to_ascii_lowercase().as_str() {
            "deepseek" => "DeepSeek".to_string(),
            "qwen4" => "Qwen4".to_string(),
            "qwen3" => "Qwen3".to_string(),
            "gpt" => "GPT".to_string(),
            "llama" | "llamacpp" => "llama.cpp".to_string(),
            "opencode" => "OpenCode".to_string(),
            "commandcode" => "Command Code".to_string(),
            "go" => "Go".to_string(),
            "a3b" => "A3B".to_string(),
            "35b" => "35B".to_string(),
            "70b" => "70B".to_string(),
            _ => {
                let mut chs = part.chars();
                match chs.next() {
                    Some(c) => format!("{}{}", c.to_ascii_uppercase(), chs.as_str()),
                    None => String::new(),
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Parses tabular `pi --list-models` stdout (`provider  model  context  max-out  thinking  images`)
/// into Paseo-aligned `PilotModelSpecDto` entries with context labels and thinking options.
pub fn parse_pi_list_models_output(stdout: &str) -> Vec<PilotModelSpecDto> {
    let mk_opt = |id: &str, label: &str, desc: &str, is_default: bool| PilotThinkingOptionDto {
        id: id.to_string(),
        label: label.to_string(),
        description: desc.to_string(),
        is_default,
    };

    let mut out = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 5 {
            continue;
        }
        if cols[0].eq_ignore_ascii_case("provider") && cols[1].eq_ignore_ascii_case("model") {
            continue;
        }
        let prov = cols[0];
        let raw_model = cols[1];
        let context = cols[2];
        let thinking_yes =
            cols[4].eq_ignore_ascii_case("yes") || cols[4].eq_ignore_ascii_case("true");

        let full_id = format!("{prov}/{raw_model}");
        let segments: Vec<&str> = raw_model.split('/').collect();
        let label = if segments.len() >= 2 {
            let model_part = title_case_model_slug(segments.last().copied().unwrap_or(raw_model));
            let source_part = title_case_model_slug(segments[0]);
            format!("{model_part} · {source_part}")
        } else {
            title_case_model_slug(raw_model)
        };

        let (thinking_options, default_thinking) = if thinking_yes {
            (
                vec![
                    mk_opt("off", "Off", "No extra reasoning", false),
                    mk_opt("low", "Low", "Faster reasoning", false),
                    mk_opt("medium", "Medium", "Balanced reasoning", false),
                    mk_opt("high", "High", "Deeper reasoning", true),
                    mk_opt("max", "Max", "Extreme reasoning", false),
                ],
                Some("high".to_string()),
            )
        } else {
            (Vec::new(), None)
        };

        let context_label = (!context.is_empty() && context != "-").then(|| context.to_string());
        out.push(PilotModelSpecDto {
            id: full_id,
            label,
            is_default: out.is_empty(),
            context_label,
            thinking_options,
            default_thinking_option_id: default_thinking,
        });
    }
    out
}

/// Probes real models from `pi --list-models` (8s cold timeout + 5-minute TTL cache).
pub async fn probe_pi_models(binary: &str) -> Vec<PilotModelSpecDto> {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<HashMap<String, (std::time::Instant, Vec<PilotModelSpecDto>)>>,
    > = std::sync::OnceLock::new();
    let cache = CACHE.get_or_init(|| std::sync::Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock()
        && let Some((ts, cached)) = guard.get(binary)
        && ts.elapsed() < std::time::Duration::from_secs(300)
        && !cached.is_empty()
    {
        return cached.clone();
    }

    let Some(resolved) = find_executable_on_path(binary) else {
        return Vec::new();
    };
    let mut cmd = Command::new(resolved);
    cmd.arg("--list-models")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    sanitize_child_env(&mut cmd);
    let dev_path = enriched_developer_path();
    if !dev_path.is_empty() {
        cmd.env("PATH", dev_path);
    }
    let Ok(Ok(out)) = tokio::time::timeout(std::time::Duration::from_secs(8), cmd.output()).await
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = parse_pi_list_models_output(&stdout);
    if !parsed.is_empty()
        && let Ok(mut guard) = cache.lock()
    {
        guard.insert(
            binary.to_string(),
            (std::time::Instant::now(), parsed.clone()),
        );
    }
    parsed
}

pub struct PiRpcSession {
    stdin: Arc<Mutex<ChildStdin>>,
    child_pid: Option<u32>,
}

impl PiRpcSession {
    async fn send_json(&self, val: &Value) -> Result<()> {
        let mut line = serde_json::to_string(val)?;
        line.push('\n');
        let mut guard = self.stdin.lock().await;
        guard.write_all(line.as_bytes()).await?;
        guard.flush().await?;
        Ok(())
    }

    pub async fn request_state(&self) -> Result<()> {
        self.send_json(&json!({ "type": "get_state" })).await
    }
}

/// Parses one JSONL event emitted by `pi --mode rpc`.
pub fn parse_pi_rpc_line(line: &str) -> Option<HarnessEvent> {
    let val: Value = serde_json::from_str(line.trim()).ok()?;
    let ev_type = val.get("type").and_then(Value::as_str)?;
    match ev_type {
        "message_update" => {
            let delta = val
                .get("assistantMessageEvent")
                .and_then(|e| e.get("delta"))
                .or_else(|| val.get("delta"))
                .and_then(Value::as_str)?;
            (!delta.is_empty()).then_some(HarnessEvent::AssistantDelta {
                text: delta.to_string(),
            })
        }
        "tool_execution_start" => {
            let tool_name = val
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("Tool")
                .to_string();
            let command = val
                .get("args")
                .and_then(|a| a.get("command").or_else(|| a.get("path")))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            Some(HarnessEvent::ToolTrace {
                tool_name,
                command,
                status: "running".to_string(),
                duration_ms: None,
            })
        }
        "tool_execution_end" => {
            let tool_name = val
                .get("toolName")
                .and_then(Value::as_str)
                .unwrap_or("Tool")
                .to_string();
            let is_err = val.get("isError").and_then(Value::as_bool).unwrap_or(false);
            Some(HarnessEvent::ToolTrace {
                tool_name,
                command: String::new(),
                status: if is_err { "error" } else { "ok" }.to_string(),
                duration_ms: None,
            })
        }
        "agent_end" => Some(HarnessEvent::TurnComplete { worked_secs: 0 }),
        "response" => {
            let cmd = val.get("command").and_then(Value::as_str).unwrap_or("");
            let ok = val.get("success").and_then(Value::as_bool).unwrap_or(true);
            if ok {
                Some(HarnessEvent::StatusChanged {
                    status: format!("rpc:{cmd}:ok"),
                })
            } else {
                Some(HarnessEvent::Error {
                    message: val
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or("pi rpc error")
                        .to_string(),
                })
            }
        }
        _ => None,
    }
}

#[async_trait]
impl HarnessSession for PiRpcSession {
    async fn send_prompt(&self, prompt: &str) -> Result<()> {
        self.send_json(&json!({
            "type": "prompt",
            "message": prompt
        }))
        .await
    }

    async fn resolve_permission(
        &self,
        _permission_id: &str,
        _decision: &str,
        _signed: Option<&PilotSignedApprovalDto>,
    ) -> Result<()> {
        Ok(())
    }

    async fn cancel_turn(&self) -> Result<()> {
        self.send_json(&json!({ "type": "abort" })).await
    }

    async fn shutdown(&self) -> Result<()> {
        if let Some(pid) = self.child_pid {
            terminate_process_group(pid, 300).await;
        }
        Ok(())
    }
}

#[async_trait]
impl HarnessAdapter for PiRpcAdapter {
    fn provider_id(&self) -> &str {
        &self.provider_id
    }

    fn display_name(&self) -> &str {
        &self.display_name
    }

    fn protocol_name(&self) -> &'static str {
        "rpc"
    }

    async fn probe(&self) -> PilotHarnessCapabilityDto {
        let version = probe_cli_version(&self.binary).await;
        let available = version.is_some();
        let model_specs = if available {
            let live = probe_pi_models(&self.binary).await;
            if live.is_empty() {
                default_model_specs_for_provider(
                    &self.provider_id,
                    self.models.first().map(String::as_str),
                    &self.models,
                )
            } else {
                live
            }
        } else {
            default_model_specs_for_provider(
                &self.provider_id,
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
        let mode_specs = default_mode_specs_for_provider(&self.provider_id, &self.modes);
        PilotHarnessCapabilityDto {
            provider_id: self.provider_id.clone(),
            display_name: self.display_name.clone(),
            protocol: "rpc".to_string(),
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
        cmd.args(["--mode", "rpc", "--no-session"]);
        if let Some(model) = opts
            .model
            .as_deref()
            .filter(|m| !m.is_empty() && *m != "default")
        {
            cmd.args(["--model", model]);
        }
        let thinking = opts
            .thinking_option_id
            .as_deref()
            .filter(|m| !m.is_empty())
            .or_else(|| opts.mode.as_deref().filter(|m| !m.is_empty()));
        if let Some(level) = thinking
            && matches!(
                level,
                "off" | "minimal" | "low" | "medium" | "high" | "xhigh" | "max"
            )
        {
            cmd.args(["--thinking", level]);
        }
        cmd.current_dir(&opts.cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        apply_spawn_env_with_extra(&mut cmd, &opts, &self.env);
        configure_isolated_process_group(&mut cmd);

        let mut child = cmd
            .spawn()
            .with_context(|| format!("failed to spawn Pi RPC '{}'", self.binary))?;
        let child_pid = child.id();
        let stdin = child.stdin.take().context("pi stdin missing")?;
        let stdout = child.stdout.take().context("pi stdout missing")?;
        let stderr = child.stderr.take();

        let (tx, rx) = mpsc::unbounded_channel();
        if let Some(err_stream) = stderr {
            tokio::spawn(async move {
                let mut err_lines = BufReader::new(err_stream).lines();
                while let Ok(Some(line)) = err_lines.next_line().await {
                    let t = line.trim();
                    if !t.is_empty() {
                        warn!(harness = "pi", stderr = %t, "pi stderr");
                    }
                }
            });
        }
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(ev) = parse_pi_rpc_line(&line) {
                    let _ = tx.send(ev);
                }
            }
            let _ = child.wait().await;
        });

        Ok((
            Box::new(PiRpcSession {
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
    fn parses_pi_rpc_jsonl_events() {
        let delta =
            r#"{"type":"message_update","assistantMessageEvent":{"delta":"Running checks"}}"#;
        assert_eq!(
            parse_pi_rpc_line(delta),
            Some(HarnessEvent::AssistantDelta {
                text: "Running checks".into()
            })
        );
        let tool =
            r#"{"type":"tool_execution_start","toolName":"bash","args":{"command":"cargo check"}}"#;
        assert_eq!(
            parse_pi_rpc_line(tool),
            Some(HarnessEvent::ToolTrace {
                tool_name: "bash".into(),
                command: "cargo check".into(),
                status: "running".into(),
                duration_ms: None
            })
        );
    }

    #[tokio::test]
    async fn live_smoke_test_against_installed_pi_rpc_if_present() {
        let adapter = PiRpcAdapter::default();
        let cap = adapter.probe().await;
        if !cap.available {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (session, mut rx) = adapter
            .spawn_session(HarnessSpawnOptions {
                cwd: tmp.path().to_path_buf(),
                model: None,
                thinking_option_id: Some("low".to_string()),
                mode: None,
                session_id: None,
                mcp_config_path: None,
                shared_cargo_target_dir: None,
            })
            .await
            .unwrap();

        // Issue a zero-LLM-cost RPC `get_state` query by downcasting or invoking `cancel_turn`
        // (`abort` always yields a `response` JSONL line immediately without calling any external API).
        session.cancel_turn().await.unwrap();
        let received = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
            .await
            .expect("pi rpc did not respond within 5s");
        assert!(
            matches!(
                received,
                Some(HarnessEvent::StatusChanged { .. }) | Some(HarnessEvent::Error { .. })
            ),
            "expected RPC response event from live pi binary, got {received:?}"
        );
        session.shutdown().await.unwrap();
    }

    #[test]
    fn parses_real_pi_list_models_table() {
        let sample = "\
provider  model                                     context  max-out  thinking  images\n\
magpie    commandcode/deepseek/deepseek-v4.1-flash  1M       384K     yes       yes\n\
magpie    llamacpp/qwen4-35b-a3b-uncensored         524.3K   65.5K    yes       yes\n\
magpie    opencode-go/deepseek/deepseek-v4.1-flash  1M       384K     yes       yes\n";
        let specs = parse_pi_list_models_output(sample);
        assert_eq!(specs.len(), 3);
        assert_eq!(
            specs[0].id,
            "magpie/commandcode/deepseek/deepseek-v4.1-flash"
        );
        assert_eq!(specs[0].context_label.as_deref(), Some("1M"));
        assert!(specs[0].is_default);
        assert_eq!(specs[0].thinking_options.len(), 5);
        assert_eq!(specs[1].context_label.as_deref(), Some("524.3K"));
        assert!(specs[2].label.contains("DeepSeek"));
    }
}
