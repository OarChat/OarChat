use crate::daemon::{DaemonActionConfig, DaemonPaths, DaemonSubcommand};
use anyhow::{Context, Result, bail};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnerConfig {
    pub config_dir: PathBuf,
    pub server_base: String,
    pub heartbeat_endpoint: String,
    pub ws_endpoint: String,
    pub token: String,
    pub host_name: String,
    pub worktree_root: PathBuf,
    pub uds_path: Option<PathBuf>,
    pub interval_secs: u64,
    pub once: bool,
    pub probe_only: bool,
    pub warn_cli_token: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ParseOutcome {
    Help,
    Run(RunnerConfig),
    Daemon(DaemonActionConfig),
    McpServer { uds_path: Option<PathBuf> },
}

#[derive(Default)]
pub struct RawConfigInput {
    pub args: Vec<String>,
    pub env_config_dir: Option<String>,
    pub env_server: Option<String>,
    pub env_token: Option<String>,
    pub env_token_file: Option<String>,
    pub env_host_name: Option<String>,
    pub env_worktree_root: Option<String>,
    pub env_uds_path: Option<String>,
    pub env_interval: Option<String>,
    pub env_allow_insecure_http: Option<String>,
}

fn env_truthy(val: Option<&str>) -> bool {
    val.map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false)
}

fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let bare = host
        .strip_prefix('[')
        .and_then(|s| s.strip_suffix(']'))
        .unwrap_or(host);
    bare.parse::<std::net::IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

pub fn validate_server_url(raw: &str, allow_insecure_http: bool) -> Result<reqwest::Url> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--server / OARCHAT_SERVER is required");
    }
    let url =
        reqwest::Url::parse(trimmed).with_context(|| format!("invalid --server URL: {trimmed}"))?;
    if url.cannot_be_a_base() {
        bail!("--server URL must be an absolute HTTP(S) URL");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("--server URL must not contain userinfo");
    }
    if url.query().is_some() || url.fragment().is_some() {
        bail!("--server URL must not contain query parameters or fragments");
    }
    let host = url.host_str().context("--server URL must include a host")?;
    match url.scheme() {
        "https" => {}
        "http" => {
            if !is_loopback_host(host) && !allow_insecure_http {
                bail!(
                    "refusing insecure http:// for non-loopback host '{host}'; use https:// or pass --allow-insecure-http"
                );
            }
        }
        other => bail!("unsupported --server URL scheme '{other}'; expected https"),
    }
    Ok(url)
}

pub fn build_endpoints(
    raw_server: &str,
    allow_insecure_http: bool,
) -> Result<(String, String, String)> {
    let url = validate_server_url(raw_server, allow_insecure_http)?;
    let base = url.as_str().trim_end_matches('/').to_string();
    let heartbeat = format!("{base}/v1/pilot/runner/heartbeat");
    let ws_base = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        bail!("unexpected URL scheme");
    };
    let ws = format!("{ws_base}/v1/pilot/ws/runner");
    Ok((base, heartbeat, ws))
}

fn validate_token_value(raw: &str, source: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{source} is empty");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("{source} must not contain control characters");
    }
    Ok(trimmed.to_string())
}

fn read_token_file(path: &PathBuf) -> Result<String> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read token file {}", path.display()))?;
    validate_token_value(&raw, &format!("token file {}", path.display()))
}

fn default_host_name() -> String {
    std::env::var("HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "oarchat-runner-host".to_string())
}

fn default_worktree_root() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".oarchat").join("worktrees")
    } else {
        std::env::temp_dir().join("oarchat-worktrees")
    }
}

fn parse_daemon_subcommand(input: RawConfigInput) -> Result<ParseOutcome> {
    let mut args = input.args.into_iter();
    let _daemon_kw = args.next();
    let Some(action) = args.next() else {
        return Ok(ParseOutcome::Help);
    };
    if matches!(action.as_str(), "-h" | "--help" | "help") {
        return Ok(ParseOutcome::Help);
    }

    let mut config_dir = input
        .env_config_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| DaemonPaths::default_user().config_dir);
    let mut server = input.env_server.filter(|s| !s.trim().is_empty());
    let mut token = input.env_token.filter(|s| !s.trim().is_empty());
    let mut token_file = input
        .env_token_file
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut host_name = input.env_host_name.filter(|s| !s.trim().is_empty());
    let mut worktree_root = input
        .env_worktree_root
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut uds_path = input
        .env_uds_path
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut interval_secs = input
        .env_interval
        .as_deref()
        .and_then(|s| s.trim().parse::<u64>().ok());
    let mut allow_insecure_http = env_truthy(input.env_allow_insecure_http.as_deref());
    let mut json_flag = false;
    let mut log_lines = 80usize;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "--config-dir" => {
                config_dir = PathBuf::from(args.next().context("missing value for --config-dir")?);
            }
            "--server" => server = Some(args.next().context("missing value for --server")?),
            "--token" => token = Some(args.next().context("missing value for --token")?),
            "--token-file" => {
                token_file = Some(PathBuf::from(
                    args.next().context("missing value for --token-file")?,
                ));
            }
            "--host-name" => {
                host_name = Some(args.next().context("missing value for --host-name")?);
            }
            "--worktree-root" => {
                worktree_root = Some(PathBuf::from(
                    args.next().context("missing value for --worktree-root")?,
                ));
            }
            "--uds-path" => {
                uds_path = Some(PathBuf::from(
                    args.next().context("missing value for --uds-path")?,
                ));
            }
            "--interval" => {
                let raw = args.next().context("missing value for --interval")?;
                interval_secs = Some(raw.parse().context("--interval must be an integer")?);
            }
            "--allow-insecure-http" => allow_insecure_http = true,
            "--json" => json_flag = true,
            "--lines" | "-n" => {
                let raw = args.next().context("missing value for --lines")?;
                log_lines = raw.parse().context("--lines must be an integer")?;
            }
            other => bail!("unknown daemon argument: {other}"),
        }
    }

    let subcommand = match action.as_str() {
        "install" => DaemonSubcommand::Install,
        "start" => DaemonSubcommand::Start,
        "stop" => DaemonSubcommand::Stop,
        "restart" => DaemonSubcommand::Restart,
        "status" => DaemonSubcommand::Status { json: json_flag },
        "logs" => DaemonSubcommand::Logs { lines: log_lines },
        "uninstall" => DaemonSubcommand::Uninstall,
        other => bail!(
            "unknown daemon subcommand '{other}'; expected install|start|stop|restart|status|logs|uninstall"
        ),
    };

    Ok(ParseOutcome::Daemon(DaemonActionConfig {
        subcommand,
        paths: DaemonPaths::from_config_dir(config_dir),
        server,
        token,
        token_file,
        host_name,
        worktree_root,
        uds_path,
        interval_secs,
        allow_insecure_http,
    }))
}

pub fn parse_config_from(input: RawConfigInput) -> Result<ParseOutcome> {
    if input.args.first().map(String::as_str) == Some("mcp-server") {
        let uds = input
            .env_uds_path
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                input
                    .env_config_dir
                    .filter(|s| !s.trim().is_empty())
                    .map(|d| PathBuf::from(d).join("runner.sock"))
            })
            .or_else(|| Some(DaemonPaths::default_user().uds_path));
        return Ok(ParseOutcome::McpServer { uds_path: uds });
    }
    if input.args.first().map(String::as_str) == Some("daemon") {
        return parse_daemon_subcommand(input);
    }

    let mut config_dir = input
        .env_config_dir
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| DaemonPaths::default_user().config_dir);
    let mut server = input.env_server.unwrap_or_default();
    let env_token = input.env_token.unwrap_or_default();
    let env_token_file = input.env_token_file.unwrap_or_default();
    let mut host_name = input
        .env_host_name
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(default_host_name);
    let mut worktree_root = input
        .env_worktree_root
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_worktree_root);
    let mut uds_path = input
        .env_uds_path
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from);
    let mut interval_secs = input
        .env_interval
        .as_deref()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(15);
    let mut allow_insecure_http = env_truthy(input.env_allow_insecure_http.as_deref());
    let mut once = false;
    let mut probe_only = false;

    let mut cli_token: Option<String> = None;
    let mut cli_token_file: Option<PathBuf> = None;

    let mut args = input.args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(ParseOutcome::Help),
            "--config-dir" => {
                config_dir = PathBuf::from(args.next().context("missing value for --config-dir")?);
            }
            "--server" => server = args.next().context("missing value for --server")?,
            "--token" => cli_token = Some(args.next().context("missing value for --token")?),
            "--token-file" => {
                cli_token_file = Some(PathBuf::from(
                    args.next().context("missing value for --token-file")?,
                ));
            }
            "--host-name" => host_name = args.next().context("missing value for --host-name")?,
            "--worktree-root" => {
                worktree_root =
                    PathBuf::from(args.next().context("missing value for --worktree-root")?);
            }
            "--uds-path" => {
                uds_path = Some(PathBuf::from(
                    args.next().context("missing value for --uds-path")?,
                ));
            }
            "--interval" => {
                let raw = args.next().context("missing value for --interval")?;
                interval_secs = raw.parse().context("--interval must be an integer")?;
            }
            "--allow-insecure-http" => allow_insecure_http = true,
            "--once" => once = true,
            "--probe" => probe_only = true,
            other => bail!("unknown argument: {other}"),
        }
    }

    interval_secs = interval_secs.clamp(5, 300);

    if probe_only {
        return Ok(ParseOutcome::Run(RunnerConfig {
            config_dir,
            server_base: String::new(),
            heartbeat_endpoint: String::new(),
            ws_endpoint: String::new(),
            token: String::new(),
            host_name,
            worktree_root,
            uds_path,
            interval_secs,
            once: true,
            probe_only: true,
            warn_cli_token: false,
        }));
    }

    let (server_base, heartbeat_endpoint, ws_endpoint) =
        build_endpoints(&server, allow_insecure_http)?;

    let (token, warn_cli_token) = if let Some(path) = cli_token_file {
        (read_token_file(&path)?, false)
    } else if !env_token_file.trim().is_empty() {
        (
            read_token_file(&PathBuf::from(env_token_file.trim()))?,
            false,
        )
    } else if !env_token.trim().is_empty() {
        (
            validate_token_value(&env_token, "OARCHAT_RUNNER_TOKEN")?,
            false,
        )
    } else if let Some(tok) = cli_token {
        (validate_token_value(&tok, "--token")?, true)
    } else {
        bail!(
            "runner token required via --token-file, OARCHAT_RUNNER_TOKEN_FILE, OARCHAT_RUNNER_TOKEN, or --token"
        );
    };

    let uds_path = uds_path.or_else(|| Some(config_dir.join("runner.sock")));

    Ok(ParseOutcome::Run(RunnerConfig {
        config_dir,
        server_base,
        heartbeat_endpoint,
        ws_endpoint,
        token,
        host_name,
        worktree_root,
        uds_path,
        interval_secs,
        once,
        probe_only: false,
        warn_cli_token,
    }))
}

pub fn usage_text() -> &'static str {
    "oarchat-runner — Pure Rust multi-harness daemon for OarChat Pilot\n\
     \n\
     USAGE:\n\
       oarchat-runner daemon <install|start|stop|restart|status|logs|uninstall> [OPTIONS]\n\
       oarchat-runner --server <URL> --token-file <PATH> [OPTIONS]\n\
       oarchat-runner --probe\n\
     \n\
     DAEMON SUBCOMMANDS:\n\
       daemon install           Install & start OS user daemon (macOS LaunchAgent / Linux systemd --user / detached)\n\
       daemon start             Start the background daemon using saved ~/.oarchat/runner.env\n\
       daemon stop              Gracefully stop the running daemon (SIGTERM)\n\
       daemon restart           Restart the background daemon\n\
       daemon status [--json]   Inspect daemon PID, UDS reachability, and service manager state\n\
       daemon logs [-n N]       Print recent lines from ~/.oarchat/runner.log\n\
       daemon uninstall         Stop and remove OS LaunchAgent/systemd service (preserves worktrees)\n\
     \n\
     OPTIONS:\n\
       --config-dir <DIR>       State/config directory (default ~/.oarchat)\n\
       --server <URL>           OarChat server base URL (https:// or loopback http://)\n\
       --token-file <PATH>      File containing ocp_live_* runner token (recommended)\n\
       --token <TOKEN>          Runner token (prefer --token-file or OARCHAT_RUNNER_TOKEN)\n\
       --host-name <NAME>       Display label for this workstation/devbox\n\
       --worktree-root <DIR>    Root directory for CoW Git worktrees\n\
       --uds-path <PATH>        Local Unix Domain Socket path for <0.5ms Desktop IPC (default ~/.oarchat/runner.sock)\n\
       --interval <SECS>        Heartbeat interval in seconds (5..=300, default 15)\n\
       --allow-insecure-http    Allow non-loopback http:// for local development\n\
       --once                   Send one heartbeat and exit\n\
       --probe                  Detect installed coding harnesses (Claude/Codex/Pi/ACP) and print JSON\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_non_loopback_http_without_opt_in() {
        let err = validate_server_url("http://pilot.example.com", false).unwrap_err();
        assert!(err.to_string().contains("refusing insecure http://"));
        assert!(validate_server_url("http://127.0.0.1:8080", false).is_ok());
        assert!(validate_server_url("https://pilot.example.com", false).is_ok());
    }

    #[test]
    fn builds_ws_and_heartbeat_endpoints() {
        let (base, hb, ws) = build_endpoints("https://chat.example.com/", false).unwrap();
        assert_eq!(base, "https://chat.example.com");
        assert_eq!(hb, "https://chat.example.com/v1/pilot/runner/heartbeat");
        assert_eq!(ws, "wss://chat.example.com/v1/pilot/ws/runner");
    }

    #[test]
    fn probe_mode_does_not_require_server_or_token() {
        let out = parse_config_from(RawConfigInput {
            args: vec!["--probe".to_string()],
            ..Default::default()
        })
        .unwrap();
        match out {
            ParseOutcome::Run(cfg) => assert!(cfg.probe_only),
            ParseOutcome::Help | ParseOutcome::Daemon(_) | ParseOutcome::McpServer { .. } => {
                panic!("expected Run")
            }
        }
    }

    #[test]
    fn parses_daemon_subcommands() {
        let out = parse_config_from(RawConfigInput {
            args: vec![
                "daemon".into(),
                "status".into(),
                "--json".into(),
                "--config-dir".into(),
                "/tmp/pilot-test".into(),
            ],
            ..Default::default()
        })
        .unwrap();
        match out {
            ParseOutcome::Daemon(d) => {
                assert_eq!(d.subcommand, DaemonSubcommand::Status { json: true });
                assert_eq!(d.paths.config_dir, PathBuf::from("/tmp/pilot-test"));
            }
            _ => panic!("expected Daemon outcome"),
        }
    }
}
