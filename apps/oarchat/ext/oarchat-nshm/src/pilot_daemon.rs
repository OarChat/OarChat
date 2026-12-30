//! Zero-Friction Embedded & OS Daemon Runner Supervision for OarChat Desktop.
//!
//! Guarantees that installing and opening OarChat Desktop automatically pairs THIS computer
//! out of the box with zero manual CLI installation or token copying:
//! - Detects friendly OS machine name (`scutil --get ComputerName` on macOS, `COMPUTERNAME`
//!   on Windows, `/etc/hostname` on Linux) and derives a privacy-preserving 32-char hex
//!   fingerprint from the OS-Keychain-backed Pilot device identity.
//! - Runs the full Pure Rust `oarchat-runner` engine IN-PROCESS on a dedicated background
//!   Tokio runtime on macOS, Linux, and Windows desktop — with real Git worktrees, Claude /
//!   Codex / Pi / ACP harnesses, X25519 Zero-Peek E2EE, Ed25519 command approval verification,
//!   real PTY terminals, and `<0.5ms` local UDS fast-path (`~/.oarchat/runner.sock`).
//! - Seamlessly coexists with an externally installed standalone `oarchat-runner` OS daemon
//!   (LaunchAgent / systemd) without socket or PID conflicts.

use serde::{Deserialize, Serialize};
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
use std::path::{Path, PathBuf};
#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PilotLocalMachineInfo {
    pub host_name: String,
    pub os_name: String,
    pub arch: String,
    pub machine_fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PilotLocalDaemonStatus {
    pub binary_found: bool,
    pub binary_path: Option<String>,
    pub embedded_supported: bool,
    pub embedded_running: bool,
    pub paired_host_id: Option<String>,
    pub paired_host_name: Option<String>,
    pub configured: bool,
    pub running: bool,
    pub pid: Option<u32>,
    pub uds_path: String,
    pub uds_reachable: bool,
    pub log_path: String,
}

impl PilotLocalDaemonStatus {
    pub fn unavailable() -> Self {
        Self {
            binary_found: false,
            binary_path: None,
            embedded_supported: false,
            embedded_running: false,
            paired_host_id: None,
            paired_host_name: None,
            configured: false,
            running: false,
            pid: None,
            uds_path: String::new(),
            uds_reachable: false,
            log_path: String::new(),
        }
    }
}

#[cfg(any(
    target_os = "macos",
    target_os = "windows",
    all(target_os = "linux", not(target_env = "ohos"))
))]
mod desktop {
    use super::*;
    use oarchat_core::PilotDeviceIdentity;
    use oarchat_runner::config::{RunnerConfig, build_endpoints};
    use oarchat_runner::daemon::{read_env_file, set_mode_0600};
    use oarchat_runner::service::EmbeddedRunnerHandle;
    use sha2::{Digest, Sha256};

    static EMBEDDED_RUNNER: OnceLock<Mutex<Option<EmbeddedRunnerHandle>>> = OnceLock::new();

    fn embedded_slot() -> &'static Mutex<Option<EmbeddedRunnerHandle>> {
        EMBEDDED_RUNNER.get_or_init(|| Mutex::new(None))
    }

    fn desktop_guard_disabled() -> bool {
        cfg!(test) || crate::is_in_memory_credential_test_mode()
    }

    pub(super) fn default_pilot_config_dir() -> PathBuf {
        if let Ok(custom) = std::env::var("OARCHAT_RUNNER_CONFIG_DIR")
            && !custom.trim().is_empty()
        {
            return PathBuf::from(custom.trim());
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home).join(".oarchat");
        }
        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            return PathBuf::from(profile).join(".oarchat");
        }
        std::env::temp_dir().join("oarchat-runner")
    }

    fn workspace_host_dir(workspace_id: Uuid) -> PathBuf {
        default_pilot_config_dir()
            .join("local_hosts")
            .join(workspace_id.to_string())
    }

    fn set_dir_0700(path: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700));
        }
        #[cfg(not(unix))]
        {
            let _ = path;
        }
    }

    fn is_executable_file(path: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        if !meta.is_file() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            meta.permissions().mode() & 0o111 != 0
        }
        #[cfg(not(unix))]
        {
            true
        }
    }

    pub(super) fn find_local_pilot_runner_binary() -> Option<PathBuf> {
        let bin_name = if cfg!(windows) {
            "oarchat-runner.exe"
        } else {
            "oarchat-runner"
        };

        if let Ok(explicit) = std::env::var("OARCHAT_RUNNER_BIN") {
            let p = PathBuf::from(explicit.trim());
            if is_executable_file(&p) {
                return Some(p);
            }
        }

        if let Ok(exe) = std::env::current_exe()
            && let Some(dir) = exe.parent()
        {
            let sibling = dir.join(bin_name);
            if is_executable_file(&sibling) {
                return Some(sibling);
            }
        }

        let mut candidates = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            let h = PathBuf::from(home);
            candidates.push(h.join(".cargo").join("bin").join(bin_name));
            candidates.push(h.join(".local").join("bin").join(bin_name));
        }
        candidates.push(PathBuf::from("/opt/homebrew/bin").join(bin_name));
        candidates.push(PathBuf::from("/usr/local/bin").join(bin_name));
        candidates.push(PathBuf::from("/usr/bin").join(bin_name));

        for cand in candidates {
            if is_executable_file(&cand) {
                return Some(cand);
            }
        }

        if let Ok(path_env) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_env) {
                let cand = dir.join(bin_name);
                if is_executable_file(&cand) {
                    return Some(cand);
                }
            }
        }

        None
    }

    fn probe_uds_connect(path: &Path) -> bool {
        #[cfg(unix)]
        {
            path.exists() && std::os::unix::net::UnixStream::connect(path).is_ok()
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            false
        }
    }

    fn read_pid(path: &Path) -> Option<u32> {
        std::fs::read_to_string(path)
            .ok()?
            .trim()
            .parse::<u32>()
            .ok()
            .filter(|&p| p > 0)
    }

    fn detect_friendly_hostname() -> String {
        #[cfg(target_os = "macos")]
        {
            for key in ["ComputerName", "LocalHostName"] {
                if let Ok(out) = std::process::Command::new("scutil")
                    .args(["--get", key])
                    .output()
                    && out.status.success()
                {
                    let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
                    if !s.is_empty() {
                        return s;
                    }
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            if let Ok(name) = std::env::var("COMPUTERNAME") {
                let trimmed = name.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
        #[cfg(target_os = "linux")]
        {
            if let Ok(raw) = std::fs::read_to_string("/etc/hostname") {
                let trimmed = raw.trim();
                if !trimmed.is_empty() {
                    return trimmed.to_string();
                }
            }
        }
        if let Ok(name) = std::env::var("HOSTNAME") {
            let trimmed = name.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
        #[cfg(unix)]
        {
            if let Ok(out) = std::process::Command::new("hostname").output()
                && out.status.success()
            {
                let s = String::from_utf8_lossy(&out.stdout)
                    .trim()
                    .trim_end_matches(".local")
                    .to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        match std::env::consts::OS {
            "macos" => "Mac".to_string(),
            "windows" => "Windows PC".to_string(),
            _ => "Linux Workstation".to_string(),
        }
    }

    pub(super) fn detect_local_machine_info() -> Option<PilotLocalMachineInfo> {
        if desktop_guard_disabled() {
            return None;
        }
        let identity =
            PilotDeviceIdentity::from_master_seed(crate::load_or_create_pilot_device_seed());
        let digest = Sha256::digest(
            format!("oarchat-pilot-machine-v1:{}", identity.pubkey_b64()).as_bytes(),
        );
        let machine_fingerprint: String =
            digest.iter().take(16).map(|b| format!("{b:02x}")).collect();
        Some(PilotLocalMachineInfo {
            host_name: detect_friendly_hostname(),
            os_name: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            machine_fingerprint,
        })
    }

    fn normalize_server_base(raw: &str) -> String {
        raw.trim().trim_end_matches('/').to_string()
    }

    pub(super) fn has_local_paired_token(workspace_id: Uuid, server_url: &str) -> bool {
        if desktop_guard_disabled() {
            return false;
        }
        let want_server = normalize_server_base(server_url);
        let ws_dir = workspace_host_dir(workspace_id);
        let token_file = ws_dir.join("runner.token");
        let env_file = ws_dir.join("runner.env");
        if !token_file.exists() || !env_file.exists() {
            return false;
        }
        let env_map = read_env_file(&env_file);
        let saved_server = env_map
            .get("OARCHAT_SERVER")
            .map(|s| normalize_server_base(s))
            .unwrap_or_default();
        if saved_server != want_server {
            return false;
        }
        std::fs::read_to_string(&token_file)
            .ok()
            .is_some_and(|t| !t.trim().is_empty())
    }

    #[derive(Debug, Clone, Serialize, Deserialize)]
    struct LocalHostMeta {
        host_id: String,
        host_name: String,
        workspace_id: Uuid,
        server_url: String,
    }

    fn sh_single_quote(val: &str) -> String {
        format!("'{}'", val.replace('\'', "'\\''"))
    }

    fn write_atomic_0600(path: &Path, bytes: &[u8]) -> Result<(), String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
            set_dir_0700(parent);
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes)
            .map_err(|e| format!("failed to write {}: {e}", tmp.display()))?;
        set_mode_0600(&tmp);
        std::fs::rename(&tmp, path)
            .map_err(|e| format!("failed to commit {}: {e}", path.display()))?;
        Ok(())
    }

    pub(super) fn inspect_local_pilot_daemon() -> PilotLocalDaemonStatus {
        if desktop_guard_disabled() {
            return PilotLocalDaemonStatus::unavailable();
        }

        let cfg_dir = default_pilot_config_dir();
        let env_file = cfg_dir.join("runner.env");
        let pid_file = cfg_dir.join("runner.pid");
        let log_file = cfg_dir.join("runner.log");
        let default_uds = cfg_dir.join("runner.sock");
        let bin = find_local_pilot_runner_binary();

        // Check active in-process embedded runner first
        if let Ok(guard) = embedded_slot().lock()
            && let Some(ref handle) = *guard
            && handle.is_running()
        {
            let uds = handle.uds_path.clone().unwrap_or(default_uds);
            let uds_reachable = probe_uds_connect(&uds);
            return PilotLocalDaemonStatus {
                binary_found: bin.is_some(),
                binary_path: bin.map(|p| p.display().to_string()),
                embedded_supported: true,
                embedded_running: true,
                paired_host_id: Some(handle.host_id.clone()),
                paired_host_name: Some(handle.host_name.clone()),
                configured: true,
                running: true,
                pid: Some(std::process::id()),
                uds_path: uds.display().to_string(),
                uds_reachable,
                log_path: log_file.display().to_string(),
            };
        }

        let env_map = read_env_file(&env_file);
        let uds_path = env_map
            .get("OARCHAT_RUNNER_UDS")
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or(default_uds);
        let uds_reachable = probe_uds_connect(&uds_path);
        let pid = read_pid(&pid_file);

        if let Some(ref bin_path) = bin
            && let Ok(out) = std::process::Command::new(bin_path)
                .args(["daemon", "status", "--json", "--config-dir"])
                .arg(&cfg_dir)
                .output()
            && out.status.success()
            && let Ok(val) = serde_json::from_slice::<serde_json::Value>(&out.stdout)
        {
            return PilotLocalDaemonStatus {
                binary_found: true,
                binary_path: Some(bin_path.display().to_string()),
                embedded_supported: true,
                embedded_running: false,
                paired_host_id: None,
                paired_host_name: env_map.get("OARCHAT_RUNNER_HOST_NAME").cloned(),
                configured: val
                    .get("configured")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(env_file.exists()),
                running: val
                    .get("running")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(uds_reachable),
                pid: val
                    .get("pid")
                    .and_then(|v| v.as_u64())
                    .map(|p| p as u32)
                    .or(pid),
                uds_path: val
                    .get("uds_path")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string)
                    .unwrap_or_else(|| uds_path.display().to_string()),
                uds_reachable: val
                    .get("uds_reachable")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(uds_reachable),
                log_path: log_file.display().to_string(),
            };
        }

        PilotLocalDaemonStatus {
            binary_found: bin.is_some(),
            binary_path: bin.map(|p| p.display().to_string()),
            embedded_supported: true,
            embedded_running: false,
            paired_host_id: None,
            paired_host_name: env_map.get("OARCHAT_RUNNER_HOST_NAME").cloned(),
            configured: env_file.exists(),
            running: uds_reachable,
            pid: if uds_reachable { pid } else { None },
            uds_path: uds_path.display().to_string(),
            uds_reachable,
            log_path: log_file.display().to_string(),
        }
    }

    /// Persists the paired local workstation credentials for `workspace_id` and starts the
    /// built-in embedded `oarchat-runner` engine (unless an external daemon is already serving
    /// the same server + token on `~/.oarchat/runner.sock`).
    pub(super) fn save_and_start_local_pilot_runner(
        workspace_id: Uuid,
        host_id: &str,
        host_name: &str,
        server_url: &str,
        runner_token: Option<&str>,
    ) -> Result<PilotLocalDaemonStatus, String> {
        if desktop_guard_disabled() {
            return Err("local_daemon_unavailable".to_string());
        }

        let server_clean = normalize_server_base(server_url);
        let base_dir = default_pilot_config_dir();
        let ws_dir = workspace_host_dir(workspace_id);
        let token_file = ws_dir.join("runner.token");
        let env_file = ws_dir.join("runner.env");
        let meta_file = ws_dir.join("host_meta.json");
        let shared_uds = base_dir.join("runner.sock");
        let worktree_root = base_dir.join("worktrees");

        if let Some(raw_tok) = runner_token.map(str::trim).filter(|s| !s.is_empty()) {
            write_atomic_0600(&token_file, format!("{raw_tok}\n").as_bytes())?;
            let mut env_body = String::new();
            env_body.push_str("# OarChat Desktop Auto-Paired Local Pilot Runner (mode 0600)\n");
            env_body.push_str(&format!(
                "OARCHAT_SERVER={}\n",
                sh_single_quote(&server_clean)
            ));
            env_body.push_str(&format!(
                "OARCHAT_RUNNER_TOKEN_FILE={}\n",
                sh_single_quote(&token_file.display().to_string())
            ));
            env_body.push_str(&format!(
                "OARCHAT_RUNNER_HOST_NAME={}\n",
                sh_single_quote(host_name)
            ));
            env_body.push_str(&format!(
                "OARCHAT_RUNNER_UDS={}\n",
                sh_single_quote(&shared_uds.display().to_string())
            ));
            env_body.push_str(&format!(
                "OARCHAT_WORKTREE_ROOT={}\n",
                sh_single_quote(&worktree_root.display().to_string())
            ));
            if server_clean.starts_with("http://") {
                env_body.push_str("OARCHAT_ALLOW_INSECURE_HTTP=1\n");
            }
            write_atomic_0600(&env_file, env_body.as_bytes())?;
            let meta = LocalHostMeta {
                host_id: host_id.to_string(),
                host_name: host_name.to_string(),
                workspace_id,
                server_url: server_clean.clone(),
            };
            if let Ok(json_bytes) = serde_json::to_vec_pretty(&meta) {
                let _ = write_atomic_0600(&meta_file, &json_bytes);
            }
        }

        let token = std::fs::read_to_string(&token_file)
            .map_err(|_| "local_token_missing".to_string())?
            .trim()
            .to_string();
        if token.is_empty() {
            return Err("local_token_missing".to_string());
        }

        let workspace_key = format!("{workspace_id}:{host_id}:{server_clean}");

        // Fast idempotent path: already running embedded for this exact workspace/host/server
        {
            let guard = embedded_slot()
                .lock()
                .map_err(|_| "embedded_runner_lock_poisoned".to_string())?;
            if let Some(ref handle) = *guard
                && handle.is_running()
                && handle.workspace_key == workspace_key
            {
                drop(guard);
                return Ok(inspect_local_pilot_daemon());
            }
        }

        // If an external standalone daemon is already live on shared UDS for the exact same token, reuse it
        if probe_uds_connect(&shared_uds) {
            let ext_env = read_env_file(&base_dir.join("runner.env"));
            let ext_tok = ext_env
                .get("OARCHAT_RUNNER_TOKEN_FILE")
                .and_then(|p| std::fs::read_to_string(p).ok())
                .map(|s| s.trim().to_string());
            if ext_tok.as_deref() == Some(token.as_str()) {
                return Ok(inspect_local_pilot_daemon());
            }
        }

        let allow_http = server_clean.starts_with("http://");
        let (server_base, heartbeat_endpoint, ws_endpoint) =
            build_endpoints(&server_clean, allow_http).map_err(|e| e.to_string())?;

        // Choose a clean UDS path: prefer `~/.oarchat/runner.sock` unless occupied by an unrelated external daemon
        let chosen_uds = if probe_uds_connect(&shared_uds) {
            ws_dir.join("runner.sock")
        } else {
            shared_uds
        };

        let cfg = RunnerConfig {
            config_dir: ws_dir,
            server_base,
            heartbeat_endpoint,
            ws_endpoint,
            token,
            host_name: host_name.to_string(),
            worktree_root,
            uds_path: Some(chosen_uds.clone()),
            interval_secs: 15,
            once: false,
            probe_only: false,
            warn_cli_token: false,
        };

        // Stop any previous workspace's embedded runner cleanly before starting the new one
        {
            let mut guard = embedded_slot()
                .lock()
                .map_err(|_| "embedded_runner_lock_poisoned".to_string())?;
            if let Some(prev) = guard.take() {
                prev.stop();
            }
            let handle = EmbeddedRunnerHandle::start(
                workspace_key,
                host_id.to_string(),
                cfg,
                find_local_pilot_runner_binary(),
            )
            .map_err(|e| e.to_string())?;
            *guard = Some(handle);
        }

        // Wait briefly for local UDS listener to bind (usually <50ms)
        for _ in 0..10 {
            if probe_uds_connect(&chosen_uds) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(40));
        }

        Ok(inspect_local_pilot_daemon())
    }

    pub(super) fn ensure_local_pilot_daemon_started(
        server_url: Option<&str>,
        runner_token: Option<&str>,
        host_name: Option<&str>,
    ) -> Result<PilotLocalDaemonStatus, String> {
        if desktop_guard_disabled() {
            return Err("local_daemon_unavailable".to_string());
        }

        let bin = find_local_pilot_runner_binary();
        let cfg_dir = default_pilot_config_dir();

        if let (Some(server), Some(token)) = (server_url, runner_token) {
            if let Some(ref bin_path) = bin {
                let mut cmd = std::process::Command::new(bin_path);
                cmd.args(["daemon", "install", "--config-dir"])
                    .arg(&cfg_dir)
                    .arg("--server")
                    .arg(server)
                    .env("OARCHAT_RUNNER_TOKEN", token);
                if let Some(hname) = host_name.filter(|s| !s.trim().is_empty()) {
                    cmd.arg("--host-name").arg(hname);
                }
                if server.starts_with("http://") {
                    cmd.arg("--allow-insecure-http");
                }
                if let Ok(out) = cmd.output()
                    && out.status.success()
                {
                    return Ok(inspect_local_pilot_daemon());
                }
            }
            // Fallback to built-in embedded runner when external binary is absent or install unavailable
            let fallback_name = host_name
                .filter(|s| !s.trim().is_empty())
                .map(ToString::to_string)
                .unwrap_or_else(detect_friendly_hostname);
            return save_and_start_local_pilot_runner(
                Uuid::nil(),
                "manual-local",
                &fallback_name,
                server,
                Some(token),
            );
        }

        let current = inspect_local_pilot_daemon();
        if current.running {
            return Ok(current);
        }
        if let Some(ref bin_path) = bin
            && current.configured
        {
            let out = std::process::Command::new(bin_path)
                .args(["daemon", "start", "--config-dir"])
                .arg(&cfg_dir)
                .output()
                .map_err(|e| format!("failed to execute oarchat-runner daemon start: {e}"))?;
            if !out.status.success() {
                let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
                return Err(if err.is_empty() {
                    "oarchat-runner daemon start failed".to_string()
                } else {
                    err
                });
            }
            return Ok(inspect_local_pilot_daemon());
        }

        Err("local daemon not configured yet".to_string())
    }

    pub(super) fn stop_embedded_pilot_runner_only() {
        if let Ok(mut guard) = embedded_slot().lock()
            && let Some(handle) = guard.take()
        {
            handle.stop();
        }
    }

    pub(super) fn stop_local_pilot_daemon() -> Result<PilotLocalDaemonStatus, String> {
        if desktop_guard_disabled() {
            return Err("local_daemon_unavailable".to_string());
        }

        stop_embedded_pilot_runner_only();

        let cfg_dir = default_pilot_config_dir();
        if let Some(bin) = find_local_pilot_runner_binary()
            && cfg_dir.join("runner.env").exists()
        {
            let _ = std::process::Command::new(&bin)
                .args(["daemon", "stop", "--config-dir"])
                .arg(&cfg_dir)
                .output();
        }

        Ok(inspect_local_pilot_daemon())
    }
}

/// Detects this desktop computer's friendly hostname, OS, architecture, and privacy-preserving fingerprint.
pub fn detect_local_machine_info() -> Option<PilotLocalMachineInfo> {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::detect_local_machine_info()
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        None
    }
}

/// Returns true if this machine already has a persisted local runner token for `(workspace_id, server_url)`.
pub fn has_local_paired_token(workspace_id: Uuid, server_url: &str) -> bool {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::has_local_paired_token(workspace_id, server_url)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (workspace_id, server_url);
        false
    }
}

/// Saves local pairing credentials (when provided) and starts the built-in embedded runner engine.
pub fn save_and_start_local_pilot_runner(
    workspace_id: Uuid,
    host_id: &str,
    host_name: &str,
    server_url: &str,
    runner_token: Option<&str>,
) -> Result<PilotLocalDaemonStatus, String> {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::save_and_start_local_pilot_runner(
            workspace_id,
            host_id,
            host_name,
            server_url,
            runner_token,
        )
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (workspace_id, host_id, host_name, server_url, runner_token);
        Err("local_daemon_unavailable".to_string())
    }
}

/// Inspects local embedded runner & standalone `oarchat-runner` daemon status.
pub fn inspect_local_pilot_daemon() -> PilotLocalDaemonStatus {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::inspect_local_pilot_daemon()
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        PilotLocalDaemonStatus::unavailable()
    }
}

/// Starts or installs the local runner daemon (falling back to embedded runner on desktop).
pub fn ensure_local_pilot_daemon_started(
    server_url: Option<&str>,
    runner_token: Option<&str>,
    host_name: Option<&str>,
) -> Result<PilotLocalDaemonStatus, String> {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::ensure_local_pilot_daemon_started(server_url, runner_token, host_name)
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        let _ = (server_url, runner_token, host_name);
        Err("local_daemon_unavailable".to_string())
    }
}

/// Stops only the in-process embedded runner (e.g. on desktop logout or guest workspace switch).
pub fn stop_embedded_pilot_runner_only() {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::stop_embedded_pilot_runner_only();
    }
}

/// Gracefully stops the embedded runner and any local `oarchat-runner` OS daemon.
pub fn stop_local_pilot_daemon() -> Result<PilotLocalDaemonStatus, String> {
    #[cfg(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    ))]
    {
        desktop::stop_local_pilot_daemon()
    }
    #[cfg(not(any(
        target_os = "macos",
        target_os = "windows",
        all(target_os = "linux", not(target_env = "ohos"))
    )))]
    {
        Err("local_daemon_unavailable".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mode_guards_local_daemon_inspection_and_control() {
        let st = inspect_local_pilot_daemon();
        assert!(!st.running);
        assert!(!st.embedded_running);
        assert!(detect_local_machine_info().is_none());
        assert!(!has_local_paired_token(
            Uuid::new_v4(),
            "https://example.com"
        ));
        assert!(ensure_local_pilot_daemon_started(None, None, None).is_err());
        assert!(stop_local_pilot_daemon().is_err());
    }
}
