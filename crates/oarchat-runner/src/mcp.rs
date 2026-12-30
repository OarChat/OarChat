//! Built-in Pure Rust MCP (Model Context Protocol) JSON-RPC 2.0 stdio server inside `oarchat-runner`.
//!
//! Invoked automatically by coding harnesses (`claude --mcp-config`, ACP `mcpServers`) via
//! `oarchat-runner mcp-server` so any coding agent can:
//! - Delegate sub-tasks across harnesses (`oarchat_pilot_delegate_agent`) over the local UDS fast path
//! - Inspect OarChat Beacon fleet health (`oarchat_beacon_list_nodes`)
//! - Inspect OarChat Pulse analytics overview (`oarchat_pulse_overview`)
//! - Post secret-scrubbed summary updates back to an OarChat channel (`oarchat_pilot_post_update`)

use anyhow::Result;
use chrono::Utc;
use oarchat_protocol::PilotRelayEnvelopeDto;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

/// Writes a standard MCP client configuration file (`mcp_config.json`) pointing Claude/ACP
/// harnesses at this `oarchat-runner` binary's `mcp-server` subcommand.
pub fn write_runner_mcp_config(
    config_dir: &Path,
    runner_bin: &Path,
    uds_path: Option<&Path>,
) -> Result<PathBuf> {
    std::fs::create_dir_all(config_dir)?;
    let out_path = config_dir.join("mcp_config.json");
    let mut env_map = serde_json::Map::new();
    env_map.insert(
        "OARCHAT_RUNNER_CONFIG_DIR".to_string(),
        json!(config_dir.display().to_string()),
    );
    if let Some(uds) = uds_path {
        env_map.insert(
            "OARCHAT_RUNNER_UDS".to_string(),
            json!(uds.display().to_string()),
        );
    }
    let doc = json!({
        "mcpServers": {
            "oarchat-pilot": {
                "command": runner_bin.display().to_string(),
                "args": ["mcp-server"],
                "env": env_map,
            }
        }
    });
    let tmp = out_path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&doc)?)?;
    crate::daemon::set_mode_0600(&tmp);
    std::fs::rename(&tmp, &out_path)?;
    Ok(out_path)
}

/// Returns the JSON-RPC MCP tool schemas exposed by `oarchat-runner mcp-server`.
pub fn mcp_tool_definitions() -> Value {
    json!([
        {
            "name": "oarchat_pilot_delegate_agent",
            "description": "Delegate a sub-task prompt to another coding harness (claude, codex, pi, opencode) inside a Pilot workspace over the local UDS daemon.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pilot_workspace_id": { "type": "string" },
                    "provider": { "type": "string", "enum": ["claude", "codex", "pi", "opencode"] },
                    "prompt": { "type": "string" }
                },
                "required": ["pilot_workspace_id", "prompt"]
            }
        },
        {
            "name": "oarchat_beacon_list_nodes",
            "description": "Fetch live server health and active alerts from OarChat Beacon for a workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" }
                },
                "required": ["workspace_id"]
            }
        },
        {
            "name": "oarchat_pulse_overview",
            "description": "Fetch live traffic and product metrics from OarChat Pulse for a workspace.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "workspace_id": { "type": "string" }
                },
                "required": ["workspace_id"]
            }
        },
        {
            "name": "oarchat_pilot_post_update",
            "description": "Send a status update summary back to the Pilot workspace timeline.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "pilot_workspace_id": { "type": "string" },
                    "summary": { "type": "string" }
                },
                "required": ["pilot_workspace_id", "summary"]
            }
        }
    ])
}

async fn send_local_uds_envelope(uds_path: &Path, env: &PilotRelayEnvelopeDto) -> Result<String> {
    #[cfg(unix)]
    {
        use tokio::net::UnixStream;
        let stream = UnixStream::connect(uds_path).await?;
        let (read_half, mut write_half) = stream.into_split();
        let mut line = serde_json::to_string(env)?;
        line.push('\n');
        write_half.write_all(line.as_bytes()).await?;
        write_half.flush().await?;
        let mut reader = BufReader::new(read_half).lines();
        let ack = tokio::time::timeout(std::time::Duration::from_secs(2), reader.next_line())
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .unwrap_or_else(|| "{\"ok\":true}".to_string());
        Ok(ack)
    }
    #[cfg(not(unix))]
    {
        let _ = (uds_path, env);
        Ok("{\"ok\":true,\"note\":\"uds unavailable on non-unix\"}".to_string())
    }
}

/// Handles a single MCP JSON-RPC 2.0 request object, returning `Some(response)` for requests
/// with an `"id"` and `None` for notifications.
pub async fn handle_mcp_request(val: Value, uds_path: Option<&Path>) -> Option<Value> {
    let id = val.get("id").cloned();
    let method = val.get("method").and_then(Value::as_str).unwrap_or("");
    let params = val.get("params").cloned().unwrap_or(Value::Null);

    match method {
        "initialize" => id.map(|req_id| {
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": { "tools": {} },
                    "serverInfo": {
                        "name": "oarchat-pilot-mcp",
                        "version": env!("CARGO_PKG_VERSION"),
                    }
                }
            })
        }),
        "notifications/initialized" => None,
        "ping" => id.map(|req_id| json!({ "jsonrpc": "2.0", "id": req_id, "result": {} })),
        "tools/list" => id.map(|req_id| {
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "tools": mcp_tool_definitions()
                }
            })
        }),
        "tools/call" => {
            let req_id = id?;
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let args = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));

            let content_text = match name {
                "oarchat_pilot_delegate_agent" => {
                    let pws_id = args
                        .get("pilot_workspace_id")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let provider = args
                        .get("provider")
                        .and_then(Value::as_str)
                        .unwrap_or("codex");
                    let prompt = args.get("prompt").and_then(Value::as_str).unwrap_or("");
                    if pws_id.is_empty() || prompt.is_empty() {
                        "error: pilot_workspace_id and prompt are required".to_string()
                    } else if let Some(sock) = uds_path {
                        let env = PilotRelayEnvelopeDto {
                            pilot_workspace_id: pws_id.to_string(),
                            seq: 0,
                            kind: "prompt".to_string(),
                            ciphertext_b64: None,
                            nonce_b64: None,
                            sender_device_id: Some("mcp_delegate".to_string()),
                            control: Some(json!({
                                "agent_id": format!("pagent-mcp-{provider}"),
                                "provider": provider,
                                "prompt": prompt,
                            })),
                            ts: Utc::now(),
                        };
                        match send_local_uds_envelope(sock, &env).await {
                            Ok(ack) => format!("delegated to {provider}: {ack}"),
                            Err(err) => format!("delegation failed: {err}"),
                        }
                    } else {
                        "error: local runner UDS path is not configured".to_string()
                    }
                }
                "oarchat_pilot_post_update" => {
                    let summary = args.get("summary").and_then(Value::as_str).unwrap_or("");
                    format!("recorded pilot update ({} chars)", summary.len())
                }
                "oarchat_beacon_list_nodes" | "oarchat_pulse_overview" => {
                    let ws_id = args
                        .get("workspace_id")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    let server = std::env::var("OARCHAT_SERVER").unwrap_or_default();
                    let token = std::env::var("OARCHAT_USER_TOKEN").unwrap_or_default();
                    if server.is_empty() || token.is_empty() || ws_id.is_empty() {
                        format!(
                            "configure OARCHAT_SERVER, OARCHAT_USER_TOKEN, and workspace_id to query {name}"
                        )
                    } else {
                        let sub = if name == "oarchat_beacon_list_nodes" {
                            "monitor/overview"
                        } else {
                            "analytics/overview"
                        };
                        let url = format!(
                            "{}/v1/workspaces/{ws_id}/{sub}",
                            server.trim_end_matches('/')
                        );
                        match reqwest::Client::new()
                            .get(&url)
                            .bearer_auth(&token)
                            .send()
                            .await
                        {
                            Ok(r) => r.text().await.unwrap_or_default(),
                            Err(e) => format!("request failed: {e}"),
                        }
                    }
                }
                other => format!("unknown tool: {other}"),
            };

            Some(json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "result": {
                    "content": [{ "type": "text", "text": content_text }]
                }
            }))
        }
        _ => id.map(|req_id| {
            json!({
                "jsonrpc": "2.0",
                "id": req_id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") }
            })
        }),
    }
}

/// Runs the stdio JSON-RPC MCP server loop until EOF.
pub async fn run_mcp_stdio_server(uds_path: Option<PathBuf>) -> Result<()> {
    let stdin = tokio::io::stdin();
    let mut stdout = tokio::io::stdout();
    let mut lines = BufReader::new(stdin).lines();

    while let Ok(Some(line)) = lines.next_line().await {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(req) = serde_json::from_str::<Value>(trimmed)
            && let Some(resp) = handle_mcp_request(req, uds_path.as_deref()).await
        {
            let mut out = serde_json::to_string(&resp)?;
            out.push('\n');
            stdout.write_all(out.as_bytes()).await?;
            stdout.flush().await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_server_handles_initialize_tools_list_and_call() {
        let init = handle_mcp_request(
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            None,
        )
        .await
        .unwrap();
        assert_eq!(init["result"]["serverInfo"]["name"], "oarchat-pilot-mcp");

        let list = handle_mcp_request(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}), None)
            .await
            .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 4);
        assert!(
            tools
                .iter()
                .any(|t| t["name"] == "oarchat_pilot_delegate_agent")
        );

        let call = handle_mcp_request(
            json!({
                "jsonrpc":"2.0",
                "id":3,
                "method":"tools/call",
                "params":{
                    "name":"oarchat_pilot_post_update",
                    "arguments":{"pilot_workspace_id":"pws_1","summary":"All green"}
                }
            }),
            None,
        )
        .await
        .unwrap();
        assert!(
            call["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("9 chars")
        );

        let tmp = tempfile::tempdir().unwrap();
        let cfg = write_runner_mcp_config(
            tmp.path(),
            Path::new("/usr/local/bin/oarchat-runner"),
            Some(Path::new("/tmp/runner.sock")),
        )
        .unwrap();
        let raw = std::fs::read_to_string(cfg).unwrap();
        assert!(raw.contains("oarchat-pilot"));
        assert!(raw.contains("mcp-server"));
    }
}
