//! `oarchat-agent` — Ultra-lightweight pure Rust server monitoring agent for OarChat Beacon.
//!
//! Security model:
//! - Strictly outbound HTTPS POST (`{server}/v1/monitor/ingest`) authenticated via per-node
//!   `Authorization: Bearer ocm_live_*` token. Never opens listening sockets or accepts commands.

mod collector;

use anyhow::{Context, Result, anyhow, bail};
use collector::HostCollector;
use oarchat_protocol::MonitorAgentIngestResponse;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MAX_ERROR_BODY_READ_BYTES: usize = 4096;
const MAX_ERROR_BODY_LOG_BYTES: usize = 512;

#[derive(Debug, PartialEq, Eq)]
struct Config {
    endpoint: String,
    token: String,
    interval_secs: u64,
    include_docker: bool,
    host_root: Option<PathBuf>,
    once: bool,
    print_sample: bool,
    warn_cli_token: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum ParseOutcome {
    Help,
    Run(Config),
}

#[derive(Default)]
struct RawConfigInput {
    args: Vec<String>,
    env_server: Option<String>,
    env_token: Option<String>,
    env_token_file: Option<String>,
    env_interval: Option<String>,
    env_docker: Option<String>,
    env_host_root: Option<String>,
    env_allow_insecure_http: Option<String>,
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

fn validate_server_url(raw: &str, allow_insecure_http: bool) -> Result<reqwest::Url> {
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
        bail!("--server URL must not contain userinfo (username or password)");
    }
    if url.query().is_some() {
        bail!("--server URL must not contain query parameters");
    }
    if url.fragment().is_some() {
        bail!("--server URL must not contain a fragment");
    }

    let host = url.host_str().context("--server URL must include a host")?;

    match url.scheme() {
        "https" => {}
        "http" => {
            if !is_loopback_host(host) && !allow_insecure_http {
                bail!(
                    "refusing insecure http:// for non-loopback host '{host}'; use https:// or pass --allow-insecure-http / OARCHAT_ALLOW_INSECURE_HTTP=1 for local dev"
                );
            }
        }
        scheme => bail!("unsupported --server URL scheme '{scheme}'; expected https"),
    }

    Ok(url)
}

fn build_ingest_endpoint(raw_server: &str, allow_insecure_http: bool) -> Result<String> {
    let url = validate_server_url(raw_server, allow_insecure_http)?;
    let base = url.as_str().trim_end_matches('/');
    Ok(format!("{base}/v1/monitor/ingest"))
}

fn validate_token_value(raw: &str, source: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("{source} is empty");
    }
    if trimmed.chars().any(char::is_control) {
        bail!("{source} must not contain control characters or newlines");
    }
    Ok(trimmed.to_string())
}

fn read_token_file(path: &PathBuf) -> Result<String> {
    let raw = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read token file {}", path.display()))?;
    validate_token_value(&raw, &format!("token file {}", path.display()))
}

fn parse_config_from(input: RawConfigInput) -> Result<ParseOutcome> {
    let mut server = input.env_server.unwrap_or_default();
    let env_token = input.env_token.unwrap_or_default();
    let env_token_file = input.env_token_file.unwrap_or_default();
    let mut interval_secs = input
        .env_interval
        .as_deref()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(10);
    let mut include_docker = input
        .env_docker
        .as_deref()
        .map(|v| v.trim() != "0" && !v.trim().eq_ignore_ascii_case("false"))
        .unwrap_or(true);
    let mut host_root = input
        .env_host_root
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "/")
        .map(PathBuf::from);
    let mut allow_insecure_http = env_truthy(input.env_allow_insecure_http.as_deref());
    let mut once = false;
    let mut print_sample = false;

    let mut cli_token: Option<String> = None;
    let mut cli_token_file: Option<PathBuf> = None;

    let mut args = input.args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--server" => server = args.next().context("missing value for --server")?,
            "--token" => cli_token = Some(args.next().context("missing value for --token")?),
            "--token-file" => {
                cli_token_file = Some(PathBuf::from(
                    args.next().context("missing value for --token-file")?,
                ));
            }
            "--interval" => {
                interval_secs = args
                    .next()
                    .context("missing value for --interval")?
                    .parse()
                    .context("invalid --interval integer")?;
            }
            "--host-root" => {
                let raw_root = args.next().context("missing value for --host-root")?;
                let trimmed = raw_root.trim();
                host_root = (!trimmed.is_empty() && trimmed != "/").then(|| PathBuf::from(trimmed));
            }
            "--allow-insecure-http" => allow_insecure_http = true,
            "--no-docker" => include_docker = false,
            "--once" => once = true,
            "--print-sample" => print_sample = true,
            "--help" | "-h" => return Ok(ParseOutcome::Help),
            other => bail!("unknown argument: {other}"),
        }
    }

    if cli_token.is_some() && cli_token_file.is_some() {
        bail!("cannot specify both --token and --token-file");
    }

    let warn_cli_token = cli_token.is_some();

    let (endpoint, token) = if print_sample {
        (String::new(), String::new())
    } else {
        let endpoint = build_ingest_endpoint(&server, allow_insecure_http)?;
        let token = if let Some(path) = cli_token_file {
            read_token_file(&path)?
        } else if let Some(tok) = cli_token {
            validate_token_value(&tok, "--token")?
        } else if !env_token.trim().is_empty() {
            validate_token_value(&env_token, "OARCHAT_AGENT_TOKEN")?
        } else if !env_token_file.trim().is_empty() {
            read_token_file(&PathBuf::from(env_token_file.trim()))?
        } else {
            bail!(
                "agent token is required: set OARCHAT_AGENT_TOKEN (preferred), --token-file / OARCHAT_AGENT_TOKEN_FILE, or --token"
            );
        };
        (endpoint, token)
    };

    Ok(ParseOutcome::Run(Config {
        endpoint,
        token,
        interval_secs: interval_secs.clamp(5, 300),
        include_docker,
        host_root,
        once,
        print_sample,
        warn_cli_token,
    }))
}

fn parse_config() -> Result<ParseOutcome> {
    parse_config_from(RawConfigInput {
        args: std::env::args().skip(1).collect(),
        env_server: std::env::var("OARCHAT_SERVER").ok(),
        env_token: std::env::var("OARCHAT_AGENT_TOKEN").ok(),
        env_token_file: std::env::var("OARCHAT_AGENT_TOKEN_FILE").ok(),
        env_interval: std::env::var("OARCHAT_INTERVAL").ok(),
        env_docker: std::env::var("OARCHAT_DOCKER").ok(),
        env_host_root: std::env::var("OARCHAT_HOST_ROOT").ok(),
        env_allow_insecure_http: std::env::var("OARCHAT_ALLOW_INSECURE_HTTP").ok(),
    })
}

fn resolve_effective_interval_secs(
    current_interval_secs: u64,
    ack: Option<&MonitorAgentIngestResponse>,
) -> u64 {
    match ack {
        Some(resp) if resp.next_interval_secs > 0 => {
            u64::from(resp.next_interval_secs).clamp(5, 300)
        }
        _ => current_interval_secs.clamp(5, 300),
    }
}

fn print_usage() {
    println!(
        "\
oarchat-agent {ver}
Usage: oarchat-agent --server <URL> [OPTIONS]

Authentication (OARCHAT_AGENT_TOKEN is preferred):
  OARCHAT_AGENT_TOKEN        Agent bearer token (preferred; avoids process-list exposure)
  OARCHAT_AGENT_TOKEN_FILE   Path to a file containing the agent bearer token
  --token-file <PATH>        Read bearer token from a file
  --token <ocm_live_...>     Pass bearer token on CLI (not recommended: visible in ps)

Options:
  --server <URL>             Beacon server base URL (or OARCHAT_SERVER; HTTPS required for non-loopback)
  --allow-insecure-http      Allow http:// to non-loopback hosts (or OARCHAT_ALLOW_INSECURE_HTTP=1)
  --interval <SECS>          Reporting interval in seconds, 5..=300 (or OARCHAT_INTERVAL, default: 10)
  --host-root <PATH>         Host root mount inside container (or OARCHAT_HOST_ROOT, auto-detects /host)
  --no-docker                Disable Docker container telemetry (or OARCHAT_DOCKER=0)
  --once                     Collect and send one telemetry sample, then exit
  --print-sample             Print one collected telemetry sample as JSON and exit
  -h, --help                 Show this help message",
        ver = collector::AGENT_VERSION
    );
}

fn sanitize_and_truncate_error_body(raw: &str, max_bytes: usize) -> String {
    if max_bytes == 0 {
        return String::new();
    }
    let mut out = String::with_capacity(max_bytes.min(raw.len()));
    let mut truncated = false;
    let mut last_was_space = false;

    for ch in raw.chars() {
        let mapped = match ch {
            '\n' | '\r' | '\t' => ' ',
            c if c.is_control() => continue,
            c => c,
        };
        if mapped == ' ' {
            if out.is_empty() || last_was_space {
                continue;
            }
            last_was_space = true;
        } else {
            last_was_space = false;
        }

        if out.len() + mapped.len_utf8() > max_bytes {
            truncated = true;
            break;
        }
        out.push(mapped);
    }

    while out.ends_with(' ') {
        out.pop();
    }

    if truncated && max_bytes >= 3 {
        while out.len() + 3 > max_bytes {
            out.pop();
        }
        while out.ends_with(' ') {
            out.pop();
        }
        out.push_str("...");
    }
    out
}

async fn read_bounded_error_body(mut resp: reqwest::Response) -> String {
    let mut buf = Vec::new();
    while buf.len() < MAX_ERROR_BODY_READ_BYTES {
        match resp.chunk().await {
            Ok(Some(chunk)) => {
                let remaining = MAX_ERROR_BODY_READ_BYTES - buf.len();
                let take = chunk.len().min(remaining);
                buf.extend_from_slice(&chunk[..take]);
                if chunk.len() > remaining {
                    break;
                }
            }
            Ok(None) | Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    sanitize_and_truncate_error_body(&text, MAX_ERROR_BODY_LOG_BYTES)
}

fn jitter_unit_f64() -> f64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(0);
    h.write_u64(nanos);
    ((h.finish() >> 11) as f64) / ((1u64 << 53) as f64)
}

/// Computes bounded exponential backoff with ±20% jitter for consecutive ingest failures.
/// Cap is `max(interval * 4, 300s)` and jitter stays within `[interval, cap]`.
fn compute_backoff_delay(
    interval_secs: u64,
    consecutive_failures: u32,
    jitter_unit: f64,
) -> Duration {
    if consecutive_failures == 0 {
        return Duration::from_secs(interval_secs);
    }
    let cap_secs = interval_secs.saturating_mul(4).max(300);
    let shift = consecutive_failures.min(10);
    let exp_secs = interval_secs.saturating_mul(1u64 << shift).min(cap_secs);
    let unit = if jitter_unit.is_finite() {
        jitter_unit.clamp(0.0, 1.0)
    } else {
        0.5
    };
    let jittered = (exp_secs as f64) * (0.8 + 0.4 * unit);
    let bounded = jittered.clamp(interval_secs as f64, cap_secs as f64);
    Duration::from_secs_f64(bounded)
}

struct ShutdownSignal {
    #[cfg(unix)]
    sigterm: Option<tokio::signal::unix::Signal>,
}

impl ShutdownSignal {
    fn new() -> Self {
        #[cfg(unix)]
        let sigterm = match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            Ok(s) => Some(s),
            Err(err) => {
                eprintln!("warning: failed to install SIGTERM handler: {err}");
                None
            }
        };
        Self {
            #[cfg(unix)]
            sigterm,
        }
    }

    async fn recv(&mut self) {
        #[cfg(unix)]
        {
            if let Some(sigterm) = self.sigterm.as_mut() {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {}
                    _ = sigterm.recv() => {}
                }
                return;
            }
        }
        let _ = tokio::signal::ctrl_c().await;
    }
}

async fn collect_and_send(
    client: &reqwest::Client,
    cfg: &Config,
    active_interval_secs: u64,
    collector: &mut HostCollector,
) -> Result<Option<MonitorAgentIngestResponse>> {
    let payload = collector
        .collect(cfg.include_docker, active_interval_secs as u32)
        .await;
    let resp = client
        .post(&cfg.endpoint)
        .bearer_auth(&cfg.token)
        .json(&payload)
        .send()
        .await
        .context("beacon ingest request error")?;

    if resp.status().is_success() {
        let ack = resp.json::<MonitorAgentIngestResponse>().await.ok();
        return Ok(ack);
    }

    let status = resp.status();
    let body = read_bounded_error_body(resp).await;
    Err(anyhow!("beacon ingest rejected ({status}): {body}"))
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let cfg = match parse_config()? {
        ParseOutcome::Help => {
            print_usage();
            return Ok(());
        }
        ParseOutcome::Run(cfg) => cfg,
    };

    if cfg.warn_cli_token {
        eprintln!(
            "warning: passing --token on the command line exposes the bearer token in process listings; prefer OARCHAT_AGENT_TOKEN or --token-file"
        );
    }

    let mut collector = HostCollector::with_host_root(cfg.host_root.clone());

    if cfg.print_sample {
        collector.warmup(cfg.include_docker).await;
        let sample = collector
            .collect(cfg.include_docker, cfg.interval_secs as u32)
            .await;
        println!("{}", serde_json::to_string_pretty(&sample)?);
        return Ok(());
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(10))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("oarchat-agent/{}", collector::AGENT_VERSION))
        .build()?;

    let mut shutdown = ShutdownSignal::new();
    let shutdown_fut = shutdown.recv();
    tokio::pin!(shutdown_fut);

    tokio::select! {
        biased;
        _ = &mut shutdown_fut => {
            eprintln!("oarchat-agent shutting down cleanly");
            return Ok(());
        }
        _ = collector.warmup(cfg.include_docker) => {}
    }

    let mut active_interval_secs = cfg.interval_secs;
    let mut consecutive_failures: u32 = 0;

    loop {
        let cycle_started = Instant::now();
        let outcome = tokio::select! {
            biased;
            _ = &mut shutdown_fut => {
                eprintln!("oarchat-agent shutting down cleanly");
                break;
            }
            res = collect_and_send(&client, &cfg, active_interval_secs, &mut collector) => res,
        };

        let next_delay = match outcome {
            Ok(ack) => {
                consecutive_failures = 0;
                active_interval_secs =
                    resolve_effective_interval_secs(active_interval_secs, ack.as_ref());
                if cfg.once {
                    if let Some(ack) = ack {
                        println!(
                            "ok node_id={} next_interval={}s",
                            ack.node_id, ack.next_interval_secs
                        );
                    }
                    break;
                }
                Duration::from_secs(active_interval_secs).saturating_sub(cycle_started.elapsed())
            }
            Err(err) => {
                if cfg.once {
                    return Err(err);
                }
                consecutive_failures = consecutive_failures.saturating_add(1);
                let delay = compute_backoff_delay(
                    active_interval_secs,
                    consecutive_failures,
                    jitter_unit_f64(),
                );
                eprintln!(
                    "{err:#} (consecutive_failures={consecutive_failures}, retrying in {:.1}s)",
                    delay.as_secs_f64()
                );
                delay
            }
        };

        if !next_delay.is_zero() {
            tokio::select! {
                biased;
                _ = &mut shutdown_fut => {
                    eprintln!("oarchat-agent shutting down cleanly");
                    break;
                }
                _ = tokio::time::sleep(next_delay) => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_server_urls_strictly() {
        // HTTPS allowed.
        assert_eq!(
            build_ingest_endpoint("https://beacon.example.com/", false).unwrap(),
            "https://beacon.example.com/v1/monitor/ingest"
        );
        assert_eq!(
            build_ingest_endpoint("https://beacon.example.com:8443/sub/", false).unwrap(),
            "https://beacon.example.com:8443/sub/v1/monitor/ingest"
        );

        // Loopback HTTP allowed without opt-in.
        assert_eq!(
            build_ingest_endpoint("http://localhost:8080", false).unwrap(),
            "http://localhost:8080/v1/monitor/ingest"
        );
        assert_eq!(
            build_ingest_endpoint("http://127.0.0.1:8080", false).unwrap(),
            "http://127.0.0.1:8080/v1/monitor/ingest"
        );
        assert_eq!(
            build_ingest_endpoint("http://127.42.0.9:8080", false).unwrap(),
            "http://127.42.0.9:8080/v1/monitor/ingest"
        );
        assert_eq!(
            build_ingest_endpoint("http://[::1]:8080", false).unwrap(),
            "http://[::1]:8080/v1/monitor/ingest"
        );

        // Remote HTTP rejected unless explicitly opted in.
        assert!(build_ingest_endpoint("http://beacon.example.com", false).is_err());
        assert!(build_ingest_endpoint("http://192.168.1.50:8080", false).is_err());
        assert!(build_ingest_endpoint("http://localhost.evil.com", false).is_err());
        assert_eq!(
            build_ingest_endpoint("http://beacon.example.com:8080", true).unwrap(),
            "http://beacon.example.com:8080/v1/monitor/ingest"
        );

        // Userinfo, query, fragment, and non-HTTP schemes rejected.
        assert!(build_ingest_endpoint("https://user:pass@beacon.example.com", false).is_err());
        assert!(build_ingest_endpoint("https://user@beacon.example.com", false).is_err());
        assert!(build_ingest_endpoint("https://:pass@beacon.example.com", false).is_err());
        assert!(build_ingest_endpoint("https://beacon.example.com?foo=bar", false).is_err());
        assert!(build_ingest_endpoint("https://beacon.example.com?", false).is_err());
        assert!(build_ingest_endpoint("https://beacon.example.com#section", false).is_err());
        assert!(build_ingest_endpoint("https://beacon.example.com#", false).is_err());
        assert!(build_ingest_endpoint("ftp://beacon.example.com", false).is_err());
        assert!(build_ingest_endpoint("file:///etc/passwd", false).is_err());
    }

    #[test]
    fn sanitizes_and_truncates_error_bodies_on_utf8_boundaries() {
        let dirty = "  hello\r\nworld\t\x1b[31m\x00!  ";
        let clean = sanitize_and_truncate_error_body(dirty, 512);
        assert_eq!(clean, "hello world [31m!");
        assert!(!clean.chars().any(char::is_control));

        let ascii_long = "a".repeat(700);
        let truncated_ascii = sanitize_and_truncate_error_body(&ascii_long, 512);
        assert!(truncated_ascii.len() <= 512);
        assert!(truncated_ascii.ends_with("..."));

        // Multi-byte UTF-8 characters (4-byte emoji) must truncate on char boundaries <= 512 bytes.
        let emoji_long = "🔥".repeat(200);
        let truncated_emoji = sanitize_and_truncate_error_body(&emoji_long, 512);
        assert!(truncated_emoji.len() <= 512);
        assert!(truncated_emoji.ends_with("..."));
        assert!(std::str::from_utf8(truncated_emoji.as_bytes()).is_ok());
    }

    #[test]
    fn computes_bounded_exponential_backoff_with_jitter() {
        assert_eq!(compute_backoff_delay(10, 0, 0.5), Duration::from_secs(10));

        // Failure 1: base 20s -> [16s, 24s]
        assert_eq!(compute_backoff_delay(10, 1, 0.0), Duration::from_secs(16));
        assert_eq!(compute_backoff_delay(10, 1, 1.0), Duration::from_secs(24));

        // Failure 3: base 80s -> [64s, 96s]
        assert_eq!(compute_backoff_delay(10, 3, 0.5), Duration::from_secs(80));

        // High failure count capped at max(interval * 4, 300s) = 300s for interval=10s.
        let capped_lo = compute_backoff_delay(10, 20, 0.0);
        let capped_hi = compute_backoff_delay(10, 20, 1.0);
        assert_eq!(capped_lo, Duration::from_secs(240));
        assert_eq!(capped_hi, Duration::from_secs(300));

        // For interval=120s, cap = max(480, 300) = 480s.
        assert_eq!(
            compute_backoff_delay(120, 10, 1.0),
            Duration::from_secs(480)
        );
    }

    #[test]
    fn parses_token_file_cli_warning_and_allow_insecure_http_env() {
        let dir = std::env::temp_dir().join(format!("oarchat-agent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let token_path = dir.join("token.txt");
        std::fs::write(&token_path, "  ocm_live_from_file_123 \n").unwrap();

        // --token-file works and does not set CLI token warning.
        let res = parse_config_from(RawConfigInput {
            args: vec![
                "--server".into(),
                "https://beacon.example.com".into(),
                "--token-file".into(),
                token_path.to_string_lossy().into_owned(),
            ],
            ..Default::default()
        })
        .unwrap();
        let ParseOutcome::Run(cfg) = res else {
            panic!("expected Run");
        };
        assert_eq!(cfg.token, "ocm_live_from_file_123");
        assert!(!cfg.warn_cli_token);

        // OARCHAT_AGENT_TOKEN_FILE + OARCHAT_ALLOW_INSECURE_HTTP=1 works.
        let res_env = parse_config_from(RawConfigInput {
            env_server: Some("http://10.0.0.5:8080".into()),
            env_token_file: Some(token_path.to_string_lossy().into_owned()),
            env_allow_insecure_http: Some("1".into()),
            ..Default::default()
        })
        .unwrap();
        let ParseOutcome::Run(cfg_env) = res_env else {
            panic!("expected Run");
        };
        assert_eq!(cfg_env.endpoint, "http://10.0.0.5:8080/v1/monitor/ingest");
        assert_eq!(cfg_env.token, "ocm_live_from_file_123");
        assert!(!cfg_env.warn_cli_token);

        // --token triggers warn_cli_token.
        let res_cli = parse_config_from(RawConfigInput {
            args: vec![
                "--server".into(),
                "https://beacon.example.com".into(),
                "--token".into(),
                "ocm_live_cli_secret".into(),
            ],
            ..Default::default()
        })
        .unwrap();
        let ParseOutcome::Run(cfg_cli) = res_cli else {
            panic!("expected Run");
        };
        assert!(cfg_cli.warn_cli_token);

        // Specifying both --token and --token-file is rejected.
        assert!(
            parse_config_from(RawConfigInput {
                args: vec![
                    "--server".into(),
                    "https://beacon.example.com".into(),
                    "--token".into(),
                    "ocm_live_a".into(),
                    "--token-file".into(),
                    token_path.to_string_lossy().into_owned(),
                ],
                ..Default::default()
            })
            .is_err()
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn honors_server_next_interval_and_host_root_flag() {
        let ack: MonitorAgentIngestResponse = serde_json::from_value(serde_json::json!({
            "ok": true,
            "node_id": "node-1",
            "server_time": "2026-12-28T00:00:00Z",
            "next_interval_secs": 30
        }))
        .unwrap();
        assert_eq!(resolve_effective_interval_secs(10, Some(&ack)), 30);

        let high_ack = MonitorAgentIngestResponse {
            next_interval_secs: 9999,
            ..ack.clone()
        };
        assert_eq!(resolve_effective_interval_secs(10, Some(&high_ack)), 300);

        let low_ack = MonitorAgentIngestResponse {
            next_interval_secs: 1,
            ..ack
        };
        assert_eq!(resolve_effective_interval_secs(10, Some(&low_ack)), 5);
        assert_eq!(resolve_effective_interval_secs(15, None), 15);

        let res = parse_config_from(RawConfigInput {
            args: vec![
                "--server".into(),
                "https://beacon.example.com".into(),
                "--host-root".into(),
                "/host".into(),
            ],
            env_token: Some("ocm_live_abc123".into()),
            ..Default::default()
        })
        .unwrap();
        let ParseOutcome::Run(cfg) = res else {
            panic!("expected Run");
        };
        assert_eq!(cfg.host_root, Some(PathBuf::from("/host")));
    }
}
