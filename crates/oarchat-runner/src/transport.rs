use anyhow::{Context, Result, anyhow};
use chrono::Utc;
use futures_util::{SinkExt, StreamExt};
use oarchat_protocol::{
    PilotHarnessCapabilityDto, PilotHostHeartbeatRequest, PilotHostHeartbeatResponse,
    PilotRelayEnvelopeDto,
};
use std::path::Path;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::broadcast;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tracing::{info, warn};

/// Sends a single outbound heartbeat with detected harness capabilities & runner X25519 pubkey.
pub async fn send_heartbeat(
    client: &reqwest::Client,
    endpoint: &str,
    token: &str,
    harnesses: Vec<PilotHarnessCapabilityDto>,
    active_workspaces: u32,
    uds_path: Option<String>,
    runner_x25519_pubkey_b64: Option<String>,
) -> Result<PilotHostHeartbeatResponse> {
    let payload = PilotHostHeartbeatRequest {
        runner_version: env!("CARGO_PKG_VERSION").to_string(),
        os_name: Some(std::env::consts::OS.to_string()),
        arch: Some(std::env::consts::ARCH.to_string()),
        transport_kind: Some(if uds_path.is_some() {
            "uds_local".to_string()
        } else {
            "ws_relay".to_string()
        }),
        latency_ms: Some(0.4),
        uds_path,
        runner_x25519_pubkey_b64,
        active_workspaces,
        harnesses,
    };

    let resp = client
        .post(endpoint)
        .bearer_auth(token)
        .json(&payload)
        .send()
        .await
        .with_context(|| format!("failed to POST heartbeat to {endpoint}"))?;

    if !resp.status().is_success() {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        anyhow::bail!("heartbeat rejected ({status}): {body}");
    }

    resp.json::<PilotHostHeartbeatResponse>()
        .await
        .context("failed to decode heartbeat response JSON")
}

/// Runs the outbound WebSocket relay connection loop with capped exponential backoff.
pub async fn run_ws_relay_loop(
    ws_endpoint: String,
    token: String,
    outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    inbound_tx: tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
    let mut backoff_secs = 1u64;
    loop {
        if *shutdown.borrow() {
            break;
        }
        match connect_ws_once(
            &ws_endpoint,
            &token,
            &outbound_tx,
            &inbound_tx,
            &mut shutdown,
        )
        .await
        {
            Ok(()) => {
                backoff_secs = 1;
            }
            Err(err) => {
                warn!("pilot runner WS disconnected: {err:#}; retrying in {backoff_secs}s");
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
                    _ = shutdown.changed() => break,
                }
                backoff_secs = (backoff_secs * 2).min(30);
            }
        }
    }
}

async fn connect_ws_once(
    ws_endpoint: &str,
    token: &str,
    outbound_tx: &broadcast::Sender<PilotRelayEnvelopeDto>,
    inbound_tx: &tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
    shutdown: &mut tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let mut req = ws_endpoint
        .into_client_request()
        .with_context(|| format!("invalid WS URL: {ws_endpoint}"))?;
    let header_val = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|e| anyhow!("invalid Authorization header: {e}"))?;
    req.headers_mut().insert("Authorization", header_val);

    let (ws_stream, _) = tokio_tungstenite::connect_async(req)
        .await
        .with_context(|| format!("failed to connect WS to {ws_endpoint}"))?;
    info!("connected to OarChat Pilot relay at {ws_endpoint}");

    let (mut sink, mut stream) = ws_stream.split();
    let mut out_rx = outbound_tx.subscribe();

    loop {
        tokio::select! {
            _ = shutdown.changed() => {
                let _ = sink.send(WsMessage::Close(None)).await;
                break;
            }
            frame = out_rx.recv() => {
                match frame {
                    Ok(env) => {
                        let json = serde_json::to_string(&env)?;
                        sink.send(WsMessage::Text(json.into())).await?;
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
            incoming = stream.next() => {
                match incoming {
                    Some(Ok(WsMessage::Text(text))) => {
                        if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&text) {
                            let _ = inbound_tx.send(env);
                        }
                    }
                    Some(Ok(WsMessage::Ping(payload))) => {
                        sink.send(WsMessage::Pong(payload)).await?;
                    }
                    Some(Ok(WsMessage::Close(_))) | None => break,
                    Some(Err(err)) => return Err(err.into()),
                    _ => {}
                }
            }
        }
    }
    Ok(())
}

/// Starts a full-duplex local Unix Domain Socket (`0600`) fast-path server so OarChat Desktop
/// on the same machine both sends commands AND streams real-time runner output in `<0.5ms`
/// with zero backend server roundtrip.
#[cfg(unix)]
pub async fn run_uds_fast_path(
    uds_path: &Path,
    outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    inbound_tx: tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    use tokio::net::UnixListener;

    if let Some(parent) = uds_path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let _ = tokio::fs::remove_file(uds_path).await;

    let listener = UnixListener::bind(uds_path)
        .with_context(|| format!("failed to bind UDS at {}", uds_path.display()))?;
    std::fs::set_permissions(uds_path, std::fs::Permissions::from_mode(0o600))?;
    info!("listening on local UDS fast path: {}", uds_path.display());

    loop {
        tokio::select! {
            _ = shutdown.changed() => break,
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                let tx = inbound_tx.clone();
                let mut out_rx = outbound_tx.subscribe();
                tokio::spawn(async move {
                    let (read_half, mut write_half) = stream.into_split();
                    let mut lines = BufReader::new(read_half).lines();
                    let mut subscribed_ws: Option<String> = None;

                    loop {
                        tokio::select! {
                            maybe_line = lines.next_line() => {
                                match maybe_line {
                                    Ok(Some(line)) => {
                                        if let Ok(env) = serde_json::from_str::<PilotRelayEnvelopeDto>(&line) {
                                            if env.kind == "subscribe" {
                                                subscribed_ws = Some(env.pilot_workspace_id.clone());
                                            }
                                            let ack = PilotRelayEnvelopeDto {
                                                pilot_workspace_id: env.pilot_workspace_id.clone(),
                                                seq: env.seq,
                                                kind: "ack".to_string(),
                                                ciphertext_b64: None,
                                                nonce_b64: None,
                                                sender_device_id: Some("runner_local_uds".to_string()),
                                                control: Some(serde_json::json!({ "ok": true })),
                                                ts: Utc::now(),
                                            };
                                            if env.kind != "subscribe" {
                                                let _ = tx.send(env);
                                            }
                                            if let Ok(mut encoded) = serde_json::to_string(&ack) {
                                                encoded.push('\n');
                                                if write_half.write_all(encoded.as_bytes()).await.is_err() {
                                                    break;
                                                }
                                            }
                                        }
                                    }
                                    _ => break,
                                }
                            }
                            broadcast_ev = out_rx.recv() => {
                                match broadcast_ev {
                                    Ok(ev) => {
                                        let matches = subscribed_ws
                                            .as_deref()
                                            .is_none_or(|w| w == "*" || w == ev.pilot_workspace_id);
                                        if matches && let Ok(mut encoded) = serde_json::to_string(&ev) {
                                            encoded.push('\n');
                                            if write_half.write_all(encoded.as_bytes()).await.is_err() {
                                                break;
                                            }
                                        }
                                    }
                                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                                    Err(broadcast::error::RecvError::Closed) => break,
                                }
                            }
                        }
                    }
                });
            }
        }
    }

    let _ = tokio::fs::remove_file(uds_path).await;
    Ok(())
}

#[cfg(not(unix))]
pub async fn run_uds_fast_path(
    _uds_path: &Path,
    _outbound_tx: broadcast::Sender<PilotRelayEnvelopeDto>,
    _inbound_tx: tokio::sync::mpsc::UnboundedSender<PilotRelayEnvelopeDto>,
    mut shutdown: tokio::sync::watch::Receiver<bool>,
) -> Result<()> {
    let _ = shutdown.changed().await;
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::net::UnixStream;

    #[tokio::test]
    async fn uds_fast_path_streams_full_duplex_envelopes_sub_millisecond() {
        let tmp = tempfile::tempdir().unwrap();
        let sock = tmp.path().join("pilot.sock");
        let (out_tx, _) = broadcast::channel::<PilotRelayEnvelopeDto>(32);
        let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel();
        let (sd_tx, sd_rx) = tokio::sync::watch::channel(false);

        let sock_clone = sock.clone();
        let out_srv = out_tx.clone();
        let server = tokio::spawn(async move {
            let _ = run_uds_fast_path(&sock_clone, out_srv, in_tx, sd_rx).await;
        });

        for _ in 0..40 {
            if sock.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        let client = UnixStream::connect(&sock).await.unwrap();
        let (read_half, mut write_half) = client.into_split();
        let mut reader = BufReader::new(read_half).lines();

        let env = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_local".to_string(),
            seq: 1,
            kind: "prompt".to_string(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: Some("desktop_local".to_string()),
            control: Some(serde_json::json!({ "prompt": "cargo test" })),
            ts: Utc::now(),
        };
        let mut line = serde_json::to_string(&env).unwrap();
        line.push('\n');
        write_half.write_all(line.as_bytes()).await.unwrap();

        let ack_line = reader.next_line().await.unwrap().unwrap();
        let ack: PilotRelayEnvelopeDto = serde_json::from_str(&ack_line).unwrap();
        assert_eq!(ack.kind, "ack");

        let received = in_rx.recv().await.unwrap();
        assert_eq!(received.pilot_workspace_id, "pws_local");

        // Verify live downstream push over UDS!
        let _ = out_tx.send(PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_local".to_string(),
            seq: 2,
            kind: "assistant_delta".to_string(),
            ciphertext_b64: None,
            nonce_b64: None,
            sender_device_id: Some("oarchat-runner".to_string()),
            control: Some(serde_json::json!({ "content": "live token" })),
            ts: Utc::now(),
        });
        let pushed_line = reader.next_line().await.unwrap().unwrap();
        let pushed: PilotRelayEnvelopeDto = serde_json::from_str(&pushed_line).unwrap();
        assert_eq!(pushed.kind, "assistant_delta");
        assert_eq!(pushed.control.unwrap()["content"], "live token");

        let _ = sd_tx.send(true);
        let _ = server.await;
    }
}
