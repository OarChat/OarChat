//! Reactive client state for OarChat Pilot multi-agent coding orchestration (100% Pure Rust NSH).

use chrono::{Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    PilotAgentDto, PilotDiffFileDto, PilotDiffLineDto, PilotFileEntryDto,
    PilotHarnessCapabilityDto, PilotHostDto, PilotModelSpecDto, PilotOverviewResponse,
    PilotPermissionRequestDto, PilotProjectDto, PilotTerminalOutputDto, PilotThinkingOptionDto,
    PilotTimelineItemDto, PilotWorkspaceDetailResponse, PilotWorkspaceDto,
    default_mode_specs_for_provider, default_model_specs_for_provider,
};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotGroupBy {
    Project,
    Status,
    Flat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotSurface {
    Session,
    NewWorkspace,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotRightTab {
    Files,
    Changes,
    PullRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotMobileSubTab {
    Chat,
    Changes,
    Terminal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotAddProjectTab {
    Existing,
    Clone,
    NewFolder,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PilotDiscoveredFolder {
    pub name: String,
    pub path: String,
    pub display_path: String,
    pub default_branch: String,
    pub is_git: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PilotAnchorRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PilotPopoverPlacement {
    BelowStart,
    BelowEnd,
    AboveStart,
    AboveEnd,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PilotModal {
    None,
    DisplayPrefs,
    AddHost,
    CreateProject,
    ProjectPicker,
    HostPicker,
    IsolationPicker,
    ExistingWorktreePicker,
    LaunchKindPicker,
    ComposerPlusMenu,
    ModelPicker,
    ThinkingPicker,
    ModePicker,
    RefPicker,
    ImportSession,
    AddAgentPicker,
    ShareChannel {
        pilot_workspace_id: String,
    },
    ConfirmArchive {
        pilot_workspace_id: String,
        title: String,
    },
}

#[derive(Clone, Copy)]
pub struct PilotClientState {
    pub overview: Signal<Option<PilotOverviewResponse>>,
    pub detail: Signal<Option<PilotWorkspaceDetailResponse>>,
    pub active_workspace_id: Signal<Option<String>>,
    pub active_agent_id: Signal<Option<String>>,
    pub surface: Signal<PilotSurface>,
    pub group_by: Signal<PilotGroupBy>,
    pub collapsed_projects: Signal<HashSet<String>>,
    pub collapsed_dirs: Signal<HashSet<String>>,
    pub show_diff_stats_in_sidebar: Signal<bool>,
    pub host_filter_id: Signal<Option<String>>,
    pub sidebar_search: Signal<String>,
    pub right_panel_open: Signal<bool>,
    pub right_panel_width: Signal<f32>,
    pub right_tab: Signal<PilotRightTab>,
    pub selected_diff_path: Signal<Option<String>>,
    pub terminal_open: Signal<bool>,
    pub terminal_input: Signal<String>,
    pub composer_input: Signal<String>,
    pub steer_anchor: Signal<Option<(String, u32)>>,
    pub expanded_tools: Signal<HashSet<String>>,
    /// Drives native Level-4 `MobileRoute::PilotSession` on iOS/Android.
    pub mobile_session_open: Signal<bool>,
    pub mobile_sub_tab: Signal<PilotMobileSubTab>,
    pub loading: Signal<bool>,
    pub detail_loading: Signal<bool>,
    pub busy: Signal<bool>,
    pub error_msg: Signal<Option<String>>,
    pub modal: Signal<PilotModal>,
    pub popover_anchor: Signal<Option<PilotAnchorRect>>,
    pub popover_placement: Signal<PilotPopoverPlacement>,
    // Monotonic generation & sync guards
    pub hydrated_workspace_id: Signal<Option<Uuid>>,
    pub last_synced_ms: Signal<i64>,
    pub hydrate_seq: Signal<u64>,
    pub detail_seq: Signal<u64>,
    pub poller_seq: Signal<u64>,
    pub poller_active_seq: Signal<Option<u64>>,
    pub stream_seq: Signal<u64>,
    pub stream_transport: Signal<String>,
    pub focused_workspace_id: Signal<Option<String>>,
    pub device_key_id: Signal<Option<String>>,
    pub registered_device_ws: Signal<Option<Uuid>>,
    pub local_daemon_status: Signal<Option<oarchat_nshm::PilotLocalDaemonStatus>>,
    pub local_daemon_busy: Signal<bool>,
    pub local_daemon_auto_attempted: Signal<bool>,
    pub auto_paired_ws: Signal<Option<Uuid>>,
    pub local_paired_host_id: Signal<Option<String>>,
    pub local_runner_user_stopped: Signal<bool>,
    // New Workspace canvas draft signals (aligned with Paseo New Workspace screen)
    pub nw_project_id: Signal<Option<String>>,
    pub nw_host_id: Signal<Option<String>>,
    pub nw_isolation_mode: Signal<String>,
    pub nw_base_ref: Signal<String>,
    pub nw_custom_ref: Signal<String>,
    pub nw_new_branch_name: Signal<String>,
    pub nw_show_new_branch_input: Signal<bool>,
    pub nw_ref_mode: Signal<String>,
    pub nw_ref_tab: Signal<String>,
    pub nw_pr_number: Signal<Option<u32>>,
    pub nw_launch_mode: Signal<String>,
    pub nw_provider: Signal<String>,
    pub nw_model: Signal<String>,
    pub nw_thinking_option_id: Signal<Option<String>>,
    pub nw_agent_mode: Signal<String>,
    pub nw_title: Signal<String>,
    pub nw_show_title: Signal<bool>,
    pub nw_prompt: Signal<String>,
    pub nw_attached_files: Signal<Vec<String>>,
    pub nw_import_session_id: Signal<String>,
    pub nw_existing_path: Signal<String>,
    pub nw_existing_branch: Signal<String>,
    pub existing_wt_search: Signal<String>,
    pub live_project_worktrees: Signal<Option<oarchat_protocol::PilotProjectWorktreesResponse>>,
    pub live_worktrees_loading: Signal<bool>,
    pub live_worktrees_seq: Signal<u64>,
    pub model_picker_search: Signal<String>,
    pub model_picker_show_uninstalled: Signal<bool>,
    pub live_project_refs: Signal<Option<oarchat_protocol::PilotProjectRefsResponse>>,
    pub live_refs_loading: Signal<bool>,
    pub live_refs_seq: Signal<u64>,
    pub pending_offline_approvals:
        Signal<Vec<(String, oarchat_protocol::ResolvePilotPermissionRequest)>>,
    // Add-Host & Paseo-aligned Add-Project modal draft signals
    pub add_host_name: Signal<String>,
    pub created_host_token_once: Signal<Option<(String, String, String)>>,
    pub add_proj_tab: Signal<PilotAddProjectTab>,
    pub add_proj_search: Signal<String>,
    pub add_proj_clone_url: Signal<String>,
    pub add_proj_dest_dir: Signal<String>,
    pub add_proj_new_folder_name: Signal<String>,
    pub add_proj_selected_idx: Signal<usize>,
    pub discovered_folders: Signal<Vec<PilotDiscoveredFolder>>,
    pub discovered_folders_loading: Signal<bool>,
    pub add_proj_name: Signal<String>,
    pub add_proj_repo_path: Signal<String>,
    pub add_proj_branch: Signal<String>,
    pub add_proj_host_id: Signal<Option<String>>,
    // Share-Card modal draft signals
    pub share_channel_id: Signal<Option<Uuid>>,
    pub share_note: Signal<String>,
}

impl PilotClientState {
    pub fn new() -> Self {
        Self {
            overview: signal(None),
            detail: signal(None),
            active_workspace_id: signal(None),
            active_agent_id: signal(None),
            surface: signal(PilotSurface::Session),
            group_by: signal(PilotGroupBy::Project),
            collapsed_projects: signal(HashSet::new()),
            collapsed_dirs: signal(HashSet::new()),
            show_diff_stats_in_sidebar: signal(false),
            host_filter_id: signal(None),
            sidebar_search: signal(String::new()),
            right_panel_open: signal(true),
            right_panel_width: signal(360.0),
            right_tab: signal(PilotRightTab::Changes),
            selected_diff_path: signal(None),
            terminal_open: signal(false),
            terminal_input: signal(String::new()),
            composer_input: signal(String::new()),
            steer_anchor: signal(None),
            expanded_tools: signal(HashSet::new()),
            mobile_session_open: signal(false),
            mobile_sub_tab: signal(PilotMobileSubTab::Chat),
            loading: signal(false),
            detail_loading: signal(false),
            busy: signal(false),
            error_msg: signal(None),
            modal: signal(PilotModal::None),
            popover_anchor: signal(None),
            popover_placement: signal(PilotPopoverPlacement::BelowStart),
            hydrated_workspace_id: signal(None),
            last_synced_ms: signal(0),
            hydrate_seq: signal(0),
            detail_seq: signal(0),
            poller_seq: signal(0),
            poller_active_seq: signal(None),
            stream_seq: signal(0),
            stream_transport: signal("offline".to_string()),
            focused_workspace_id: signal(None),
            device_key_id: signal(None),
            registered_device_ws: signal(None),
            local_daemon_status: signal(None),
            local_daemon_busy: signal(false),
            local_daemon_auto_attempted: signal(false),
            auto_paired_ws: signal(None),
            local_paired_host_id: signal(None),
            local_runner_user_stopped: signal(false),
            nw_project_id: signal(None),
            nw_host_id: signal(None),
            nw_isolation_mode: signal("worktree".to_string()),
            nw_base_ref: signal("main".to_string()),
            nw_custom_ref: signal(String::new()),
            nw_new_branch_name: signal(String::new()),
            nw_show_new_branch_input: signal(false),
            nw_ref_mode: signal("branch_off".to_string()),
            nw_ref_tab: signal("branches".to_string()),
            nw_pr_number: signal(None),
            nw_launch_mode: signal("chat".to_string()),
            nw_provider: signal("antigravity".to_string()),
            nw_model: signal("gemini-4-neon".to_string()),
            nw_thinking_option_id: signal(Some("xhigh".to_string())),
            nw_agent_mode: signal("full-access".to_string()),
            nw_title: signal(String::new()),
            nw_show_title: signal(false),
            nw_prompt: signal(String::new()),
            nw_attached_files: signal(Vec::new()),
            nw_import_session_id: signal(String::new()),
            nw_existing_path: signal(String::new()),
            nw_existing_branch: signal(String::new()),
            existing_wt_search: signal(String::new()),
            live_project_worktrees: signal(None),
            live_worktrees_loading: signal(false),
            live_worktrees_seq: signal(0),
            model_picker_search: signal(String::new()),
            model_picker_show_uninstalled: signal(false),
            live_project_refs: signal(None),
            live_refs_loading: signal(false),
            live_refs_seq: signal(0),
            pending_offline_approvals: signal(Vec::new()),
            add_host_name: signal(String::new()),
            created_host_token_once: signal(None),
            add_proj_tab: signal(PilotAddProjectTab::Existing),
            add_proj_search: signal(String::new()),
            add_proj_clone_url: signal(String::new()),
            add_proj_dest_dir: signal(String::new()),
            add_proj_new_folder_name: signal(String::new()),
            add_proj_selected_idx: signal(0),
            discovered_folders: signal(Vec::new()),
            discovered_folders_loading: signal(false),
            add_proj_name: signal(String::new()),
            add_proj_repo_path: signal(String::new()),
            add_proj_branch: signal("main".to_string()),
            add_proj_host_id: signal(None),
            share_channel_id: signal(None),
            share_note: signal(String::new()),
        }
    }

    pub fn open_popover(
        self,
        modal: PilotModal,
        anchor: Option<PilotAnchorRect>,
        placement: PilotPopoverPlacement,
    ) {
        batch(|| {
            self.popover_anchor.set(anchor);
            self.popover_placement.set(placement);
            self.model_picker_search.set(String::new());
            self.model_picker_show_uninstalled.set(false);
            self.existing_wt_search.set(String::new());
            self.nw_custom_ref.set(String::new());
            self.modal.set(modal);
        });
    }

    pub fn open_add_project_modal(self) {
        let default_host = self.nw_host_id.get_untracked().or_else(|| {
            self.overview.with_untracked(|ov| {
                ov.as_ref().and_then(|o| {
                    o.hosts
                        .iter()
                        .find(|h| h.status == "online")
                        .or_else(|| o.hosts.first())
                        .map(|h| h.id.clone())
                })
            })
        });
        batch(|| {
            self.popover_anchor.set(None);
            self.add_proj_tab.set(PilotAddProjectTab::Existing);
            self.add_proj_search.set(String::new());
            self.add_proj_clone_url.set(String::new());
            self.add_proj_new_folder_name.set(String::new());
            self.add_proj_selected_idx.set(0);
            self.add_proj_host_id.set(default_host);
            self.modal.set(PilotModal::CreateProject);
        });
    }

    pub fn close_modal(self) {
        batch(|| {
            self.modal.set(PilotModal::None);
            self.popover_anchor.set(None);
            self.created_host_token_once.set(None);
            self.model_picker_search.set(String::new());
            self.model_picker_show_uninstalled.set(false);
            self.existing_wt_search.set(String::new());
            self.nw_custom_ref.set(String::new());
        });
    }

    pub fn open_new_workspace(self, touch: bool) {
        let (default_proj, default_host) = self.overview.with_untracked(|ov| {
            let p = ov
                .as_ref()
                .and_then(|o| o.projects.first().map(|p| p.id.clone()));
            let h = ov
                .as_ref()
                .and_then(|o| o.hosts.first().map(|h| h.id.clone()));
            (p, h)
        });
        batch(|| {
            self.modal.set(PilotModal::None);
            if self.nw_project_id.with_untracked(Option::is_none) {
                self.nw_project_id.set(default_proj);
            }
            if self.nw_host_id.with_untracked(Option::is_none) {
                self.nw_host_id.set(default_host);
            }
            self.surface.set(PilotSurface::NewWorkspace);
            if touch {
                self.mobile_session_open.set(true);
            }
        });
    }

    pub fn toggle_project_collapsed(self, project_id: &str) {
        let key = project_id.to_string();
        self.collapsed_projects.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
    }

    pub fn toggle_dir_collapsed(self, dir_path: &str) {
        let key = dir_path.to_string();
        self.collapsed_dirs.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
    }

    pub fn toggle_tool_expanded(self, item_id: &str) {
        let key = item_id.to_string();
        self.expanded_tools.update(|set| {
            if !set.remove(&key) {
                set.insert(key);
            }
        });
    }

    pub fn reset(self) {
        batch(|| {
            self.hydrate_seq.update(|n| *n = n.wrapping_add(1));
            self.detail_seq.update(|n| *n = n.wrapping_add(1));
            self.poller_seq.update(|n| *n = n.wrapping_add(1));
            self.poller_active_seq.set(None);
            self.stream_seq.update(|n| *n = n.wrapping_add(1));
            self.stream_transport.set("offline".to_string());
            self.focused_workspace_id.set(None);
            self.device_key_id.set(None);
            self.registered_device_ws.set(None);
            self.auto_paired_ws.set(None);
            self.local_paired_host_id.set(None);
            self.local_runner_user_stopped.set(false);
            self.overview.set(None);
            self.detail.set(None);
            self.active_workspace_id.set(None);
            self.active_agent_id.set(None);
            self.surface.set(PilotSurface::Session);
            self.steer_anchor.set(None);
            self.composer_input.set(String::new());
            self.terminal_input.set(String::new());
            self.mobile_session_open.set(false);
            self.mobile_sub_tab.set(PilotMobileSubTab::Chat);
            self.loading.set(false);
            self.detail_loading.set(false);
            self.busy.set(false);
            self.error_msg.set(None);
            self.modal.set(PilotModal::None);
            self.popover_anchor.set(None);
            self.created_host_token_once.set(None);
            self.hydrated_workspace_id.set(None);
            self.last_synced_ms.set(0);
            self.nw_existing_path.set(String::new());
            self.nw_existing_branch.set(String::new());
            self.nw_new_branch_name.set(String::new());
            self.nw_show_new_branch_input.set(false);
            self.existing_wt_search.set(String::new());
            self.live_project_refs.set(None);
            self.live_refs_loading.set(false);
            self.live_refs_seq.update(|n| *n = n.wrapping_add(1));
            self.live_project_worktrees.set(None);
            self.live_worktrees_loading.set(false);
            self.live_worktrees_seq.update(|n| *n = n.wrapping_add(1));
        });
    }

    pub fn clear_for_guest_downgrade(self) {
        self.reset();
    }

    pub fn seed_demo_data(self, workspace_id: Uuid) {
        let ov = build_demo_pilot_overview(workspace_id);
        let first_id = ov.workspaces.first().map(|w| w.id.clone());
        let first_detail = first_id
            .as_deref()
            .and_then(|id| build_demo_pilot_detail(&ov, id));
        let first_agent = first_detail
            .as_ref()
            .and_then(|d| d.agents.first().map(|a| a.id.clone()));
        let first_diff = first_detail
            .as_ref()
            .and_then(|d| d.diff_files.first().map(|f| f.path.clone()));
        let default_proj = ov.projects.first().map(|p| p.id.clone());
        let default_host = ov.hosts.first().map(|h| h.id.clone());

        batch(|| {
            self.overview.set(Some(ov));
            self.active_workspace_id.set(first_id);
            self.detail.set(first_detail);
            self.active_agent_id.set(first_agent);
            self.selected_diff_path.set(first_diff);
            self.nw_project_id.set(default_proj);
            self.nw_host_id.set(default_host);
            self.hydrated_workspace_id.set(Some(workspace_id));
            self.last_synced_ms.set(Utc::now().timestamp_millis());
            self.loading.set(false);
            self.detail_loading.set(false);
            self.error_msg.set(None);
        });
    }
}

impl Default for PilotClientState {
    fn default() -> Self {
        Self::new()
    }
}

pub fn build_demo_pilot_overview(workspace_id: Uuid) -> PilotOverviewResponse {
    let now = Utc::now();
    let mk_think = |id: &str, label: &str, desc: &str, is_default: bool| PilotThinkingOptionDto {
        id: id.to_string(),
        label: label.to_string(),
        description: desc.to_string(),
        is_default,
    };
    let agy_models = vec![
        PilotModelSpecDto {
            id: "gemini-4-neon".to_string(),
            label: "Gemini Neon".to_string(),
            is_default: true,
            context_label: None,
            thinking_options: vec![
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("medium", "Medium", "Balanced reasoning", false),
                mk_think("high", "High", "Deeper reasoning", false),
                mk_think("xhigh", "Extra", "Maximum reasoning effort", true),
            ],
            default_thinking_option_id: Some("xhigh".to_string()),
        },
        PilotModelSpecDto {
            id: "gemini-4-carbon".to_string(),
            label: "Gemini Carbon".to_string(),
            is_default: false,
            context_label: None,
            thinking_options: vec![
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("medium", "Medium", "Balanced reasoning", false),
                mk_think("high", "High", "Deeper reasoning", true),
            ],
            default_thinking_option_id: Some("high".to_string()),
        },
        PilotModelSpecDto {
            id: "gemini-helium".to_string(),
            label: "Gemini Helium".to_string(),
            is_default: false,
            context_label: None,
            thinking_options: vec![
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("medium", "Medium", "Balanced reasoning", false),
                mk_think("high", "High", "Deeper reasoning", true),
                mk_think("xhigh", "Extra", "Maximum reasoning effort", false),
            ],
            default_thinking_option_id: Some("high".to_string()),
        },
        PilotModelSpecDto {
            id: "gemini-pro-orchestrator-neon".to_string(),
            label: "Orchestrator (Neon)".to_string(),
            is_default: false,
            context_label: None,
            thinking_options: Vec::new(),
            default_thinking_option_id: None,
        },
        PilotModelSpecDto {
            id: "claude-opus-5-5".to_string(),
            label: "Claude Opus 5.5".to_string(),
            is_default: false,
            context_label: None,
            thinking_options: vec![
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("medium", "Medium", "Balanced reasoning", true),
                mk_think("high", "High", "Deeper reasoning", false),
            ],
            default_thinking_option_id: Some("medium".to_string()),
        },
    ];
    let pi_models = vec![
        PilotModelSpecDto {
            id: "magpie/opencode-go/deepseek/deepseek-v4.1-flash".to_string(),
            label: "DeepSeek V4.1 Flash · OpenCode Go".to_string(),
            is_default: true,
            context_label: Some("1M".to_string()),
            thinking_options: vec![
                mk_think("off", "Off", "No extra reasoning", false),
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("high", "High", "Deeper reasoning", true),
                mk_think("max", "Max", "Extreme reasoning", false),
            ],
            default_thinking_option_id: Some("high".to_string()),
        },
        PilotModelSpecDto {
            id: "magpie/llamacpp/qwen4-35b-a3b-uncensored".to_string(),
            label: "Qwen4-35B-A3B Local (llama.cpp)".to_string(),
            is_default: false,
            context_label: Some("524.3K".to_string()),
            thinking_options: vec![
                mk_think("off", "Off", "No extra reasoning", false),
                mk_think("low", "Low", "Faster reasoning", false),
                mk_think("medium", "Medium", "Balanced reasoning", true),
                mk_think("high", "High", "Deeper reasoning", false),
            ],
            default_thinking_option_id: Some("medium".to_string()),
        },
    ];
    let agy_modes = vec![
        "default".to_string(),
        "accept-edits".to_string(),
        "auto".to_string(),
        "plan".to_string(),
        "full-access".to_string(),
    ];
    let claude_models = vec![
        "claude-opus-4-6".to_string(),
        "claude-sonnet-4-6".to_string(),
    ];
    let claude_modes = vec![
        "default".to_string(),
        "accept-edits".to_string(),
        "plan".to_string(),
        "full-access".to_string(),
    ];
    let codex_models = vec!["gpt-5.4".to_string(), "gpt-5.3-codex".to_string()];
    let codex_modes = vec![
        "default".to_string(),
        "auto".to_string(),
        "plan".to_string(),
        "full-access".to_string(),
    ];

    let harnesses_full = vec![
        PilotHarnessCapabilityDto {
            provider_id: "antigravity".to_string(),
            display_name: "Antigravity".to_string(),
            protocol: "acp".to_string(),
            available: true,
            version: Some("1.6.6".to_string()),
            default_model: Some("gemini-4-neon".to_string()),
            models: agy_models.iter().map(|m| m.id.clone()).collect(),
            modes: agy_modes.clone(),
            model_specs: agy_models,
            mode_specs: default_mode_specs_for_provider("antigravity", &agy_modes),
        },
        PilotHarnessCapabilityDto {
            provider_id: "claude".to_string(),
            display_name: "Claude Code".to_string(),
            protocol: "stream_json".to_string(),
            available: true,
            version: Some("2.1.40".to_string()),
            default_model: Some("claude-opus-4-6".to_string()),
            model_specs: default_model_specs_for_provider(
                "claude",
                Some("claude-opus-4-6"),
                &claude_models,
            ),
            mode_specs: default_mode_specs_for_provider("claude", &claude_modes),
            models: claude_models,
            modes: claude_modes,
        },
        PilotHarnessCapabilityDto {
            provider_id: "codex".to_string(),
            display_name: "Codex".to_string(),
            protocol: "app_server".to_string(),
            available: true,
            version: Some("0.114.0".to_string()),
            default_model: Some("gpt-5.4".to_string()),
            model_specs: default_model_specs_for_provider("codex", Some("gpt-5.4"), &codex_models),
            mode_specs: default_mode_specs_for_provider("codex", &codex_modes),
            models: codex_models,
            modes: codex_modes,
        },
        PilotHarnessCapabilityDto {
            provider_id: "pi".to_string(),
            display_name: "Pi".to_string(),
            protocol: "rpc".to_string(),
            available: true,
            version: Some("1.12.0".to_string()),
            default_model: Some("magpie/opencode-go/deepseek/deepseek-v4.1-flash".to_string()),
            models: pi_models.iter().map(|m| m.id.clone()).collect(),
            modes: Vec::new(),
            model_specs: pi_models,
            mode_specs: Vec::new(),
        },
    ];

    let hosts = vec![
        PilotHostDto {
            id: "phost-mbp-local".to_string(),
            workspace_id,
            name: "MacBook Pro".to_string(),
            os_name: "macos".to_string(),
            arch: "aarch64".to_string(),
            runner_version: "0.1.0".to_string(),
            status: "online".to_string(),
            transport_kind: "uds_local".to_string(),
            latency_ms: Some(0.4),
            active_workspaces: 3,
            harnesses: harnesses_full.clone(),
            uds_path: Some("/tmp/oarchat-runner.sock".to_string()),
            runner_x25519_pubkey_b64: None,
            is_local_auto: true,
            last_seen_at: Some(now - Duration::seconds(2)),
            created_at: now - Duration::days(12),
        },
        PilotHostDto {
            id: "phost-devbox-eu".to_string(),
            workspace_id,
            name: "devbox-eu".to_string(),
            os_name: "linux".to_string(),
            arch: "x86_64".to_string(),
            runner_version: "0.1.0".to_string(),
            status: "online".to_string(),
            transport_kind: "ws_relay".to_string(),
            latency_ms: Some(18.0),
            active_workspaces: 2,
            harnesses: harnesses_full,
            uds_path: None,
            runner_x25519_pubkey_b64: None,
            is_local_auto: false,
            last_seen_at: Some(now - Duration::seconds(5)),
            created_at: now - Duration::days(20),
        },
    ];

    let projects = vec![
        PilotProjectDto {
            id: "pproj-oarchat".to_string(),
            workspace_id,
            host_id: Some("phost-mbp-local".to_string()),
            name: "OarChat".to_string(),
            repo_path: "/repos/oarchat".to_string(),
            icon_badge: "OC".to_string(),
            accent_kind: "ink".to_string(),
            default_branch: "main".to_string(),
            active_workspace_count: 3,
            created_at: now - Duration::days(10),
        },
        PilotProjectDto {
            id: "pproj-opennavo".to_string(),
            workspace_id,
            host_id: Some("phost-devbox-eu".to_string()),
            name: "OpenNavo".to_string(),
            repo_path: "/repos/opennavo".to_string(),
            icon_badge: "ON".to_string(),
            accent_kind: "amber".to_string(),
            default_branch: "main".to_string(),
            active_workspace_count: 1,
            created_at: now - Duration::days(8),
        },
        PilotProjectDto {
            id: "pproj-linuxspeed".to_string(),
            workspace_id,
            host_id: Some("phost-devbox-eu".to_string()),
            name: "Linuxspeed".to_string(),
            repo_path: "/repos/linuxspeed".to_string(),
            icon_badge: "LS".to_string(),
            accent_kind: "sage".to_string(),
            default_branch: "main".to_string(),
            active_workspace_count: 1,
            created_at: now - Duration::days(5),
        },
    ];

    let workspaces = vec![
        PilotWorkspaceDto {
            id: "pws-ws-reconnect".to_string(),
            workspace_id,
            project_id: Some("pproj-oarchat".to_string()),
            project_name: Some("OarChat".to_string()),
            host_id: Some("phost-mbp-local".to_string()),
            host_name: "MacBook Pro".to_string(),
            title: "Fix issue 491: ws reconnect race condition".to_string(),
            branch: "fix/ws-reconnect-race".to_string(),
            base_ref: "main".to_string(),
            isolation_mode: "worktree".to_string(),
            ref_mode: "branch_off".to_string(),
            launch_mode: "chat".to_string(),
            worktree_path: "/repos/worktrees/oarchat/fix-ws-reconnect".to_string(),
            status: "needs_input".to_string(),
            provider: "claude".to_string(),
            model: "claude-opus-4-6".to_string(),
            agent_mode: "acceptEdits".to_string(),
            pinned: true,
            unread: true,
            pr_number: Some(491),
            pr_status: Some("open".to_string()),
            ci_status: Some("passed".to_string()),
            additions: 142,
            deletions: 38,
            context_used_pct: 46.0,
            active_agent_count: 1,
            pending_permission_count: 1,
            updated_at: now - Duration::minutes(4),
            created_at: now - Duration::hours(2),
        },
        PilotWorkspaceDto {
            id: "pws-pilot-relay".to_string(),
            workspace_id,
            project_id: Some("pproj-oarchat".to_string()),
            project_name: Some("OarChat".to_string()),
            host_id: Some("phost-mbp-local".to_string()),
            host_name: "MacBook Pro".to_string(),
            title: "OarChat Pilot E2EE blind relay".to_string(),
            branch: "feat/pilot-e2ee-relay".to_string(),
            base_ref: "main".to_string(),
            isolation_mode: "worktree".to_string(),
            ref_mode: "branch_off".to_string(),
            launch_mode: "chat".to_string(),
            worktree_path: "/repos/worktrees/oarchat/pilot-relay".to_string(),
            status: "working".to_string(),
            provider: "codex".to_string(),
            model: "gpt-5.4".to_string(),
            agent_mode: "auto".to_string(),
            pinned: false,
            unread: false,
            pr_number: Some(493),
            pr_status: Some("open".to_string()),
            ci_status: Some("running".to_string()),
            additions: 286,
            deletions: 41,
            context_used_pct: 31.0,
            active_agent_count: 2,
            pending_permission_count: 0,
            updated_at: now - Duration::minutes(12),
            created_at: now - Duration::hours(3),
        },
        PilotWorkspaceDto {
            id: "pws-mobile-glass".to_string(),
            workspace_id,
            project_id: Some("pproj-oarchat".to_string()),
            project_name: Some("OarChat".to_string()),
            host_id: Some("phost-mbp-local".to_string()),
            host_name: "MacBook Pro".to_string(),
            title: "Mobile Liquid Glass nav pill".to_string(),
            branch: "feat/mobile-glass-pill".to_string(),
            base_ref: "main".to_string(),
            isolation_mode: "worktree".to_string(),
            ref_mode: "checkout".to_string(),
            launch_mode: "chat".to_string(),
            worktree_path: "/repos/worktrees/oarchat/mobile-glass".to_string(),
            status: "review".to_string(),
            provider: "codex".to_string(),
            model: "gpt-5.4".to_string(),
            agent_mode: "plan".to_string(),
            pinned: false,
            unread: false,
            pr_number: Some(482),
            pr_status: Some("merged".to_string()),
            ci_status: Some("passed".to_string()),
            additions: 94,
            deletions: 19,
            context_used_pct: 22.0,
            active_agent_count: 0,
            pending_permission_count: 0,
            updated_at: now - Duration::minutes(28),
            created_at: now - Duration::hours(5),
        },
        PilotWorkspaceDto {
            id: "pws-opennavo-crawler".to_string(),
            workspace_id,
            project_id: Some("pproj-opennavo".to_string()),
            project_name: Some("OpenNavo".to_string()),
            host_id: Some("phost-devbox-eu".to_string()),
            host_name: "devbox-eu".to_string(),
            title: "Incremental sitemap diff indexer".to_string(),
            branch: "feat/sitemap-diff".to_string(),
            base_ref: "main".to_string(),
            isolation_mode: "worktree".to_string(),
            ref_mode: "branch_off".to_string(),
            launch_mode: "chat".to_string(),
            worktree_path: "/repos/worktrees/opennavo/sitemap-diff".to_string(),
            status: "working".to_string(),
            provider: "pi".to_string(),
            model: "default".to_string(),
            agent_mode: "medium".to_string(),
            pinned: false,
            unread: false,
            pr_number: Some(28),
            pr_status: Some("open".to_string()),
            ci_status: Some("passed".to_string()),
            additions: 118,
            deletions: 24,
            context_used_pct: 38.0,
            active_agent_count: 1,
            pending_permission_count: 0,
            updated_at: now - Duration::minutes(19),
            created_at: now - Duration::hours(4),
        },
        PilotWorkspaceDto {
            id: "pws-linuxspeed-bench".to_string(),
            workspace_id,
            project_id: Some("pproj-linuxspeed".to_string()),
            project_name: Some("Linuxspeed".to_string()),
            host_id: Some("phost-devbox-eu".to_string()),
            host_name: "devbox-eu".to_string(),
            title: "TCP BBRv3 throughput profiler".to_string(),
            branch: "feat/bbr3-profiler".to_string(),
            base_ref: "main".to_string(),
            isolation_mode: "local".to_string(),
            ref_mode: "checkout".to_string(),
            launch_mode: "terminal".to_string(),
            worktree_path: "/repos/linuxspeed".to_string(),
            status: "idle".to_string(),
            provider: "claude".to_string(),
            model: "claude-sonnet-4-6".to_string(),
            agent_mode: "default".to_string(),
            pinned: false,
            unread: false,
            pr_number: None,
            pr_status: None,
            ci_status: None,
            additions: 44,
            deletions: 6,
            context_used_pct: 14.0,
            active_agent_count: 0,
            pending_permission_count: 0,
            updated_at: now - Duration::hours(2),
            created_at: now - Duration::hours(6),
        },
    ];

    PilotOverviewResponse {
        hosts,
        projects,
        workspaces,
        active_working_count: 2,
        pending_permission_count: 1,
        total_additions: 684,
        total_deletions: 128,
        usage_label: "Claude / Codex 5h".to_string(),
        usage_pct: 38.0,
        runner_ws_url: "wss://localhost:8080/v1/pilot/ws/runner".to_string(),
        synced_at: now,
    }
}

pub fn build_demo_pilot_detail(
    ov: &PilotOverviewResponse,
    pilot_ws_id: &str,
) -> Option<PilotWorkspaceDetailResponse> {
    let ws = ov.workspaces.iter().find(|w| w.id == pilot_ws_id)?.clone();
    let now = Utc::now();
    let agents = vec![
        PilotAgentDto {
            id: format!("pagent-1-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            provider: ws.provider.clone(),
            model: ws.model.clone(),
            agent_mode: ws.agent_mode.clone(),
            status: ws.status.clone(),
            title: ws.provider.clone(),
            context_used_pct: ws.context_used_pct,
            worked_secs: 108,
            started_at: now - Duration::minutes(12),
            updated_at: now - Duration::seconds(18),
        },
        PilotAgentDto {
            id: format!("pagent-2-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            provider: if ws.provider == "codex" {
                "claude".to_string()
            } else {
                "codex".to_string()
            },
            model: if ws.provider == "codex" {
                "claude-opus-4-6".to_string()
            } else {
                "gpt-5.4".to_string()
            },
            agent_mode: "plan".to_string(),
            status: "idle".to_string(),
            title: "Reviewer".to_string(),
            context_used_pct: 19.0,
            worked_secs: 42,
            started_at: now - Duration::minutes(8),
            updated_at: now - Duration::minutes(3),
        },
    ];

    let mut permissions = Vec::new();
    let perm_id = format!("perm-push-{}", ws.id);
    if ws.pending_permission_count > 0 {
        permissions.push(PilotPermissionRequestDto {
            id: perm_id.clone(),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            tool_name: "Shell".to_string(),
            command_preview: format!("git push -u origin {}", ws.branch),
            command_sha256: "8d969eef6ecad3c29a3a629280e686cf0c3f5d5a86aff3ca12020c923adc6c92"
                .to_string(),
            cwd: ws.worktree_path.clone(),
            risk_level: "high".to_string(),
            status: "pending".to_string(),
            nonce: format!("nonce-{}", ws.id),
            expires_at: now + Duration::minutes(10),
            created_at: now - Duration::minutes(1),
            resolved_at: None,
            resolved_by_device: None,
        });
    }

    let mut timeline = vec![
        PilotTimelineItemDto {
            id: format!("ev-1-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            seq: 1,
            kind: "user".to_string(),
            role_label: Some("User".to_string()),
            content: format!(
                "Investigate '{}' on branch {} and add a focused regression test.",
                ws.title, ws.branch
            ),
            tool_name: None,
            tool_command: None,
            tool_status: None,
            tool_duration_ms: None,
            permission_id: None,
            file_path: None,
            line_number: None,
            created_at: now - Duration::minutes(6),
        },
        PilotTimelineItemDto {
            id: format!("ev-2-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            seq: 2,
            kind: "tool_trace".to_string(),
            role_label: None,
            content: "Inspected websocket reconnect epoch handling across 3 files".to_string(),
            tool_name: Some("Read".to_string()),
            tool_command: Some("backend/src/realtime.rs:140-260".to_string()),
            tool_status: Some("ok".to_string()),
            tool_duration_ms: Some(112),
            permission_id: None,
            file_path: Some("backend/src/realtime.rs".to_string()),
            line_number: Some(140),
            created_at: now - Duration::minutes(5),
        },
        PilotTimelineItemDto {
            id: format!("ev-3-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            seq: 3,
            kind: "tool_trace".to_string(),
            role_label: None,
            content: "All 18 scoped tests passed in 1.4s".to_string(),
            tool_name: Some("Shell".to_string()),
            tool_command: Some(
                "cargo test -p oarchat-server --lib pubsub_detects_half_open".to_string(),
            ),
            tool_status: Some("ok".to_string()),
            tool_duration_ms: Some(1420),
            permission_id: None,
            file_path: None,
            line_number: None,
            created_at: now - Duration::minutes(2),
        },
        PilotTimelineItemDto {
            id: format!("ev-4-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            seq: 4,
            kind: "assistant".to_string(),
            role_label: Some(ws.provider.clone()),
            content: "Added a monotonic reconnect_epoch counter so stale half-open sockets cannot clear a freshly reconnected session's subscription map. Scoped backend tests and oarchat-design-guard are green.".to_string(),
            tool_name: None,
            tool_command: None,
            tool_status: None,
            tool_duration_ms: None,
            permission_id: None,
            file_path: None,
            line_number: None,
            created_at: now - Duration::minutes(1),
        },
    ];

    if !permissions.is_empty() {
        timeline.push(PilotTimelineItemDto {
            id: format!("ev-5-{}", ws.id),
            pilot_workspace_id: ws.id.clone(),
            agent_id: Some(agents[0].id.clone()),
            seq: 5,
            kind: "permission".to_string(),
            role_label: Some("PermissionGate".to_string()),
            content: format!("git push -u origin {}", ws.branch),
            tool_name: Some("Shell".to_string()),
            tool_command: Some(format!("git push -u origin {}", ws.branch)),
            tool_status: Some("pending".to_string()),
            tool_duration_ms: None,
            permission_id: Some(perm_id),
            file_path: None,
            line_number: None,
            created_at: now - Duration::seconds(40),
        });
    }

    let diff_files = vec![
        PilotDiffFileDto {
            path: "backend/src/realtime.rs".to_string(),
            status: "modified".to_string(),
            additions: 18,
            deletions: 4,
            lines: vec![
                PilotDiffLineDto {
                    kind: "hunk".to_string(),
                    old_line: None,
                    new_line: None,
                    text: "@@ -182,7 +182,11 @@ impl RealtimeRegistry {".to_string(),
                },
                PilotDiffLineDto {
                    kind: "ctx".to_string(),
                    old_line: Some(182),
                    new_line: Some(182),
                    text: "    pub fn unregister(&self, session_id: Uuid, epoch: u64) {".to_string(),
                },
                PilotDiffLineDto {
                    kind: "del".to_string(),
                    old_line: Some(183),
                    new_line: None,
                    text: "        self.sessions.lock().remove(&session_id);".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(183),
                    text: "        let mut map = self.sessions.lock();".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(184),
                    text: "        if map.get(&session_id).is_some_and(|s| s.epoch == epoch) {"
                        .to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(185),
                    text: "            map.remove(&session_id);".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(186),
                    text: "        }".to_string(),
                },
                PilotDiffLineDto {
                    kind: "ctx".to_string(),
                    old_line: Some(184),
                    new_line: Some(187),
                    text: "    }".to_string(),
                },
            ],
        },
        PilotDiffFileDto {
            path: "crates/oarchat-runner/src/crypto.rs".to_string(),
            status: "added".to_string(),
            additions: 124,
            deletions: 0,
            lines: vec![
                PilotDiffLineDto {
                    kind: "hunk".to_string(),
                    old_line: None,
                    new_line: None,
                    text: "@@ -0,0 +1,4 @@".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(1),
                    text: "pub fn verify_and_consume(&mut self, approval: &PilotSignedApprovalDto) -> Result<()> {".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(2),
                    text: "    let verifier = UnparsedPublicKey::new(&ED25519, trusted_pub);".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(3),
                    text: "    verifier.verify(&approval.signing_bytes(), &sig_bytes)?;".to_string(),
                },
                PilotDiffLineDto {
                    kind: "add".to_string(),
                    old_line: None,
                    new_line: Some(4),
                    text: "}".to_string(),
                },
            ],
        },
    ];

    let files = vec![
        PilotFileEntryDto {
            path: "backend/src/realtime.rs".to_string(),
            is_dir: false,
            size_bytes: Some(14_820),
            git_status: Some("M".to_string()),
        },
        PilotFileEntryDto {
            path: "crates/oarchat-runner/src/crypto.rs".to_string(),
            is_dir: false,
            size_bytes: Some(6_140),
            git_status: Some("A".to_string()),
        },
        PilotFileEntryDto {
            path: "crates/oarchat-protocol/src/pilot.rs".to_string(),
            is_dir: false,
            size_bytes: Some(12_410),
            git_status: Some("A".to_string()),
        },
    ];

    let terminal_tail = vec![
        PilotTerminalOutputDto {
            stream: "system".to_string(),
            data: format!("$ cd {} && git status -sb", ws.worktree_path),
            ts: now - Duration::minutes(2),
        },
        PilotTerminalOutputDto {
            stream: "stdout".to_string(),
            data: format!("## {}...origin/{}", ws.branch, ws.base_ref),
            ts: now - Duration::minutes(2),
        },
        PilotTerminalOutputDto {
            stream: "stdout".to_string(),
            data: " M backend/src/realtime.rs\n A crates/oarchat-runner/src/crypto.rs".to_string(),
            ts: now - Duration::minutes(2),
        },
    ];

    Some(PilotWorkspaceDetailResponse {
        workspace: ws,
        agents,
        timeline,
        permissions,
        diff_files,
        files,
        terminal_tail,
    })
}
