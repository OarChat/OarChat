use anyhow::Result;
use oarchat_runner::config::{ParseOutcome, RawConfigInput, parse_config_from, usage_text};
use oarchat_runner::daemon::run_daemon_subcommand;
use oarchat_runner::harness::detect_installed_harnesses;
use oarchat_runner::mcp::run_mcp_stdio_server;
use oarchat_runner::service::run_runner_service;
use tokio::sync::watch;
use tracing::{info, warn};

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!("received SIGINT (Ctrl+C), shutting down oarchat-runner cleanly");
            }
            _ = async {
                if let Some(ref mut s) = sigterm {
                    s.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                info!("received SIGTERM, shutting down oarchat-runner cleanly");
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        info!("received Ctrl+C, shutting down oarchat-runner cleanly");
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "oarchat_runner=info".into()),
        )
        .init();

    let raw = RawConfigInput {
        args: std::env::args().skip(1).collect(),
        env_config_dir: std::env::var("OARCHAT_RUNNER_CONFIG_DIR").ok(),
        env_server: std::env::var("OARCHAT_SERVER").ok(),
        env_token: std::env::var("OARCHAT_RUNNER_TOKEN").ok(),
        env_token_file: std::env::var("OARCHAT_RUNNER_TOKEN_FILE").ok(),
        env_host_name: std::env::var("OARCHAT_RUNNER_HOST_NAME").ok(),
        env_worktree_root: std::env::var("OARCHAT_WORKTREE_ROOT").ok(),
        env_uds_path: std::env::var("OARCHAT_RUNNER_UDS").ok(),
        env_interval: std::env::var("OARCHAT_RUNNER_INTERVAL").ok(),
        env_allow_insecure_http: std::env::var("OARCHAT_ALLOW_INSECURE_HTTP").ok(),
    };

    let cfg = match parse_config_from(raw)? {
        ParseOutcome::Help => {
            println!("{}", usage_text());
            return Ok(());
        }
        ParseOutcome::Daemon(daemon_cfg) => {
            return run_daemon_subcommand(daemon_cfg);
        }
        ParseOutcome::McpServer { uds_path } => {
            return run_mcp_stdio_server(uds_path).await;
        }
        ParseOutcome::Run(cfg) => cfg,
    };

    if cfg.probe_only {
        let caps = detect_installed_harnesses().await;
        println!("{}", serde_json::to_string_pretty(&caps)?);
        return Ok(());
    }

    if cfg.warn_cli_token {
        warn!(
            "passing --token on argv exposes it to process listings; prefer --token-file or OARCHAT_RUNNER_TOKEN"
        );
    }

    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let signal_task = tokio::spawn(async move {
        wait_for_shutdown_signal().await;
        let _ = shutdown_tx.send(true);
    });

    let mcp_runner_bin = std::env::current_exe().ok();
    let res = run_runner_service(cfg, shutdown_rx, mcp_runner_bin).await;
    signal_task.abort();
    res
}
