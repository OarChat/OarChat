//! Reusable OarChat Pilot Runner service loop & in-process Desktop embedded handle.
//!
//! Shared identically between:
//! - Standalone `oarchat-runner` CLI / OS daemon (LaunchAgent, systemd, Windows service)
//! - OarChat Desktop built-in zero-friction embedded runner (automatically paired on install)

use crate::config::RunnerConfig;
use crate::crypto::RunnerE2eeIdentity;
use crate::daemon::{DaemonPaths, PidLockGuard};
use crate::harness::detect_installed_harnesses_with_config;
use crate::mcp::write_runner_mcp_config;
use crate::runtime::RuntimeEngine;
use crate::transport::{run_uds_fast_path, run_ws_relay_loop, send_heartbeat};
use anyhow::{Context, Result};
use oarchat_protocol::PilotRelayEnvelopeDto;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{broadcast, mpsc, watch};
use tracing::{info, warn};

/// Runs the full `oarchat-runner` daemon loop until `shutdown_rx` receives `true` (or `cfg.once` completes).
///
/// Pass `mcp_runner_bin = Some(path)` only when `path` is a real `oarchat-runner` executable
/// capable of serving `oarchat-runner mcp-server` over stdio (never a GUI executable).
pub async fn run_runner_service(
    cfg: RunnerConfig,
    mut shutdown_rx: watch::Receiver<bool>,
    mcp_runner_bin: Option<PathBuf>,
) -> Result<()> {
    let paths = DaemonPaths::from_config_dir(cfg.config_dir.clone());
    let _pid_guard = if cfg.once {
        None
    } else {
        Some(PidLockGuard::acquire(
            paths.pid_file.clone(),
            cfg.uds_path.clone(),
        )?)
    };

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .user_agent(format!("oarchat-runner/{}", env!("CARGO_PKG_VERSION")))
        .build()?;

    let harnesses = detect_installed_harnesses_with_config(Some(&paths.config_dir)).await;
    let e2ee = Arc::new(RunnerE2eeIdentity::load_or_create(&paths.key_file)?);
    let runner_x25519_pub = e2ee.pubkey_b64();

    info!(
        host = %cfg.host_name,
        config_dir = %paths.config_dir.display(),
        available_harnesses = harnesses.iter().filter(|h| h.available).count(),
        "oarchat-runner service started"
    );

    let mcp_config_path = mcp_runner_bin.and_then(|exe| {
        write_runner_mcp_config(&paths.config_dir, &exe, cfg.uds_path.as_deref()).ok()
    });

    let (outbound_tx, _) = broadcast::channel::<PilotRelayEnvelopeDto>(256);
    let (inbound_tx, mut inbound_rx) = mpsc::unbounded_channel::<PilotRelayEnvelopeDto>();
    let runtime = RuntimeEngine::with_persistence(
        cfg.worktree_root.clone(),
        e2ee,
        Some(paths.state_file.clone()),
        mcp_config_path,
        outbound_tx.clone(),
    );

    let uds_str = cfg.uds_path.as_ref().map(|p| p.display().to_string());
    let initial_active = runtime.active_workspace_count().await;
    match send_heartbeat(
        &client,
        &cfg.heartbeat_endpoint,
        &cfg.token,
        harnesses.clone(),
        initial_active,
        uds_str.clone(),
        Some(runner_x25519_pub.clone()),
    )
    .await
    {
        Ok(resp) => info!(host_id = %resp.host_id, "initial pilot runner heartbeat acknowledged"),
        Err(err) => {
            if cfg.once {
                return Err(err);
            }
            warn!("initial heartbeat failed (will retry): {err:#}");
        }
    }

    if cfg.once {
        return Ok(());
    }

    // Spawn outbound WebSocket relay task
    let ws_handle = tokio::spawn(run_ws_relay_loop(
        cfg.ws_endpoint.clone(),
        cfg.token.clone(),
        outbound_tx.clone(),
        inbound_tx.clone(),
        shutdown_rx.clone(),
    ));

    // Spawn local UDS fast-path listener (full-duplex pub/sub <0.5ms)
    let uds_handle = cfg.uds_path.clone().map(|uds_path| {
        let out_tx = outbound_tx.clone();
        let tx = inbound_tx.clone();
        let rx = shutdown_rx.clone();
        tokio::spawn(async move {
            if let Err(err) = run_uds_fast_path(&uds_path, out_tx, tx, rx).await {
                warn!("UDS fast-path listener exited with error: {err:#}");
            }
        })
    });

    // Spawn periodic heartbeat loop reporting live active_workspaces count + persistent X25519 pubkey
    let hb_endpoint = cfg.heartbeat_endpoint.clone();
    let hb_token = cfg.token.clone();
    let hb_interval = cfg.interval_secs.max(5);
    let hb_runtime = Arc::clone(&runtime);
    let hb_config_dir = paths.config_dir.clone();
    let mut hb_shutdown = shutdown_rx.clone();
    let hb_handle = tokio::spawn(async move {
        let mut ticker = tokio::time::interval(Duration::from_secs(hb_interval));
        ticker.tick().await;
        loop {
            tokio::select! {
                _ = hb_shutdown.changed() => break,
                _ = ticker.tick() => {
                    let latest = detect_installed_harnesses_with_config(Some(&hb_config_dir)).await;
                    let active = hb_runtime.active_workspace_count().await;
                    if let Err(err) = send_heartbeat(
                        &client,
                        &hb_endpoint,
                        &hb_token,
                        latest,
                        active,
                        uds_str.clone(),
                        Some(runner_x25519_pub.clone()),
                    ).await {
                        warn!("periodic heartbeat failed: {err:#}");
                    }
                }
            }
        }
    });

    // Dispatch inbound envelopes into RuntimeEngine (real worktrees, harnesses, Ed25519 gate, terminal)
    let disp_runtime = Arc::clone(&runtime);
    let dispatcher = tokio::spawn(async move {
        while let Some(env) = inbound_rx.recv().await {
            let eng = Arc::clone(&disp_runtime);
            tokio::spawn(async move {
                eng.handle_envelope(env).await;
            });
        }
    });

    while !*shutdown_rx.borrow() {
        if shutdown_rx.changed().await.is_err() {
            break;
        }
    }

    let _ = ws_handle.await;
    let _ = hb_handle.await;
    if let Some(h) = uds_handle {
        let _ = h.await;
    }
    dispatcher.abort();
    runtime.shutdown_all().await;

    Ok(())
}

/// Handle to an in-process embedded `oarchat-runner` running on a dedicated background Tokio runtime.
pub struct EmbeddedRunnerHandle {
    pub workspace_key: String,
    pub host_id: String,
    pub host_name: String,
    pub config_dir: PathBuf,
    pub uds_path: Option<PathBuf>,
    shutdown_tx: watch::Sender<bool>,
    running: Arc<AtomicBool>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl EmbeddedRunnerHandle {
    pub fn start(
        workspace_key: String,
        host_id: String,
        cfg: RunnerConfig,
        mcp_runner_bin: Option<PathBuf>,
    ) -> Result<Self> {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let running = Arc::new(AtomicBool::new(true));
        let running_bg = Arc::clone(&running);
        let config_dir = cfg.config_dir.clone();
        let uds_path = cfg.uds_path.clone();
        let host_name = cfg.host_name.clone();

        let join = std::thread::Builder::new()
            .name("oarchat-pilot-runner".to_string())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build();
                match rt {
                    Ok(rt) => {
                        if let Err(err) =
                            rt.block_on(run_runner_service(cfg, shutdown_rx, mcp_runner_bin))
                        {
                            warn!("embedded oarchat-runner exited with error: {err:#}");
                        }
                    }
                    Err(err) => {
                        warn!("failed to build embedded oarchat-runner tokio runtime: {err:#}");
                    }
                }
                running_bg.store(false, Ordering::SeqCst);
            })
            .context("failed to spawn embedded oarchat-runner thread")?;

        Ok(Self {
            workspace_key,
            host_id,
            host_name,
            config_dir,
            uds_path,
            shutdown_tx,
            running,
            join: Mutex::new(Some(join)),
        })
    }

    pub fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn stop(&self) {
        let _ = self.shutdown_tx.send(true);
        if let Ok(mut guard) = self.join.lock()
            && let Some(handle) = guard.take()
        {
            let _ = handle.join();
        }
        self.running.store(false, Ordering::SeqCst);
    }
}

impl Drop for EmbeddedRunnerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}
