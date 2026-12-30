//! Complete Paseo-aligned Harness Catalog & Custom Provider Loader (`~/.oarchat/providers.json`).
//!
//! Aligns 1:1 with Paseo's three-tier provider model:
//! 1. **10 Native Built-in Providers**: Claude Code (`claude`), Codex (`codex`), Antigravity
//!    (`agy acp`), GitHub Copilot (`copilot --acp`), OpenCode (`opencode acp`), Pi (`pi`),
//!    Oh My Pi (`omp`), Mistral Vibe (`vibe-acp`), fx (`fx acp`), Hoplite (`hoplite acp`).
//! 2. **36 Paseo ACP Catalog Agents**: Gemini CLI, Cursor, Cline, Qwen Code, Kimi Code CLI,
//!    TRAE CLI, Codebuddy Code, GLM Agent, MiniMax Code, Qoder CLI, goose, Hermes, Junie,
//!    Kilo, Kiro CLI, Devin CLI, Grok, Amp, Auggie CLI, Autohand Code, CodeWhale, Cortex Code,
//!    Corust Agent, crow-cli, DeepAgents, DimCode, Dirac, Factory Droid, fast-agent, Gajae Code,
//!    Minion Code, Nova, Poolside, siGit Code, Stakpak, VT Code.
//! 3. **Custom Providers (`~/.oarchat/providers.json` or Paseo-style `agents.providers`)**:
//!    Extend any built-in provider or `"acp"` with custom `command`, `env`, `models`,
//!    `additionalModels`, `modes`, `disallowedTools`, `supportsMcpServers`, and `enabled`.

use super::acp::{AcpAdapter, probe_antigravity_models};
use super::claude::ClaudeStreamAdapter;
use super::codex::CodexAppServerAdapter;
use super::pi::{PiRpcAdapter, probe_pi_models};
use super::{HarnessAdapter, find_executable_on_path, probe_cli_version};
use oarchat_protocol::{
    PILOT_BUILTIN_HARNESSES, PilotHarnessCapabilityDto, default_mode_specs_for_provider,
    default_model_specs_for_provider, find_builtin_harness,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy)]
pub struct CatalogLaunchSpec {
    pub provider_id: &'static str,
    pub binary: &'static str,
    pub args: &'static [&'static str],
    /// Optional fallback launcher (e.g. `npx -y ...` or `uvx --from ...`) when native binary is absent.
    pub fallback_command: &'static [&'static str],
    pub extra_env: &'static [(&'static str, &'static str)],
    pub supports_mcp_servers: bool,
}

pub const CATALOG_LAUNCH_SPECS: &[CatalogLaunchSpec] = &[
    // --- Native Providers ---
    CatalogLaunchSpec {
        provider_id: "claude",
        binary: "claude",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "codex",
        binary: "codex",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "antigravity",
        binary: "agy",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "copilot",
        binary: "copilot",
        args: &["--acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "opencode",
        binary: "opencode",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "pi",
        binary: "pi",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "omp",
        binary: "omp",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "mistral-vibe",
        binary: "vibe-acp",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "fx",
        binary: "fx",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "hoplite",
        binary: "hoplite",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: false,
    },
    // --- Paseo ACP Catalog Agents ---
    CatalogLaunchSpec {
        provider_id: "gemini",
        binary: "gemini",
        args: &["--acp"],
        fallback_command: &["npx", "-y", "@google/gemini-cli", "--acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "cursor",
        binary: "cursor-agent",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "cline",
        binary: "cline",
        args: &["--acp"],
        fallback_command: &["npx", "-y", "cline", "--acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "qwen-code",
        binary: "qwen",
        args: &["--acp"],
        fallback_command: &[
            "npx",
            "-y",
            "@qwen-code/qwen-code",
            "--acp",
            "--experimental-skills",
        ],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "kimi",
        binary: "kimi",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "traecli",
        binary: "traecli",
        args: &["acp", "serve"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "codebuddy-code",
        binary: "codebuddy",
        args: &["--acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "glm-acp-agent",
        binary: "glm-acp-agent",
        args: &[],
        fallback_command: &["npx", "-y", "glm-acp-agent"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "minimax-code",
        binary: "mcode",
        args: &["acp"],
        fallback_command: &["npx", "-y", "-p", "@minimax-ai/code", "mcode", "acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "qoder",
        binary: "qodercli",
        args: &["--acp"],
        fallback_command: &["npx", "-y", "@qoder-ai/qodercli", "--acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "goose",
        binary: "goose",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "hermes",
        binary: "hermes",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "junie",
        binary: "junie",
        args: &["--acp", "true"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "kilo",
        binary: "kilo",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "kiro",
        binary: "kiro-cli",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "devin",
        binary: "devin",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "grok",
        binary: "grok",
        args: &["agent", "stdio"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "amp-acp",
        binary: "amp-acp",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "auggie",
        binary: "auggie",
        args: &["--acp"],
        fallback_command: &["npx", "-y", "@augmentcode/auggie", "--acp"],
        extra_env: &[("AUGMENT_DISABLE_AUTO_UPDATE", "1")],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "autohand",
        binary: "autohand-acp",
        args: &[],
        fallback_command: &["npx", "-y", "@autohandai/autohand-acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "codewhale",
        binary: "codewhale",
        args: &["serve", "--acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "cortex-code",
        binary: "cortex",
        args: &["acp", "serve"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "corust-agent",
        binary: "corust-agent-acp",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "crow-cli",
        binary: "crow-cli",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "deepagents",
        binary: "deepagents-acp",
        args: &[],
        fallback_command: &["npx", "-y", "deepagents-acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "dimcode",
        binary: "dimcode",
        args: &["acp"],
        fallback_command: &["npx", "-y", "dimcode", "acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "dirac",
        binary: "dirac-cli",
        args: &["--acp"],
        fallback_command: &["npx", "-y", "dirac-cli", "--acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "factory-droid",
        binary: "droid",
        args: &["exec", "--output-format", "acp-daemon"],
        fallback_command: &[
            "npx",
            "-y",
            "droid",
            "exec",
            "--output-format",
            "acp-daemon",
        ],
        extra_env: &[
            ("DROID_DISABLE_AUTO_UPDATE", "true"),
            ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
        ],
        supports_mcp_servers: false,
    },
    CatalogLaunchSpec {
        provider_id: "fast-agent",
        binary: "fast-agent-acp",
        args: &["-x"],
        fallback_command: &["uvx", "--from", "fast-agent-acp", "fast-agent-acp", "-x"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "gjc",
        binary: "gjc",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[("GJC_ACP_PERMISSION_MODE", "prompt")],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "minion-code",
        binary: "minion-code",
        args: &["acp"],
        fallback_command: &["uvx", "--from", "minion-code", "minion-code", "acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "nova",
        binary: "nova",
        args: &["acp"],
        fallback_command: &["npx", "-y", "@compass-ai/nova", "acp"],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "poolside",
        binary: "pool",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "sigit",
        binary: "sigit",
        args: &[],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "stakpak",
        binary: "stakpak",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[],
        supports_mcp_servers: true,
    },
    CatalogLaunchSpec {
        provider_id: "vtcode",
        binary: "vtcode",
        args: &["acp"],
        fallback_command: &[],
        extra_env: &[("VT_ACP_ENABLED", "1"), ("VT_ACP_ZED_ENABLED", "1")],
        supports_mcp_servers: true,
    },
];

pub fn find_launch_spec(provider_id: &str) -> Option<&'static CatalogLaunchSpec> {
    CATALOG_LAUNCH_SPECS
        .iter()
        .find(|s| s.provider_id == provider_id)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum CustomModelEntry {
    Id(String),
    Detailed {
        id: String,
        #[serde(default)]
        #[allow(dead_code)]
        label: Option<String>,
        #[serde(default, rename = "isDefault")]
        is_default: bool,
    },
}

impl CustomModelEntry {
    pub fn id(&self) -> &str {
        match self {
            Self::Id(s) => s.as_str(),
            Self::Detailed { id, .. } => id.as_str(),
        }
    }

    pub fn is_default(&self) -> bool {
        match self {
            Self::Id(_) => false,
            Self::Detailed { is_default, .. } => *is_default,
        }
    }
}

/// Paseo-compatible custom provider entry loaded from `~/.oarchat/providers.json`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CustomProviderConfig {
    #[serde(default)]
    pub extends: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub env: HashMap<String, String>,
    #[serde(default)]
    pub models: Option<Vec<CustomModelEntry>>,
    #[serde(default)]
    pub additional_models: Option<Vec<CustomModelEntry>>,
    #[serde(default)]
    pub modes: Option<Vec<String>>,
    #[serde(default)]
    pub disallowed_tools: Vec<String>,
    #[serde(default)]
    pub supports_mcp_servers: Option<bool>,
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub order: Option<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct ProvidersFileRoot {
    #[serde(default)]
    providers: HashMap<String, CustomProviderConfig>,
    #[serde(default)]
    agents: Option<AgentsSection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct AgentsSection {
    #[serde(default)]
    providers: HashMap<String, CustomProviderConfig>,
}

pub fn is_valid_provider_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 64
        && bytes[0].is_ascii_lowercase()
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-')
}

/// Loads optional custom providers from `<config_dir>/providers.json` (falling back to `~/.oarchat/providers.json`).
pub fn load_custom_providers(config_dir: Option<&Path>) -> HashMap<String, CustomProviderConfig> {
    let mut candidates = Vec::new();
    if let Some(dir) = config_dir {
        candidates.push(dir.join("providers.json"));
    }
    if let Ok(home) = std::env::var("HOME")
        && !home.trim().is_empty()
    {
        let p = PathBuf::from(home).join(".oarchat").join("providers.json");
        if !candidates.contains(&p) {
            candidates.push(p);
        }
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path)
            && let Ok(parsed) = serde_json::from_str::<ProvidersFileRoot>(&raw)
        {
            let mut merged = parsed.agents.map(|a| a.providers).unwrap_or_default();
            merged.extend(parsed.providers);
            merged.retain(|k, _| is_valid_provider_id(k));
            return merged;
        }
    }
    HashMap::new()
}

fn resolve_command_with_fallback(
    binary: &str,
    args: &[&str],
    fallback: &[&str],
) -> (String, Vec<String>, bool, bool) {
    if find_executable_on_path(binary).is_some() {
        return (
            binary.to_string(),
            args.iter().map(|s| (*s).to_string()).collect(),
            true,
            false,
        );
    }
    if let Some((fb_bin, fb_args)) = fallback.split_first()
        && find_executable_on_path(fb_bin).is_some()
    {
        return (
            (*fb_bin).to_string(),
            fb_args.iter().map(|s| (*s).to_string()).collect(),
            true,
            true,
        );
    }
    (
        binary.to_string(),
        args.iter().map(|s| (*s).to_string()).collect(),
        false,
        false,
    )
}

fn merge_models(
    base_models: &[&str],
    custom_models: Option<&[CustomModelEntry]>,
    additional: Option<&[CustomModelEntry]>,
) -> (Option<String>, Vec<String>) {
    let mut out: Vec<String> = if let Some(cm) = custom_models {
        cm.iter().map(|e| e.id().to_string()).collect()
    } else {
        base_models.iter().map(|s| (*s).to_string()).collect()
    };
    let mut default_m = custom_models
        .and_then(|cm| cm.iter().find(|e| e.is_default()))
        .map(|e| e.id().to_string());
    if let Some(add) = additional {
        for item in add {
            let id = item.id().to_string();
            if item.is_default() {
                default_m = Some(id.clone());
            }
            if !out.contains(&id) {
                out.push(id);
            }
        }
    }
    if out.is_empty() {
        out.push("default".to_string());
    }
    let def = default_m.or_else(|| out.first().cloned());
    (def, out)
}

/// Resolves any built-in Paseo provider, ACP catalog agent, or custom provider from
/// `providers.json` into a ready-to-spawn `HarnessAdapter`.
pub fn resolve_harness_adapter(
    provider_id: &str,
    config_dir: Option<&Path>,
) -> Box<dyn HarnessAdapter> {
    let custom_map = load_custom_providers(config_dir);
    let custom = custom_map.get(provider_id);
    let base_id = custom
        .and_then(|c| c.extends.as_deref())
        .unwrap_or(provider_id);

    let spec = find_builtin_harness(base_id);
    let launch = find_launch_spec(base_id);

    let display = custom
        .and_then(|c| c.label.clone())
        .or_else(|| spec.map(|s| s.display_name.to_string()))
        .unwrap_or_else(|| provider_id.to_string());

    let mut env = HashMap::new();
    if let Some(l) = launch {
        for (k, v) in l.extra_env {
            env.insert((*k).to_string(), (*v).to_string());
        }
    }
    if let Some(c) = custom {
        for (k, v) in &c.env {
            env.insert(k.clone(), v.clone());
        }
    }

    let base_models = spec.map(|s| s.default_models).unwrap_or(&["default"]);
    let (_def_model, models) = merge_models(
        base_models,
        custom.and_then(|c| c.models.as_deref()),
        custom.and_then(|c| c.additional_models.as_deref()),
    );
    let modes: Vec<String> = custom.and_then(|c| c.modes.clone()).unwrap_or_else(|| {
        spec.map(|s| s.default_modes.iter().map(|m| (*m).to_string()).collect())
            .unwrap_or_else(|| vec!["default".to_string(), "plan".to_string()])
    });
    let disallowed_tools = custom
        .map(|c| c.disallowed_tools.clone())
        .unwrap_or_default();

    let custom_cmd = custom
        .and_then(|c| c.command.as_ref())
        .filter(|v| !v.is_empty());

    match base_id {
        "claude" => {
            let binary = custom_cmd
                .and_then(|v| v.first())
                .cloned()
                .unwrap_or_else(|| "claude".to_string());
            Box::new(ClaudeStreamAdapter {
                provider_id: provider_id.to_string(),
                display_name: display,
                binary,
                env,
                models,
                modes,
                disallowed_tools,
            })
        }
        "codex" => {
            let binary = custom_cmd
                .and_then(|v| v.first())
                .cloned()
                .unwrap_or_else(|| "codex".to_string());
            Box::new(CodexAppServerAdapter {
                provider_id: provider_id.to_string(),
                display_name: display,
                binary,
                env,
                models,
                modes,
            })
        }
        "pi" | "omp" => {
            let default_bin = if base_id == "omp" { "omp" } else { "pi" };
            let binary = custom_cmd
                .and_then(|v| v.first())
                .cloned()
                .unwrap_or_else(|| default_bin.to_string());
            Box::new(PiRpcAdapter {
                provider_id: provider_id.to_string(),
                display_name: display,
                binary,
                env,
                models,
                modes,
            })
        }
        _ => {
            let (binary, args) = if let Some(cmd_vec) = custom_cmd {
                (cmd_vec[0].clone(), cmd_vec[1..].to_vec())
            } else if let Some(l) = launch {
                let (b, a, _, _) =
                    resolve_command_with_fallback(l.binary, l.args, l.fallback_command);
                (b, a)
            } else {
                ("opencode".to_string(), vec!["acp".to_string()])
            };
            let supports_mcp_servers = custom
                .and_then(|c| c.supports_mcp_servers)
                .or_else(|| launch.map(|l| l.supports_mcp_servers))
                .unwrap_or(true);
            Box::new(AcpAdapter {
                provider: provider_id.to_string(),
                display,
                binary,
                args,
                env,
                models,
                modes,
                supports_mcp_servers,
            })
        }
    }
}

/// Probes all Paseo-aligned native providers, installed/runnable ACP catalog agents, and
/// custom providers from `~/.oarchat/providers.json`.
///
/// Uses instant PATH resolution before running `--version` so missing CLIs incur zero
/// subprocess spawn cost (probing all 46+ harnesses completes in a few milliseconds).
pub async fn detect_installed_harnesses_with_config(
    config_dir: Option<&Path>,
) -> Vec<PilotHarnessCapabilityDto> {
    let custom_map = load_custom_providers(config_dir);
    let mut probe_targets: Vec<(String, i32, bool)> = Vec::new();

    for (idx, spec) in PILOT_BUILTIN_HARNESSES.iter().enumerate() {
        let override_cfg = custom_map.get(spec.provider_id);
        if override_cfg.and_then(|c| c.enabled) == Some(false) {
            continue;
        }
        let order = override_cfg.and_then(|c| c.order).unwrap_or(idx as i32);
        let is_native = spec.category == "native";
        probe_targets.push((spec.provider_id.to_string(), order, is_native));
    }

    for (cid, cfg) in &custom_map {
        if find_builtin_harness(cid).is_some() || cfg.enabled == Some(false) {
            continue;
        }
        probe_targets.push((cid.clone(), cfg.order.unwrap_or(1000), true));
    }

    probe_targets.sort_by_key(|(_, order, _)| *order);

    let mut handles = Vec::with_capacity(probe_targets.len());
    for (pid, _order, always_include) in probe_targets {
        let custom_cfg = custom_map.get(&pid).cloned();
        let cfg_dir_owned = config_dir.map(Path::to_path_buf);
        handles.push(tokio::spawn(async move {
            let base_id = custom_cfg
                .as_ref()
                .and_then(|c| c.extends.as_deref())
                .unwrap_or(&pid);
            let spec = find_builtin_harness(base_id);
            let launch = find_launch_spec(base_id);

            let display_name = custom_cfg
                .as_ref()
                .and_then(|c| c.label.clone())
                .or_else(|| spec.map(|s| s.display_name.to_string()))
                .unwrap_or_else(|| pid.clone());
            let protocol = spec
                .map(|s| s.protocol)
                .unwrap_or(match base_id {
                    "claude" => "stream_json",
                    "codex" => "app_server",
                    "pi" | "omp" => "rpc",
                    _ => "acp",
                })
                .to_string();

            let base_models = spec.map(|s| s.default_models).unwrap_or(&["default"]);
            let (default_model, models) = merge_models(
                base_models,
                custom_cfg.as_ref().and_then(|c| c.models.as_deref()),
                custom_cfg
                    .as_ref()
                    .and_then(|c| c.additional_models.as_deref()),
            );
            let modes: Vec<String> = custom_cfg
                .as_ref()
                .and_then(|c| c.modes.clone())
                .unwrap_or_else(|| {
                    spec.map(|s| s.default_modes.iter().map(|m| (*m).to_string()).collect())
                        .unwrap_or_else(|| vec!["default".to_string(), "plan".to_string()])
                });

            let custom_bin = custom_cfg
                .as_ref()
                .and_then(|c| c.command.as_ref())
                .and_then(|v| v.first())
                .cloned();

            let (available, version, resolved_bin_opt) = if let Some(ref bin) = custom_bin {
                if find_executable_on_path(bin).is_some() {
                    let ver = probe_cli_version(bin)
                        .await
                        .or_else(|| Some("installed".to_string()));
                    (true, ver, Some(bin.clone()))
                } else {
                    (false, None, None)
                }
            } else if let Some(l) = launch {
                let (chosen_bin, _, found, used_fallback) =
                    resolve_command_with_fallback(l.binary, l.args, l.fallback_command);
                if !found {
                    (false, None, None)
                } else if used_fallback {
                    // Ready via npx/uvx without needing global binary installation (matching Paseo)
                    (true, Some(chosen_bin.clone()), Some(chosen_bin))
                } else {
                    let ver = probe_cli_version(&chosen_bin)
                        .await
                        .or_else(|| Some("installed".to_string()));
                    (true, ver, Some(chosen_bin))
                }
            } else {
                let adapter = resolve_harness_adapter(&pid, cfg_dir_owned.as_deref());
                let cap = adapter.probe().await;
                return Some(cap);
            };

            if !always_include && !available {
                return None;
            }

            let live_model_specs = if available
                && custom_cfg
                    .as_ref()
                    .and_then(|c| c.models.as_ref())
                    .is_none()
            {
                if let Some(ref bin) = resolved_bin_opt {
                    match base_id {
                        "antigravity" => probe_antigravity_models(bin).await,
                        "pi" | "omp" => probe_pi_models(bin).await,
                        _ => Vec::new(),
                    }
                } else {
                    Vec::new()
                }
            } else {
                Vec::new()
            };

            let model_specs = if !live_model_specs.is_empty() {
                live_model_specs
            } else {
                default_model_specs_for_provider(base_id, default_model.as_deref(), &models)
            };
            let final_models: Vec<String> = model_specs.iter().map(|m| m.id.clone()).collect();
            let final_default_model = model_specs
                .iter()
                .find(|m| m.is_default)
                .or_else(|| model_specs.first())
                .map(|m| m.id.clone())
                .or(default_model);
            let mode_specs = default_mode_specs_for_provider(base_id, &modes);

            Some(PilotHarnessCapabilityDto {
                provider_id: pid,
                display_name,
                protocol,
                available,
                version,
                default_model: final_default_model,
                models: final_models,
                modes,
                model_specs,
                mode_specs,
            })
        }));
    }

    let mut out = Vec::new();
    for h in handles {
        if let Ok(Some(cap)) = h.await {
            out.push(cap);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_protocol_builtin_harness_has_a_launch_spec() {
        for spec in PILOT_BUILTIN_HARNESSES {
            assert!(
                find_launch_spec(spec.provider_id).is_some(),
                "missing launch spec for {}",
                spec.provider_id
            );
        }
    }

    #[test]
    fn loads_paseo_compatible_custom_providers_json_and_resolves_adapter() {
        let dir = tempfile::tempdir().unwrap();
        let json = r#"{
            "agents": {
                "providers": {
                    "zai": {
                        "extends": "claude",
                        "label": "ZAI (GLM)",
                        "env": { "ANTHROPIC_BASE_URL": "https://api.z.ai/api/anthropic" },
                        "disallowedTools": ["WebSearch"],
                        "models": [
                            { "id": "glm-5-turbo", "isDefault": true },
                            { "id": "glm-5.1" }
                        ]
                    },
                    "my-acp": {
                        "extends": "acp",
                        "label": "My Custom ACP",
                        "command": ["my-agent-bin", "--acp"]
                    }
                }
            }
        }"#;
        std::fs::write(dir.path().join("providers.json"), json).unwrap();

        let loaded = load_custom_providers(Some(dir.path()));
        assert!(loaded.contains_key("zai"));
        assert!(loaded.contains_key("my-acp"));

        let zai = resolve_harness_adapter("zai", Some(dir.path()));
        assert_eq!(zai.protocol_name(), "stream_json");

        let acp = resolve_harness_adapter("my-acp", Some(dir.path()));
        assert_eq!(acp.protocol_name(), "acp");

        let agy = resolve_harness_adapter("antigravity", Some(dir.path()));
        assert_eq!(agy.protocol_name(), "acp");

        let omp = resolve_harness_adapter("omp", Some(dir.path()));
        assert_eq!(omp.protocol_name(), "rpc");
    }
}
