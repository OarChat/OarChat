pub mod acp;
pub mod catalog;
pub mod claude;
pub mod codex;
pub mod pi;

pub use catalog::{detect_installed_harnesses_with_config, resolve_harness_adapter};

use anyhow::Result;
use async_trait::async_trait;
use oarchat_protocol::{PilotHarnessCapabilityDto, PilotSignedApprovalDto};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::process::Command;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HarnessEvent {
    AssistantDelta {
        text: String,
    },
    AssistantMessage {
        text: String,
    },
    ToolTrace {
        tool_name: String,
        command: String,
        status: String,
        duration_ms: Option<u64>,
    },
    PermissionRequest {
        permission_id: String,
        tool_name: String,
        command: String,
        cwd: String,
    },
    StatusChanged {
        status: String,
    },
    TurnComplete {
        worked_secs: u64,
    },
    Error {
        message: String,
    },
}

#[derive(Debug, Clone)]
pub struct HarnessSpawnOptions {
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub thinking_option_id: Option<String>,
    pub mode: Option<String>,
    /// External/imported session ID to resume (`None` for brand-new sessions — never pass local agent IDs).
    pub session_id: Option<String>,
    /// Optional path to `mcp_config.json` exposing `oarchat-runner mcp-server` to coding harnesses.
    pub mcp_config_path: Option<PathBuf>,
    /// Optional shared `CARGO_TARGET_DIR` path so sibling Rust worktrees share incremental build artifacts.
    pub shared_cargo_target_dir: Option<PathBuf>,
}

/// Applies shared `CARGO_TARGET_DIR`, enriched developer `PATH` (crucial for macOS/Linux GUI
/// app launches where Finder/Dock strips `/opt/homebrew/bin`, `~/.local/bin`, nvm, volta, bun),
/// provider-specific env overrides, and strips nested-session environment markers.
pub fn apply_spawn_env_with_extra(
    cmd: &mut Command,
    opts: &HarnessSpawnOptions,
    extra_env: &HashMap<String, String>,
) {
    sanitize_child_env(cmd);
    let dev_path = enriched_developer_path();
    if !dev_path.is_empty() {
        cmd.env("PATH", dev_path);
    }
    if let Some(ref target_dir) = opts.shared_cargo_target_dir {
        cmd.env("CARGO_TARGET_DIR", target_dir);
    }
    for (k, v) in extra_env {
        if !k.trim().is_empty() {
            cmd.env(k, v);
        }
    }
}

pub fn apply_spawn_env(cmd: &mut Command, opts: &HarnessSpawnOptions) {
    apply_spawn_env_with_extra(cmd, opts, &HashMap::new());
}

#[async_trait]
pub trait HarnessSession: Send + Sync {
    async fn send_prompt(&self, prompt: &str) -> Result<()>;
    async fn resolve_permission(
        &self,
        permission_id: &str,
        decision: &str,
        signed: Option<&PilotSignedApprovalDto>,
    ) -> Result<()>;
    async fn cancel_turn(&self) -> Result<()>;
    async fn shutdown(&self) -> Result<()>;
}

#[async_trait]
pub trait HarnessAdapter: Send + Sync {
    fn provider_id(&self) -> &str;
    fn display_name(&self) -> &str;
    fn protocol_name(&self) -> &'static str;
    async fn probe(&self) -> PilotHarnessCapabilityDto;
    async fn spawn_session(
        &self,
        opts: HarnessSpawnOptions,
    ) -> Result<(
        Box<dyn HarnessSession>,
        tokio::sync::mpsc::UnboundedReceiver<HarnessEvent>,
    )>;
}

/// Strips nested-session environment markers (matching Paseo's Claude/Codex spawn hygiene)
/// so invoking `claude`, `codex`, `pi`, `omp`, or ACP agents never conflicts with a parent session.
pub fn sanitize_child_env(cmd: &mut Command) {
    for key in [
        "CLAUDE_CODE_ENTRYPOINT",
        "CLAUDECODE",
        "CLAUDE_CODE_SSE_PORT",
        "CODEX_CI",
        "ANTHROPIC_SESSION_ID",
    ] {
        cmd.env_remove(key);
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

/// Computes and caches an enriched developer `PATH` that recovers Homebrew, Cargo, npm-global,
/// nvm, fnm, volta, bun, mise, asdf, and `~/.local/bin` when launched from macOS Finder/Dock or
/// a minimal desktop service environment.
pub fn enriched_developer_path() -> &'static str {
    static CACHED: OnceLock<String> = OnceLock::new();
    CACHED.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = Vec::new();
        let mut push_unique = |p: PathBuf| {
            if !p.as_os_str().is_empty() && !dirs.contains(&p) {
                dirs.push(p);
            }
        };

        if let Ok(existing) = std::env::var("PATH") {
            for p in std::env::split_paths(&existing) {
                push_unique(p);
            }
        }

        if let Ok(xdg_bin) = std::env::var("XDG_BIN_HOME")
            && !xdg_bin.trim().is_empty()
        {
            push_unique(PathBuf::from(xdg_bin.trim()));
        }

        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            let h = PathBuf::from(home);
            for rel in [
                ".local/bin",
                ".cargo/bin",
                ".bun/bin",
                ".volta/bin",
                ".fnm/current/bin",
                ".mise/shims",
                ".asdf/shims",
                ".npm-global/bin",
                "go/bin",
            ] {
                let p = h.join(rel);
                if p.is_dir() {
                    push_unique(p);
                }
            }
            // Pick latest installed nvm Node version bin if present
            let nvm_versions = h.join(".nvm").join("versions").join("node");
            if let Ok(rd) = std::fs::read_dir(&nvm_versions) {
                let mut vers: Vec<PathBuf> = rd
                    .flatten()
                    .map(|e| e.path().join("bin"))
                    .filter(|p| p.is_dir())
                    .collect();
                vers.sort();
                if let Some(latest) = vers.pop() {
                    push_unique(latest);
                }
            }
        }

        if let Ok(profile) = std::env::var("USERPROFILE")
            && !profile.trim().is_empty()
        {
            let p = PathBuf::from(profile);
            for rel in [".local\\bin", ".cargo\\bin", "AppData\\Roaming\\npm"] {
                let cand = p.join(rel);
                if cand.is_dir() {
                    push_unique(cand);
                }
            }
        }

        #[cfg(unix)]
        for sys in ["/opt/homebrew/bin", "/opt/homebrew/sbin", "/usr/local/bin"] {
            let p = PathBuf::from(sys);
            if p.is_dir() {
                push_unique(p);
            }
        }

        std::env::join_paths(&dirs)
            .ok()
            .and_then(|os| os.into_string().ok())
            .unwrap_or_else(|| std::env::var("PATH").unwrap_or_default())
    })
}

/// Fast PATH + standard user-bin lookup (zero subprocess spawning for absent CLIs),
/// checking the enriched developer `PATH` (including Homebrew, Cargo, nvm, bun, volta, `~/.local/bin`).
pub fn find_executable_on_path(binary: &str) -> Option<PathBuf> {
    let trimmed = binary.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = Path::new(trimmed);
    if direct.components().count() > 1 {
        return is_executable_file(direct).then(|| direct.to_path_buf());
    }

    let names: Vec<String> = if cfg!(windows) && !trimmed.to_ascii_lowercase().ends_with(".exe") {
        vec![
            trimmed.to_string(),
            format!("{trimmed}.exe"),
            format!("{trimmed}.cmd"),
            format!("{trimmed}.bat"),
        ]
    } else {
        vec![trimmed.to_string()]
    };

    for dir in std::env::split_paths(enriched_developer_path()) {
        for name in &names {
            let cand = dir.join(name);
            if is_executable_file(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// Probes a CLI binary by running `<bin> --version` with a short timeout.
pub async fn probe_cli_version(binary: &str) -> Option<String> {
    let resolved = find_executable_on_path(binary)?;
    let mut cmd = Command::new(resolved);
    cmd.arg("--version");
    sanitize_child_env(&mut cmd);
    let dev_path = enriched_developer_path();
    if !dev_path.is_empty() {
        cmd.env("PATH", dev_path);
    }
    let fut = cmd.output();
    let out = tokio::time::timeout(std::time::Duration::from_secs(3), fut)
        .await
        .ok()?
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .or_else(|| {
            let err = std::str::from_utf8(&out.stderr).ok()?;
            err.lines().find(|l| !l.trim().is_empty())
        })
        .unwrap_or("installed");
    Some(first.trim().to_string())
}

/// Detects all Paseo-aligned coding harnesses installed on this host.
pub async fn detect_installed_harnesses() -> Vec<PilotHarnessCapabilityDto> {
    detect_installed_harnesses_with_config(None).await
}
