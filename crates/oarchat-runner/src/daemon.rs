//! OS Daemon lifecycle management for `oarchat-runner`.
//!
//! Provides Paseo-grade user-level daemon management so `oarchat-runner` runs reliably
//! in the background across reboots while inheriting the developer's `PATH`, Git credentials,
//! SSH agent, and coding CLI login sessions:
//! - macOS: `~/Library/LaunchAgents/com.oarchat.pilot-runner.plist` (`launchctl`)
//! - Linux: `~/.config/systemd/user/oarchat-runner.service` (`systemctl --user`)
//! - Detached POSIX fallback (`setsid` + `runner.log` + PID lock) when systemd/launchd is absent.

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const LAUNCHD_LABEL: &str = "com.oarchat.pilot-runner";
pub const SYSTEMD_SERVICE_NAME: &str = "oarchat-runner.service";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonPaths {
    pub config_dir: PathBuf,
    pub env_file: PathBuf,
    pub token_file: PathBuf,
    pub pid_file: PathBuf,
    pub log_file: PathBuf,
    pub uds_path: PathBuf,
    pub key_file: PathBuf,
    pub state_file: PathBuf,
    pub launchd_plist: PathBuf,
    pub systemd_unit: PathBuf,
}

impl DaemonPaths {
    pub fn from_config_dir(config_dir: PathBuf) -> Self {
        let home = std::env::var("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|_| config_dir.clone());
        Self {
            env_file: config_dir.join("runner.env"),
            token_file: config_dir.join("runner.token"),
            pid_file: config_dir.join("runner.pid"),
            log_file: config_dir.join("runner.log"),
            uds_path: config_dir.join("runner.sock"),
            key_file: config_dir.join("runner_x25519.key"),
            state_file: config_dir.join("runner_state.json"),
            launchd_plist: home
                .join("Library")
                .join("LaunchAgents")
                .join(format!("{LAUNCHD_LABEL}.plist")),
            systemd_unit: home
                .join(".config")
                .join("systemd")
                .join("user")
                .join(SYSTEMD_SERVICE_NAME),
            config_dir,
        }
    }

    pub fn default_user() -> Self {
        let base = if let Ok(custom) = std::env::var("OARCHAT_RUNNER_CONFIG_DIR")
            && !custom.trim().is_empty()
        {
            PathBuf::from(custom.trim())
        } else if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(".oarchat")
        } else {
            std::env::temp_dir().join("oarchat-runner")
        };
        Self::from_config_dir(base)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonStatus {
    pub running: bool,
    pub pid: Option<u32>,
    pub uds_path: String,
    pub uds_reachable: bool,
    pub configured: bool,
    pub service_manager: String,
    pub service_installed: bool,
    pub config_dir: String,
    pub log_file: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DaemonSubcommand {
    Install,
    Start,
    Stop,
    Restart,
    Status { json: bool },
    Logs { lines: usize },
    Uninstall,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaemonActionConfig {
    pub subcommand: DaemonSubcommand,
    pub paths: DaemonPaths,
    pub server: Option<String>,
    pub token: Option<String>,
    pub token_file: Option<PathBuf>,
    pub host_name: Option<String>,
    pub worktree_root: Option<PathBuf>,
    pub uds_path: Option<PathBuf>,
    pub interval_secs: Option<u64>,
    pub allow_insecure_http: bool,
}

/// Exclusive single-instance PID lock held for the lifetime of a running `oarchat-runner`.
pub struct PidLockGuard {
    pid_file: PathBuf,
    uds_path: Option<PathBuf>,
    pid: u32,
}

impl PidLockGuard {
    pub fn acquire(pid_file: PathBuf, uds_path: Option<PathBuf>) -> Result<Self> {
        if let Some(existing) = read_pid_file(&pid_file)
            && existing != std::process::id()
            && is_process_alive(existing)
        {
            bail!(
                "oarchat-runner daemon is already running (PID {existing}); stop it first with `oarchat-runner daemon stop`"
            );
        }
        if let Some(parent) = pid_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let pid = std::process::id();
        let tmp = pid_file.with_extension("pid.tmp");
        std::fs::write(&tmp, format!("{pid}\n"))?;
        set_mode_0600(&tmp);
        std::fs::rename(&tmp, &pid_file)?;
        Ok(Self {
            pid_file,
            uds_path,
            pid,
        })
    }
}

impl Drop for PidLockGuard {
    fn drop(&mut self) {
        if read_pid_file(&self.pid_file) == Some(self.pid) {
            let _ = std::fs::remove_file(&self.pid_file);
        }
        if let Some(ref uds) = self.uds_path
            && uds.exists()
        {
            let _ = std::fs::remove_file(uds);
        }
    }
}

pub fn set_mode_0600(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    {
        let _ = path;
    }
}

pub fn read_pid_file(path: &Path) -> Option<u32> {
    std::fs::read_to_string(path)
        .ok()?
        .trim()
        .parse::<u32>()
        .ok()
        .filter(|&p| p > 0)
}

#[cfg(unix)]
pub fn is_process_alive(pid: u32) -> bool {
    // SAFETY: `kill(pid, 0)` performs only an existence/permission check without sending a signal.
    let rc = unsafe { libc::kill(pid as libc::pid_t, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(target_os = "windows")]
pub fn is_process_alive(pid: u32) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("PID eq {pid}"), "/FO", "CSV", "/NH"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .is_some_and(|out| {
            let text = String::from_utf8_lossy(&out.stdout);
            text.contains(&format!("\"{pid}\""))
        })
}

#[cfg(not(any(unix, target_os = "windows")))]
pub fn is_process_alive(_pid: u32) -> bool {
    false
}

#[cfg(unix)]
fn send_signal(pid: u32, sig: libc::c_int) -> bool {
    // SAFETY: Sending SIGTERM/SIGKILL to the tracked daemon PID.
    unsafe { libc::kill(pid as libc::pid_t, sig) == 0 }
}

pub fn is_uds_reachable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        if !path.exists() {
            return false;
        }
        std::os::unix::net::UnixStream::connect(path).is_ok()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        false
    }
}

fn sh_single_quote(val: &str) -> String {
    format!("'{}'", val.replace('\'', "'\\''"))
}

fn xml_escape(val: &str) -> String {
    val.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Persists `~/.oarchat/runner.env` (mode `0600`) in POSIX-sourceable `KEY='VALUE'` format.
#[allow(clippy::too_many_arguments)]
pub fn write_env_file(
    paths: &DaemonPaths,
    server: &str,
    token_file: &Path,
    host_name: &str,
    uds_path: &Path,
    worktree_root: &Path,
    interval_secs: u64,
    allow_insecure_http: bool,
) -> Result<()> {
    std::fs::create_dir_all(&paths.config_dir)?;
    let mut content = String::new();
    content.push_str("# OarChat Pilot Runner Daemon Environment (mode 0600)\n");
    content.push_str(&format!("OARCHAT_SERVER={}\n", sh_single_quote(server)));
    content.push_str(&format!(
        "OARCHAT_RUNNER_TOKEN_FILE={}\n",
        sh_single_quote(&token_file.display().to_string())
    ));
    content.push_str(&format!(
        "OARCHAT_RUNNER_HOST_NAME={}\n",
        sh_single_quote(host_name)
    ));
    content.push_str(&format!(
        "OARCHAT_RUNNER_UDS={}\n",
        sh_single_quote(&uds_path.display().to_string())
    ));
    content.push_str(&format!(
        "OARCHAT_WORKTREE_ROOT={}\n",
        sh_single_quote(&worktree_root.display().to_string())
    ));
    content.push_str(&format!(
        "OARCHAT_RUNNER_CONFIG_DIR={}\n",
        sh_single_quote(&paths.config_dir.display().to_string())
    ));
    content.push_str(&format!("OARCHAT_RUNNER_INTERVAL={interval_secs}\n"));
    if allow_insecure_http {
        content.push_str("OARCHAT_ALLOW_INSECURE_HTTP=1\n");
    }

    let tmp = paths.env_file.with_extension("env.tmp");
    std::fs::write(&tmp, content.as_bytes())?;
    set_mode_0600(&tmp);
    std::fs::rename(&tmp, &paths.env_file)?;
    Ok(())
}

/// Parses `KEY=VALUE` / `KEY='VALUE'` pairs from `~/.oarchat/runner.env`.
pub fn read_env_file(path: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(raw) = std::fs::read_to_string(path) else {
        return out;
    };
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        let key = k.trim().to_string();
        let val_trim = v.trim();
        let val = if let Some(inner) = val_trim
            .strip_prefix('\'')
            .and_then(|s| s.strip_suffix('\''))
        {
            inner.replace("'\\''", "'")
        } else if let Some(inner) = val_trim.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
            inner.to_string()
        } else {
            val_trim.to_string()
        };
        out.insert(key, val);
    }
    out
}

/// Generates a user-level macOS LaunchAgent plist (`~/Library/LaunchAgents/com.oarchat.pilot-runner.plist`).
pub fn render_launchd_plist(binary: &Path, paths: &DaemonPaths) -> String {
    let bin_esc = sh_single_quote(&binary.display().to_string());
    let env_esc = sh_single_quote(&paths.env_file.display().to_string());
    let cfg_esc = sh_single_quote(&paths.config_dir.display().to_string());
    let cmd = format!("set -a; . {env_esc}; set +a; exec {bin_esc} --config-dir {cfg_esc}");
    let log = xml_escape(&paths.log_file.display().to_string());
    let path_env = xml_escape(
        &std::env::var("PATH")
            .unwrap_or_else(|_| "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin".to_string()),
    );

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>{LAUNCHD_LABEL}</string>
  <key>ProgramArguments</key>
  <array>
    <string>/bin/sh</string>
    <string>-lc</string>
    <string>{cmd_xml}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>PATH</key>
    <string>{path_env}</string>
  </dict>
  <key>KeepAlive</key>
  <true/>
  <key>RunAtLoad</key>
  <true/>
  <key>ProcessType</key>
  <string>Background</string>
  <key>StandardOutPath</key>
  <string>{log}</string>
  <key>StandardErrorPath</key>
  <string>{log}</string>
</dict>
</plist>
"#,
        cmd_xml = xml_escape(&cmd),
    )
}

/// Generates a user-level Linux systemd service unit (`~/.config/systemd/user/oarchat-runner.service`).
pub fn render_systemd_user_unit(binary: &Path, paths: &DaemonPaths) -> String {
    let bin = binary.display();
    let env_file = paths.env_file.display();
    let cfg_dir = paths.config_dir.display();
    let path_env =
        std::env::var("PATH").unwrap_or_else(|_| "/usr/local/bin:/usr/bin:/bin".to_string());

    format!(
        r#"[Unit]
Description=OarChat Pilot Multi-Harness Runner Daemon
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
Environment="PATH={path_env}"
EnvironmentFile={env_file}
ExecStart="{bin}" --config-dir "{cfg_dir}"
Restart=always
RestartSec=3
KillMode=process

[Install]
WantedBy=default.target
"#
    )
}

fn systemd_user_available() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn launchd_available() -> bool {
    cfg!(target_os = "macos")
        && Command::new("launchctl")
            .arg("version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok()
}

fn detect_service_manager(paths: &DaemonPaths) -> (&'static str, bool) {
    if cfg!(target_os = "macos") && launchd_available() {
        ("launchd", paths.launchd_plist.exists())
    } else if cfg!(target_os = "linux") && systemd_user_available() {
        ("systemd-user", paths.systemd_unit.exists())
    } else {
        ("detached", paths.env_file.exists())
    }
}

pub fn inspect_daemon_status(paths: &DaemonPaths) -> DaemonStatus {
    let env_map = read_env_file(&paths.env_file);
    let uds_path = env_map
        .get("OARCHAT_RUNNER_UDS")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.uds_path.clone());
    let pid = read_pid_file(&paths.pid_file).filter(|&p| is_process_alive(p));
    let uds_reachable = is_uds_reachable(&uds_path);
    let running = pid.is_some() || uds_reachable;
    let configured = paths.env_file.exists();
    let (service_manager, service_installed) = detect_service_manager(paths);

    DaemonStatus {
        running,
        pid,
        uds_path: uds_path.display().to_string(),
        uds_reachable,
        configured,
        service_manager: service_manager.to_string(),
        service_installed,
        config_dir: paths.config_dir.display().to_string(),
        log_file: paths.log_file.display().to_string(),
    }
}

fn spawn_detached_daemon(binary: &Path, paths: &DaemonPaths) -> Result<u32> {
    std::fs::create_dir_all(&paths.config_dir)?;
    let env_map = read_env_file(&paths.env_file);
    if env_map.is_empty() {
        bail!(
            "daemon is not configured yet (missing {}); run `oarchat-runner daemon install --server <URL> --token-file <PATH>`",
            paths.env_file.display()
        );
    }

    let log_out: File = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&paths.log_file)
        .with_context(|| format!("failed to open log file {}", paths.log_file.display()))?;
    set_mode_0600(&paths.log_file);
    let log_err = log_out.try_clone()?;

    let mut cmd = Command::new(binary);
    cmd.arg("--config-dir")
        .arg(&paths.config_dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(log_out))
        .stderr(Stdio::from(log_err));

    for (k, v) in &env_map {
        cmd.env(k, v);
    }

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: `setsid()` is async-signal-safe and detaches the child daemon from the caller's controlling TTY.
        unsafe {
            cmd.pre_exec(|| {
                let _ = libc::setsid();
                Ok(())
            });
        }
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        cmd.creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    }

    let child = cmd
        .spawn()
        .with_context(|| format!("failed to spawn {}", binary.display()))?;
    let spawned_pid = child.id();

    let uds_path = env_map
        .get("OARCHAT_RUNNER_UDS")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.uds_path.clone());
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if read_pid_file(&paths.pid_file).is_some()
            && (cfg!(not(unix)) || is_uds_reachable(&uds_path))
        {
            break;
        }
        if !is_process_alive(spawned_pid) {
            bail!(
                "oarchat-runner exited immediately after launch; inspect logs at {}",
                paths.log_file.display()
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    Ok(spawned_pid)
}

pub fn stop_daemon(paths: &DaemonPaths) -> Result<bool> {
    if cfg!(target_os = "macos") && paths.launchd_plist.exists() && launchd_available() {
        let uid = current_uid();
        let target = format!("gui/{uid}/{LAUNCHD_LABEL}");
        let _ = Command::new("launchctl")
            .args(["bootout", &target])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        let _ = Command::new("launchctl")
            .args(["unload", &paths.launchd_plist.display().to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    } else if cfg!(target_os = "linux") && paths.systemd_unit.exists() && systemd_user_available() {
        let _ = Command::new("systemctl")
            .args(["--user", "stop", SYSTEMD_SERVICE_NAME])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }

    let mut stopped = false;
    if let Some(pid) = read_pid_file(&paths.pid_file)
        && is_process_alive(pid)
    {
        #[cfg(unix)]
        {
            let _ = send_signal(pid, libc::SIGTERM);
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline && is_process_alive(pid) {
                std::thread::sleep(Duration::from_millis(50));
            }
            if is_process_alive(pid) {
                let _ = send_signal(pid, libc::SIGKILL);
                std::thread::sleep(Duration::from_millis(100));
            }
            stopped = true;
        }
        #[cfg(target_os = "windows")]
        {
            let _ = Command::new("taskkill")
                .args(["/PID", &pid.to_string(), "/T"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            let deadline = Instant::now() + Duration::from_secs(4);
            while Instant::now() < deadline && is_process_alive(pid) {
                std::thread::sleep(Duration::from_millis(100));
            }
            if is_process_alive(pid) {
                let _ = Command::new("taskkill")
                    .args(["/F", "/PID", &pid.to_string(), "/T"])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            stopped = true;
        }
    }

    let _ = std::fs::remove_file(&paths.pid_file);
    let env_map = read_env_file(&paths.env_file);
    let uds_path = env_map
        .get("OARCHAT_RUNNER_UDS")
        .map(PathBuf::from)
        .unwrap_or_else(|| paths.uds_path.clone());
    if uds_path.exists() && !is_uds_reachable(&uds_path) {
        let _ = std::fs::remove_file(&uds_path);
    }
    Ok(stopped)
}

#[cfg(unix)]
fn current_uid() -> u32 {
    // SAFETY: `geteuid` is always safe and side-effect free.
    unsafe { libc::geteuid() }
}

#[cfg(not(unix))]
fn current_uid() -> u32 {
    0
}

pub fn start_daemon(binary: &Path, paths: &DaemonPaths) -> Result<DaemonStatus> {
    let cur = inspect_daemon_status(paths);
    if cur.running {
        return Ok(cur);
    }
    if !paths.env_file.exists() {
        bail!(
            "daemon config missing at {}; run `oarchat-runner daemon install --server <URL> --token-file <PATH>` first",
            paths.env_file.display()
        );
    }

    if cfg!(target_os = "macos") && paths.launchd_plist.exists() && launchd_available() {
        let uid = current_uid();
        let domain = format!("gui/{uid}");
        let plist_str = paths.launchd_plist.display().to_string();
        let _ = Command::new("launchctl")
            .args(["bootstrap", &domain, &plist_str])
            .status();
        let _ = Command::new("launchctl")
            .args(["kickstart", "-k", &format!("{domain}/{LAUNCHD_LABEL}")])
            .status();
        std::thread::sleep(Duration::from_millis(300));
    } else if cfg!(target_os = "linux") && paths.systemd_unit.exists() && systemd_user_available() {
        let status = Command::new("systemctl")
            .args(["--user", "restart", SYSTEMD_SERVICE_NAME])
            .status()?;
        if !status.success() {
            let _ = spawn_detached_daemon(binary, paths)?;
        } else {
            std::thread::sleep(Duration::from_millis(300));
        }
    } else {
        let _ = spawn_detached_daemon(binary, paths)?;
    }

    Ok(inspect_daemon_status(paths))
}

pub fn install_daemon(binary: &Path, cfg: &DaemonActionConfig) -> Result<DaemonStatus> {
    let paths = &cfg.paths;
    std::fs::create_dir_all(&paths.config_dir)?;

    let existing = read_env_file(&paths.env_file);
    let server = cfg
        .server
        .clone()
        .or_else(|| existing.get("OARCHAT_SERVER").cloned())
        .ok_or_else(|| anyhow!("--server / OARCHAT_SERVER is required for `daemon install`"))?;
    // Validate server URL up front
    crate::config::validate_server_url(&server, cfg.allow_insecure_http)?;

    let token_file = if let Some(ref raw_tok) = cfg.token {
        let trimmed = raw_tok.trim();
        if trimmed.is_empty() {
            bail!("--token cannot be empty");
        }
        let tmp = paths.token_file.with_extension("token.tmp");
        std::fs::write(&tmp, format!("{trimmed}\n"))?;
        set_mode_0600(&tmp);
        std::fs::rename(&tmp, &paths.token_file)?;
        paths.token_file.clone()
    } else if let Some(ref tf) = cfg.token_file {
        if !tf.exists() {
            bail!("token file does not exist: {}", tf.display());
        }
        tf.clone()
    } else if let Some(prev) = existing.get("OARCHAT_RUNNER_TOKEN_FILE")
        && Path::new(prev).exists()
    {
        PathBuf::from(prev)
    } else if paths.token_file.exists() {
        paths.token_file.clone()
    } else {
        bail!("--token-file or --token / OARCHAT_RUNNER_TOKEN is required for `daemon install`");
    };

    let host_name = cfg
        .host_name
        .clone()
        .or_else(|| existing.get("OARCHAT_RUNNER_HOST_NAME").cloned())
        .unwrap_or_else(|| {
            std::env::var("HOSTNAME")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "oarchat-host".to_string())
        });
    let uds_path = cfg
        .uds_path
        .clone()
        .or_else(|| existing.get("OARCHAT_RUNNER_UDS").map(PathBuf::from))
        .unwrap_or_else(|| paths.uds_path.clone());
    let worktree_root = cfg
        .worktree_root
        .clone()
        .or_else(|| existing.get("OARCHAT_WORKTREE_ROOT").map(PathBuf::from))
        .unwrap_or_else(|| paths.config_dir.join("worktrees"));
    let interval_secs = cfg
        .interval_secs
        .or_else(|| {
            existing
                .get("OARCHAT_RUNNER_INTERVAL")
                .and_then(|s| s.parse().ok())
        })
        .unwrap_or(15)
        .clamp(5, 300);

    write_env_file(
        paths,
        &server,
        &token_file,
        &host_name,
        &uds_path,
        &worktree_root,
        interval_secs,
        cfg.allow_insecure_http,
    )?;

    let _ = stop_daemon(paths);

    if cfg!(target_os = "macos") && launchd_available() {
        if let Some(parent) = paths.launchd_plist.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let plist = render_launchd_plist(binary, paths);
        std::fs::write(&paths.launchd_plist, plist)?;
    } else if cfg!(target_os = "linux") && systemd_user_available() {
        if let Some(parent) = paths.systemd_unit.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let unit = render_systemd_user_unit(binary, paths);
        std::fs::write(&paths.systemd_unit, unit)?;
        let _ = Command::new("systemctl")
            .args(["--user", "daemon-reload"])
            .status();
        let _ = Command::new("systemctl")
            .args(["--user", "enable", SYSTEMD_SERVICE_NAME])
            .status();
    }

    start_daemon(binary, paths)
}

pub fn uninstall_daemon(paths: &DaemonPaths) -> Result<()> {
    let _ = stop_daemon(paths);
    if paths.launchd_plist.exists() {
        let _ = std::fs::remove_file(&paths.launchd_plist);
    }
    if paths.systemd_unit.exists() {
        if systemd_user_available() {
            let _ = Command::new("systemctl")
                .args(["--user", "disable", SYSTEMD_SERVICE_NAME])
                .status();
        }
        let _ = std::fs::remove_file(&paths.systemd_unit);
        if systemd_user_available() {
            let _ = Command::new("systemctl")
                .args(["--user", "daemon-reload"])
                .status();
        }
    }
    Ok(())
}

pub fn read_tail_logs(log_file: &Path, lines: usize) -> String {
    let Ok(content) = std::fs::read_to_string(log_file) else {
        return format!("(no log file yet at {})", log_file.display());
    };
    let all: Vec<&str> = content.lines().collect();
    let start = all.len().saturating_sub(lines.max(1));
    all[start..].join("\n")
}

pub fn run_daemon_subcommand(cfg: DaemonActionConfig) -> Result<()> {
    let binary =
        std::env::current_exe().context("failed to resolve current oarchat-runner binary")?;
    match cfg.subcommand {
        DaemonSubcommand::Install => {
            let st = install_daemon(&binary, &cfg)?;
            println!(
                "oarchat-runner daemon installed ({}) — running={} pid={:?} uds={}",
                st.service_manager, st.running, st.pid, st.uds_path
            );
        }
        DaemonSubcommand::Start => {
            let st = start_daemon(&binary, &cfg.paths)?;
            println!(
                "oarchat-runner daemon started ({}) — running={} pid={:?} uds={}",
                st.service_manager, st.running, st.pid, st.uds_path
            );
        }
        DaemonSubcommand::Stop => {
            let stopped = stop_daemon(&cfg.paths)?;
            println!(
                "oarchat-runner daemon {}",
                if stopped {
                    "stopped"
                } else {
                    "was not running"
                }
            );
        }
        DaemonSubcommand::Restart => {
            let _ = stop_daemon(&cfg.paths);
            let st = start_daemon(&binary, &cfg.paths)?;
            println!(
                "oarchat-runner daemon restarted ({}) — running={} pid={:?}",
                st.service_manager, st.running, st.pid
            );
        }
        DaemonSubcommand::Status { json } => {
            let st = inspect_daemon_status(&cfg.paths);
            if json {
                println!("{}", serde_json::to_string_pretty(&st)?);
            } else {
                println!(
                    "running: {}\npid: {}\nservice_manager: {} (installed={})\nuds: {} (reachable={})\nconfigured: {}\nlog: {}",
                    st.running,
                    st.pid
                        .map(|p| p.to_string())
                        .unwrap_or_else(|| "-".to_string()),
                    st.service_manager,
                    st.service_installed,
                    st.uds_path,
                    st.uds_reachable,
                    st.configured,
                    st.log_file
                );
            }
        }
        DaemonSubcommand::Logs { lines } => {
            println!("{}", read_tail_logs(&cfg.paths.log_file, lines));
        }
        DaemonSubcommand::Uninstall => {
            uninstall_daemon(&cfg.paths)?;
            println!("oarchat-runner daemon uninstalled (worktrees preserved)");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_file_roundtrips_with_0600_and_quotes() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DaemonPaths::from_config_dir(tmp.path().to_path_buf());
        write_env_file(
            &paths,
            "https://chat.example.com",
            &paths.token_file,
            "kaka's MacBook Pro",
            &paths.uds_path,
            &tmp.path().join("worktrees"),
            20,
            false,
        )
        .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&paths.env_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let map = read_env_file(&paths.env_file);
        assert_eq!(
            map.get("OARCHAT_SERVER").map(String::as_str),
            Some("https://chat.example.com")
        );
        assert_eq!(
            map.get("OARCHAT_RUNNER_HOST_NAME").map(String::as_str),
            Some("kaka's MacBook Pro")
        );
        assert_eq!(
            map.get("OARCHAT_RUNNER_INTERVAL").map(String::as_str),
            Some("20")
        );
    }

    #[test]
    fn renders_valid_macos_launchd_plist_and_linux_systemd_user_unit() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DaemonPaths::from_config_dir(tmp.path().join(".oarchat"));
        let bin = PathBuf::from("/usr/local/bin/oarchat-runner");

        let plist = render_launchd_plist(&bin, &paths);
        assert!(plist.contains("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(plist.contains(LAUNCHD_LABEL));
        assert!(plist.contains("<key>KeepAlive</key>"));
        assert!(plist.contains("<key>RunAtLoad</key>"));
        assert!(plist.contains("/usr/local/bin/oarchat-runner"));

        let unit = render_systemd_user_unit(&bin, &paths);
        assert!(unit.contains("[Unit]"));
        assert!(unit.contains("[Service]"));
        assert!(unit.contains("Restart=always"));
        assert!(unit.contains("WantedBy=default.target"));
        assert!(unit.contains("EnvironmentFile="));
    }

    #[test]
    fn pid_lock_guard_prevents_double_start_and_recovers_stale_pid() {
        let tmp = tempfile::tempdir().unwrap();
        let pid_file = tmp.path().join("runner.pid");
        let uds_file = tmp.path().join("runner.sock");

        // Write a stale PID that cannot exist
        std::fs::write(&pid_file, "99999999\n").unwrap();
        let guard = PidLockGuard::acquire(pid_file.clone(), Some(uds_file.clone())).unwrap();
        assert_eq!(read_pid_file(&pid_file), Some(std::process::id()));

        // Re-acquiring with the same PID succeeds (same process), while another live PID (e.g. parent PID) blocks
        let parent_pid = std::os::unix::process::parent_id();
        if parent_pid > 1 && is_process_alive(parent_pid) {
            std::fs::write(&pid_file, format!("{parent_pid}\n")).unwrap();
            let err = PidLockGuard::acquire(pid_file.clone(), None)
                .err()
                .expect("live foreign PID must block lock");
            assert!(err.to_string().contains("already running"));
            // Restore own PID before drop cleans up
            std::fs::write(&pid_file, format!("{}\n", std::process::id())).unwrap();
        }

        drop(guard);
        assert!(!pid_file.exists(), "drop must clean up PID file");
    }
}
