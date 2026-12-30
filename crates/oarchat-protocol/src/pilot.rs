use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const PILOT_APPROVAL_SIGNING_DOMAIN: &str = "oarchat.pilot.approval.v1";

dto! {
    /// Selectable reasoning / thinking effort tier exposed by a model (aligned with Paseo).
    struct PilotThinkingOptionDto [PartialEq, Eq] {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        description: String,
        #[serde(default)]
        is_default: bool,
    }

    /// Rich model descriptor reported by a connected `oarchat-runner` for an installed harness.
    struct PilotModelSpecDto [PartialEq, Eq] {
        id: String,
        label: String,
        #[serde(default)]
        is_default: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        context_label: Option<String>,
        #[serde(default)]
        thinking_options: Vec<PilotThinkingOptionDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_thinking_option_id: Option<String>,
    }

    /// Rich permission / execution mode descriptor reported for a harness (aligned with Paseo).
    struct PilotModeSpecDto [PartialEq, Eq] {
        id: String,
        label: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        description: String,
        /// `"shield"` | `"shield_plus"` | `"shield_alert"` | `"shield_plan"` | `"shield_off"`
        #[serde(default, skip_serializing_if = "String::is_empty")]
        icon: String,
        /// `"safe"` | `"moderate"` | `"dangerous"`
        #[serde(default, skip_serializing_if = "String::is_empty")]
        permission_tier: String,
        #[serde(default)]
        is_unattended: bool,
    }

    /// Capability manifest reported by a connected `oarchat-runner` for an installed coding harness.
    struct PilotHarnessCapabilityDto [PartialEq] {
        /// `"claude"` | `"codex"` | `"pi"` | `"opencode"` | `"acp"`
        provider_id: String,
        display_name: String,
        /// `"stream_json"` | `"app_server"` | `"rpc"` | `"acp"`
        protocol: String,
        available: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        version: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_model: Option<String>,
        #[serde(default)]
        models: Vec<String>,
        #[serde(default)]
        modes: Vec<String>,
        /// Real models discovered on the host with their per-model thinking/effort options.
        #[serde(default)]
        model_specs: Vec<PilotModelSpecDto>,
        /// Real human-readable permission modes supported by this provider (empty when provider has none, e.g. Pi).
        #[serde(default)]
        mode_specs: Vec<PilotModeSpecDto>,
    }

    /// A developer workstation, Mac Studio, Linux devbox, or remote box running `oarchat-runner`.
    struct PilotHostDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        name: String,
        #[serde(default)]
        os_name: String,
        #[serde(default)]
        arch: String,
        #[serde(default)]
        runner_version: String,
        /// `"online"` | `"offline"` | `"pending"`
        status: String,
        /// `"uds_local"` | `"ws_relay"` | `"pending"`
        #[serde(default)]
        transport_kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        latency_ms: Option<f64>,
        #[serde(default)]
        active_workspaces: u32,
        #[serde(default)]
        harnesses: Vec<PilotHarnessCapabilityDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        uds_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runner_x25519_pubkey_b64: Option<String>,
        #[serde(default)]
        is_local_auto: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        last_seen_at: Option<DateTime<Utc>>,
        created_at: DateTime<Utc>,
    }

    struct CreatePilotHostRequest [PartialEq] {
        name: String,
        #[serde(default)]
        os_name: Option<String>,
        #[serde(default)]
        arch: Option<String>,
    }

    struct CreatePilotHostResponse [PartialEq] {
        host: PilotHostDto,
        /// Shown once on host registration or rotation (`ocp_live_*`).
        runner_token: String,
        runner_ws_url: String,
    }

    /// Zero-friction desktop auto-pairing request for the current local computer.
    struct AutoPairPilotHostRequest [PartialEq] {
        machine_fingerprint: String,
        name: String,
        #[serde(default)]
        os_name: Option<String>,
        #[serde(default)]
        arch: Option<String>,
        /// True when the local machine already persists a runner token for this workspace;
        /// backend avoids rotating the active token unless `force_rotate` is true.
        #[serde(default)]
        has_local_token: bool,
        #[serde(default)]
        force_rotate: bool,
    }

    struct AutoPairPilotHostResponse [PartialEq] {
        host: PilotHostDto,
        /// Present on first pairing or token rotation (`ocp_live_*`); `None` when reusing an existing local token.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        runner_token: Option<String>,
        runner_ws_url: String,
        already_paired: bool,
    }

    struct RotatePilotHostTokenResponse [PartialEq] {
        host_id: String,
        runner_token: String,
        runner_ws_url: String,
    }

    struct PilotHostHeartbeatRequest [PartialEq] {
        #[serde(default)]
        runner_version: String,
        #[serde(default)]
        os_name: Option<String>,
        #[serde(default)]
        arch: Option<String>,
        #[serde(default)]
        transport_kind: Option<String>,
        #[serde(default)]
        latency_ms: Option<f64>,
        #[serde(default)]
        uds_path: Option<String>,
        #[serde(default)]
        runner_x25519_pubkey_b64: Option<String>,
        #[serde(default)]
        active_workspaces: u32,
        #[serde(default)]
        harnesses: Vec<PilotHarnessCapabilityDto>,
    }

    struct PilotHostHeartbeatResponse [PartialEq] {
        ok: bool,
        host_id: String,
        server_time: DateTime<Utc>,
        next_interval_secs: u32,
    }

    /// A repository/project container that groups Pilot workspaces (Project-first sidebar).
    struct PilotProjectDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        name: String,
        repo_path: String,
        /// Short 1-2 char badge or mark shown in the project leading square.
        #[serde(default)]
        icon_badge: String,
        /// `"ink"` | `"sage"` | `"amber"` | `"violet"` | `"slate"`
        #[serde(default)]
        accent_kind: String,
        #[serde(default)]
        default_branch: String,
        #[serde(default)]
        active_workspace_count: u32,
        created_at: DateTime<Utc>,
    }

    struct CreatePilotProjectRequest [PartialEq] {
        name: String,
        repo_path: String,
        #[serde(default)]
        host_id: Option<String>,
        #[serde(default)]
        icon_badge: Option<String>,
        #[serde(default)]
        accent_kind: Option<String>,
        #[serde(default)]
        default_branch: Option<String>,
    }

    /// A Git worktree / local folder coding task workspace orchestrated by Pilot.
    struct PilotWorkspaceDto [PartialEq] {
        id: String,
        workspace_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_id: Option<String>,
        #[serde(default)]
        host_name: String,
        title: String,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        base_ref: String,
        /// `"worktree"` | `"local"` | `"existing"`
        #[serde(default)]
        isolation_mode: String,
        /// `"branch_off"` | `"checkout"`
        #[serde(default)]
        ref_mode: String,
        /// `"chat"` | `"terminal"`
        #[serde(default)]
        launch_mode: String,
        #[serde(default)]
        worktree_path: String,
        /// `"working"` | `"needs_input"` | `"review"` | `"idle"` | `"done"` | `"archived"`
        status: String,
        #[serde(default)]
        provider: String,
        #[serde(default)]
        model: String,
        #[serde(default)]
        agent_mode: String,
        #[serde(default)]
        pinned: bool,
        #[serde(default)]
        unread: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_number: Option<u32>,
        /// `"open"` | `"merged"` | `"draft"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_status: Option<String>,
        /// `"passed"` | `"running"` | `"failed"` | `"none"`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ci_status: Option<String>,
        #[serde(default)]
        additions: u32,
        #[serde(default)]
        deletions: u32,
        #[serde(default)]
        context_used_pct: f64,
        #[serde(default)]
        active_agent_count: u32,
        #[serde(default)]
        pending_permission_count: u32,
        updated_at: DateTime<Utc>,
        created_at: DateTime<Utc>,
    }

    struct CreatePilotWorkspaceRequest [PartialEq] {
        #[serde(default)]
        project_id: Option<String>,
        #[serde(default)]
        host_id: Option<String>,
        title: String,
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        base_ref: Option<String>,
        /// `"worktree"` | `"local"` | `"existing"`
        #[serde(default)]
        isolation_mode: Option<String>,
        /// Existing Git worktree or directory path on the host when `isolation_mode == "existing"`.
        #[serde(default)]
        existing_worktree_path: Option<String>,
        /// `"branch_off"` | `"checkout"`
        #[serde(default)]
        ref_mode: Option<String>,
        #[serde(default)]
        pr_number: Option<u32>,
        /// `"chat"` | `"terminal"`
        #[serde(default)]
        launch_mode: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        thinking_option_id: Option<String>,
        #[serde(default)]
        agent_mode: Option<String>,
        #[serde(default)]
        initial_prompt: Option<String>,
        #[serde(default)]
        import_session_id: Option<String>,
    }

    struct UpdatePilotWorkspaceRequest [PartialEq] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pinned: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        unread: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u32>,
    }

    struct PilotAgentDto [PartialEq] {
        id: String,
        pilot_workspace_id: String,
        provider: String,
        model: String,
        agent_mode: String,
        /// `"working"` | `"needs_input"` | `"idle"` | `"done"` | `"error"`
        status: String,
        title: String,
        #[serde(default)]
        context_used_pct: f64,
        #[serde(default)]
        worked_secs: u64,
        started_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    struct PilotTimelineItemDto [PartialEq] {
        id: String,
        pilot_workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        seq: i64,
        /// `"user"` | `"assistant"` | `"tool_trace"` | `"permission"` | `"system"` | `"steer"`
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role_label: Option<String>,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_command: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tool_duration_ms: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        permission_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line_number: Option<u32>,
        created_at: DateTime<Utc>,
    }

    struct SendPilotPromptRequest [PartialEq] {
        #[serde(default)]
        agent_id: Option<String>,
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        thinking_option_id: Option<String>,
        #[serde(default)]
        agent_mode: Option<String>,
        prompt: String,
        #[serde(default)]
        steer_file_path: Option<String>,
        #[serde(default)]
        steer_line: Option<u32>,
    }

    struct CreatePilotAgentRequest [PartialEq] {
        #[serde(default)]
        provider: Option<String>,
        #[serde(default)]
        model: Option<String>,
        #[serde(default)]
        thinking_option_id: Option<String>,
        #[serde(default)]
        agent_mode: Option<String>,
        #[serde(default)]
        title: Option<String>,
    }

    struct PilotPermissionRequestDto [PartialEq] {
        id: String,
        pilot_workspace_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent_id: Option<String>,
        tool_name: String,
        command_preview: String,
        command_sha256: String,
        cwd: String,
        /// `"high"` | `"medium"` | `"low"`
        risk_level: String,
        /// `"pending"` | `"approved"` | `"denied"` | `"expired"`
        status: String,
        nonce: String,
        expires_at: DateTime<Utc>,
        created_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_at: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        resolved_by_device: Option<String>,
    }

    /// Client-side Ed25519 signature over the canonical approval payload.
    /// Verified independently by `oarchat-runner` before releasing tool execution.
    struct PilotSignedApprovalDto [PartialEq] {
        permission_id: String,
        /// `"allow"` | `"allow_session"` | `"deny"`
        decision: String,
        command_sha256: String,
        cwd: String,
        nonce: String,
        expires_at_unix: i64,
        signer_device_id: String,
        signer_pubkey_b64: String,
        signature_b64: String,
    }

    struct ResolvePilotPermissionRequest [PartialEq] {
        /// `"allow"` | `"allow_session"` | `"deny"`
        decision: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signed_approval: Option<PilotSignedApprovalDto>,
    }

    struct PilotDeviceKeyDto [PartialEq] {
        id: String,
        user_id: Uuid,
        device_label: String,
        ed25519_pubkey_b64: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        x25519_pubkey_b64: Option<String>,
        created_at: DateTime<Utc>,
    }

    struct RegisterPilotDeviceKeyRequest [PartialEq] {
        device_label: String,
        ed25519_pubkey_b64: String,
        #[serde(default)]
        x25519_pubkey_b64: Option<String>,
    }

    /// Detailed Git branch metadata reported by `oarchat-runner` for RefPicker grouping and
    /// worktree conflict prevention.
    struct PilotBranchRefDto [PartialEq, Eq] {
        name: String,
        #[serde(default)]
        is_remote: bool,
        #[serde(default)]
        is_default: bool,
        #[serde(default)]
        head_sha: String,
        #[serde(default)]
        updated_at: String,
        /// Tilde-abbreviated worktree path if this branch is already checked out in a worktree.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked_out_worktree: Option<String>,
        /// Full disk path of the worktree occupying this branch (for 1-click switch to Existing Worktree).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        checked_out_path: Option<String>,
    }

    struct PilotPrRefDto [PartialEq, Eq] {
        number: u32,
        branch: String,
        title: String,
        #[serde(default)]
        base_branch: String,
        #[serde(default)]
        author: String,
        #[serde(default)]
        is_draft: bool,
        #[serde(default)]
        updated_at: String,
    }

    struct PilotProjectRefsResponse [Default, PartialEq, Eq] {
        #[serde(default)]
        default_branch: String,
        #[serde(default)]
        branches: Vec<String>,
        #[serde(default)]
        branch_details: Vec<PilotBranchRefDto>,
        #[serde(default)]
        prs: Vec<PilotPrRefDto>,
        /// True when `gh` CLI succeeded in querying open PRs on the host.
        #[serde(default)]
        gh_available: bool,
    }

    /// A Git worktree discovered on a connected `oarchat-runner` via `git worktree list --porcelain`.
    struct PilotWorktreeEntryDto [PartialEq, Eq] {
        /// Canonical disk path on the host.
        path: String,
        /// Tilde-abbreviated display path when under `$HOME` (e.g. `~/.paseo/worktrees/...`).
        #[serde(default)]
        display_path: String,
        /// Checked-out Git branch name (or `"detached"` when HEAD is detached).
        #[serde(default)]
        branch: String,
        /// Abbreviated commit SHA (7 hex chars).
        #[serde(default)]
        head_sha: String,
        /// True for the primary repository checkout directory.
        #[serde(default)]
        is_main: bool,
        /// `"main"` | `"managed"` | `"paseo"` | `"external"`
        #[serde(default)]
        source: String,
        /// True when `git status --porcelain` reports uncommitted changes.
        #[serde(default)]
        is_dirty: bool,
        #[serde(default)]
        dirty_count: u32,
        /// True when locked via `git worktree lock`.
        #[serde(default)]
        locked: bool,
        /// True when the worktree path is missing / prunable.
        #[serde(default)]
        prunable: bool,
        /// Active non-archived Pilot workspaces currently attached to this worktree path.
        #[serde(default)]
        active_workspaces: u32,
    }

    struct PilotProjectWorktreesResponse [Default, PartialEq, Eq] {
        #[serde(default)]
        is_git_repo: bool,
        #[serde(default)]
        repo_path: String,
        #[serde(default)]
        worktrees: Vec<PilotWorktreeEntryDto>,
    }

    struct PilotDiffLineDto [PartialEq] {
        /// `"ctx"` | `"add"` | `"del"` | `"hunk"`
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        old_line: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        new_line: Option<u32>,
        text: String,
    }

    struct PilotDiffFileDto [PartialEq] {
        path: String,
        /// `"modified"` | `"added"` | `"deleted"` | `"renamed"`
        status: String,
        additions: u32,
        deletions: u32,
        #[serde(default)]
        lines: Vec<PilotDiffLineDto>,
    }

    struct PilotFileEntryDto [PartialEq] {
        path: String,
        is_dir: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size_bytes: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        git_status: Option<String>,
    }

    struct PilotTerminalOutputDto [PartialEq] {
        /// `"stdout"` | `"stderr"` | `"system"`
        stream: String,
        data: String,
        ts: DateTime<Utc>,
    }

    struct PilotTerminalInputRequest [PartialEq] {
        data: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cols: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rows: Option<u16>,
    }

    struct PilotOverviewResponse [PartialEq] {
        hosts: Vec<PilotHostDto>,
        projects: Vec<PilotProjectDto>,
        workspaces: Vec<PilotWorkspaceDto>,
        active_working_count: u32,
        pending_permission_count: u32,
        total_additions: u32,
        total_deletions: u32,
        usage_label: String,
        usage_pct: f64,
        runner_ws_url: String,
        synced_at: DateTime<Utc>,
    }

    struct PilotWorkspaceDetailResponse [PartialEq] {
        workspace: PilotWorkspaceDto,
        agents: Vec<PilotAgentDto>,
        timeline: Vec<PilotTimelineItemDto>,
        permissions: Vec<PilotPermissionRequestDto>,
        diff_files: Vec<PilotDiffFileDto>,
        files: Vec<PilotFileEntryDto>,
        terminal_tail: Vec<PilotTerminalOutputDto>,
    }

    /// Blind E2EE relay frame routed between `oarchat-runner` and Desktop/Mobile clients.
    /// The relay server forwards `ciphertext_b64` + `nonce_b64` without ever inspecting plaintext.
    struct PilotRelayEnvelopeDto [PartialEq] {
        pilot_workspace_id: String,
        #[serde(default)]
        seq: i64,
        /// `"e2ee_frame"` | `"heartbeat"` | `"attention"` | `"permission_request"` | `"permission_resolve"` | `"prompt"` | `"terminal_in"` | `"terminal_out"`
        kind: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ciphertext_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        nonce_b64: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sender_device_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        control: Option<serde_json::Value>,
        ts: DateTime<Utc>,
    }

    /// Attention-aware focus state sent by Desktop/Mobile clients so the backend suppresses
    /// mobile push notifications when the user is already viewing that workspace on another device.
    struct PilotAttentionStateDto [PartialEq] {
        pilot_workspace_id: String,
        focused: bool,
        client_id: String,
    }

    /// Server-controlled Pilot coding summary card embedded in `messages.body["pilot_card"]`.
    /// Follows Beacon's exact Guest redaction & anti-forgery boundary.
    struct PilotCardDto [PartialEq] {
        #[serde(default)]
        redacted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pilot_workspace_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        host_name: Option<String>,
        /// `"summary"` | `"diff"` | `"pr"` | `"approval"` | `"redacted"`
        card_kind: String,
        /// `"working"` | `"needs_input"` | `"review"` | `"done"` | `"ok"`
        #[serde(default)]
        status: String,
        title: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        badge: Option<String>,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_number: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        additions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        deletions: Option<u32>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generated_at: Option<DateTime<Utc>>,
    }

    struct SharePilotCardRequest [PartialEq] {
        channel_id: Uuid,
        pilot_workspace_id: String,
        /// `"summary"` | `"diff"` | `"pr"` | `"approval"`
        #[serde(default)]
        card_kind: Option<String>,
        #[serde(default)]
        note: Option<String>,
    }
}

/// Constructs the deterministic domain-separated signing payload verified by `oarchat-runner`
/// using Ed25519 before executing any gated command.
pub fn pilot_approval_signing_bytes(
    permission_id: &str,
    decision: &str,
    command_sha256: &str,
    cwd: &str,
    nonce: &str,
    expires_at_unix: i64,
) -> Vec<u8> {
    format!(
        "{PILOT_APPROVAL_SIGNING_DOMAIN}\n{permission_id}\n{decision}\n{command_sha256}\n{cwd}\n{nonce}\n{expires_at_unix}"
    )
    .into_bytes()
}

impl PilotSignedApprovalDto {
    pub fn signing_bytes(&self) -> Vec<u8> {
        pilot_approval_signing_bytes(
            &self.permission_id,
            &self.decision,
            &self.command_sha256,
            &self.cwd,
            &self.nonce,
            self.expires_at_unix,
        )
    }
}

impl PilotCardDto {
    /// Strict stripped placeholder returned to external Guests so no repository names,
    /// branch names, diffs, hostnames, or agent outputs ever leak over HTTP, WS, or exports.
    pub fn redacted_placeholder() -> Self {
        Self {
            redacted: true,
            pilot_workspace_id: None,
            project_name: None,
            branch: None,
            host_name: None,
            card_kind: "redacted".to_string(),
            status: "ok".to_string(),
            title: String::new(),
            badge: None,
            summary: String::new(),
            provider: None,
            pr_number: None,
            additions: None,
            deletions: None,
            generated_at: None,
        }
    }
}

/// Static Paseo-aligned coding harness catalog entry shared across `oarchat-runner` and clients.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PilotBuiltinHarnessSpec {
    pub provider_id: &'static str,
    pub display_name: &'static str,
    /// `"stream_json"` | `"app_server"` | `"rpc"` | `"acp"`
    pub protocol: &'static str,
    /// `"native"` | `"acp_catalog"`
    pub category: &'static str,
    pub default_model: &'static str,
    pub default_models: &'static [&'static str],
    pub default_modes: &'static [&'static str],
}

/// Complete Paseo-aligned built-in coding harness catalog (10 Native + 36 ACP Catalog = 46 harnesses).
pub const PILOT_BUILTIN_HARNESSES: &[PilotBuiltinHarnessSpec] = &[
    // --- Native Providers (10) ---
    PilotBuiltinHarnessSpec {
        provider_id: "claude",
        display_name: "Claude Code",
        protocol: "stream_json",
        category: "native",
        default_model: "claude-opus-4-6",
        default_models: &["claude-opus-4-6", "claude-sonnet-4-6", "claude-haiku-4-5"],
        default_modes: &["plan", "accept-edits", "auto", "default"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "codex",
        display_name: "Codex",
        protocol: "app_server",
        category: "native",
        default_model: "gpt-5.4",
        default_models: &["gpt-5.4", "o3", "gpt-5.3-codex"],
        default_modes: &["plan", "auto", "default", "full-access"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "antigravity",
        display_name: "Antigravity",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["full-access", "default", "accept-edits", "auto", "plan"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "copilot",
        display_name: "GitHub Copilot",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["agent", "plan", "allow-all"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "opencode",
        display_name: "OpenCode",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["build", "plan"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "pi",
        display_name: "Pi",
        protocol: "rpc",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &[],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "omp",
        display_name: "Oh My Pi",
        protocol: "rpc",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["full-access", "write-approval", "always-ask"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "mistral-vibe",
        display_name: "Mistral Vibe",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["accept-edits", "ask", "smart-approve", "auto-approve"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "fx",
        display_name: "fx",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "hoplite",
        display_name: "Hoplite",
        protocol: "acp",
        category: "native",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    // --- Paseo ACP Catalog Agents (36) ---
    PilotBuiltinHarnessSpec {
        provider_id: "gemini",
        display_name: "Gemini CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "cursor",
        display_name: "Cursor",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "cline",
        display_name: "Cline",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["plan", "act"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "qwen-code",
        display_name: "Qwen Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "kimi",
        display_name: "Kimi Code CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "traecli",
        display_name: "TRAE CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "codebuddy-code",
        display_name: "Codebuddy Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "glm-acp-agent",
        display_name: "GLM Agent",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "minimax-code",
        display_name: "MiniMax Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "qoder",
        display_name: "Qoder CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "goose",
        display_name: "goose",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "hermes",
        display_name: "Hermes",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "junie",
        display_name: "Junie",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "kilo",
        display_name: "Kilo",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "kiro",
        display_name: "Kiro CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "devin",
        display_name: "Devin CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "grok",
        display_name: "Grok",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "amp-acp",
        display_name: "Amp",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "auggie",
        display_name: "Auggie CLI",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "autohand",
        display_name: "Autohand Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "codewhale",
        display_name: "CodeWhale",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "cortex-code",
        display_name: "Cortex Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "corust-agent",
        display_name: "Corust Agent",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "crow-cli",
        display_name: "crow-cli",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "deepagents",
        display_name: "DeepAgents",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "dimcode",
        display_name: "DimCode",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "dirac",
        display_name: "Dirac",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "factory-droid",
        display_name: "Factory Droid",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "fast-agent",
        display_name: "fast-agent",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "gjc",
        display_name: "Gajae Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "minion-code",
        display_name: "Minion Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "nova",
        display_name: "Nova",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "poolside",
        display_name: "Poolside",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "sigit",
        display_name: "siGit Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "stakpak",
        display_name: "Stakpak",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
    PilotBuiltinHarnessSpec {
        provider_id: "vtcode",
        display_name: "VT Code",
        protocol: "acp",
        category: "acp_catalog",
        default_model: "default",
        default_models: &["default"],
        default_modes: &["default", "plan", "auto"],
    },
];

pub fn find_builtin_harness(provider_id: &str) -> Option<&'static PilotBuiltinHarnessSpec> {
    PILOT_BUILTIN_HARNESSES
        .iter()
        .find(|spec| spec.provider_id == provider_id)
}

pub fn format_pilot_provider_name(provider_id: &str) -> String {
    if let Some(spec) = find_builtin_harness(provider_id) {
        spec.display_name.to_string()
    } else {
        provider_id.to_string()
    }
}

/// Human-readable mode title matching Paseo (`Full access` instead of raw `full-access`).
pub fn format_pilot_mode_label(mode_id: &str) -> String {
    match mode_id {
        "default" => "Default".to_string(),
        "accept-edits" | "acceptEdits" => "Accept edits".to_string(),
        "auto" | "auto-approve" => "Auto".to_string(),
        "plan" => "Plan".to_string(),
        "full-access" | "allow-all" | "bypassPermissions" | "yolo" => "Full access".to_string(),
        "ask" | "always-ask" => "Always ask".to_string(),
        "write-approval" => "Write approval".to_string(),
        "smart-approve" => "Smart approve".to_string(),
        "build" => "Build".to_string(),
        "agent" => "Agent".to_string(),
        "act" => "Act".to_string(),
        other => other.to_string(),
    }
}

/// Canonical thinking option label (`xhigh` -> `Extra`, `off` -> `Off`, etc.).
pub fn format_pilot_thinking_label(option_id: &str) -> String {
    match option_id.to_ascii_lowercase().as_str() {
        "off" | "none" => "Off".to_string(),
        "minimal" => "Minimal".to_string(),
        "low" => "Low".to_string(),
        "medium" => "Medium".to_string(),
        "high" => "High".to_string(),
        "xhigh" | "extra" => "Extra".to_string(),
        "max" => "Max".to_string(),
        _ => option_id.to_string(),
    }
}

/// Builds Paseo-aligned rich permission mode descriptors from raw mode IDs (or provider defaults).
pub fn default_mode_specs_for_provider(
    provider_id: &str,
    raw_modes: &[String],
) -> Vec<PilotModeSpecDto> {
    if provider_id == "pi" {
        return Vec::new();
    }
    let ids: Vec<String> = if !raw_modes.is_empty() {
        raw_modes.to_vec()
    } else if let Some(spec) = find_builtin_harness(provider_id) {
        spec.default_modes
            .iter()
            .map(|m| (*m).to_string())
            .collect()
    } else {
        vec!["default".to_string(), "plan".to_string()]
    };
    ids.into_iter()
        .map(|id| {
            let (icon, tier, unattended, desc) = match id.as_str() {
                "default" | "ask" | "always-ask" => (
                    "shield",
                    "safe",
                    false,
                    "Ask before edits and commands, per your permission settings.",
                ),
                "accept-edits" | "acceptEdits" | "write-approval" | "smart-approve" => (
                    "shield_plus",
                    "moderate",
                    false,
                    "Approve file edits in the workspace without asking.",
                ),
                "auto" | "auto-approve" | "act" => (
                    "shield_alert",
                    "dangerous",
                    false,
                    "Approve edits and safe commands; ask before irreversible actions.",
                ),
                "plan" => (
                    "shield_plan",
                    "safe",
                    false,
                    "Plan carefully before executing a task.",
                ),
                "full-access" | "allow-all" | "bypassPermissions" | "yolo" => (
                    "shield_off",
                    "dangerous",
                    true,
                    "Approve tool requests without asking.",
                ),
                _ => (
                    "shield",
                    "safe",
                    false,
                    "Follow this harness's standard execution policy.",
                ),
            };
            PilotModeSpecDto {
                label: format_pilot_mode_label(&id),
                id,
                description: desc.to_string(),
                icon: icon.to_string(),
                permission_tier: tier.to_string(),
                is_unattended: unattended,
            }
        })
        .collect()
}

/// Builds rich model descriptors (with thinking options) for providers whose models are known statically
/// or reported as plain IDs by older runners.
pub fn default_model_specs_for_provider(
    provider_id: &str,
    default_model: Option<&str>,
    raw_models: &[String],
) -> Vec<PilotModelSpecDto> {
    let mk_opt = |id: &str, label: &str, desc: &str, is_default: bool| PilotThinkingOptionDto {
        id: id.to_string(),
        label: label.to_string(),
        description: desc.to_string(),
        is_default,
    };

    let models: Vec<String> = if !raw_models.is_empty() {
        raw_models.to_vec()
    } else if let Some(spec) = find_builtin_harness(provider_id) {
        spec.default_models
            .iter()
            .map(|m| (*m).to_string())
            .collect()
    } else {
        vec!["default".to_string()]
    };

    models
        .into_iter()
        .enumerate()
        .map(|(idx, id)| {
            let is_default = default_model.map(|d| d == id).unwrap_or(idx == 0);
            match (provider_id, id.as_str()) {
                ("claude", "claude-opus-4-6") => PilotModelSpecDto {
                    id,
                    label: "Claude Opus 4.6".to_string(),
                    is_default,
                    context_label: Some("1M".to_string()),
                    thinking_options: vec![
                        mk_opt("off", "Off", "No extra reasoning", false),
                        mk_opt("low", "Low", "Faster reasoning", false),
                        mk_opt("medium", "Medium", "Balanced reasoning", false),
                        mk_opt("high", "High", "Deeper reasoning", true),
                    ],
                    default_thinking_option_id: Some("high".to_string()),
                },
                ("claude", "claude-sonnet-4-6") => PilotModelSpecDto {
                    id,
                    label: "Claude Sonnet 4.6".to_string(),
                    is_default,
                    context_label: Some("200K".to_string()),
                    thinking_options: vec![
                        mk_opt("off", "Off", "No extra reasoning", false),
                        mk_opt("medium", "Medium", "Balanced reasoning", true),
                        mk_opt("high", "High", "Deeper reasoning", false),
                    ],
                    default_thinking_option_id: Some("medium".to_string()),
                },
                ("claude", "claude-haiku-4-5") => PilotModelSpecDto {
                    id,
                    label: "Claude Haiku 4.5".to_string(),
                    is_default,
                    context_label: Some("200K".to_string()),
                    thinking_options: Vec::new(),
                    default_thinking_option_id: None,
                },
                ("codex", "gpt-5.4") => PilotModelSpecDto {
                    id,
                    label: "GPT-5.4".to_string(),
                    is_default,
                    context_label: None,
                    thinking_options: vec![
                        mk_opt("low", "Low", "Faster reasoning", false),
                        mk_opt("medium", "Medium", "Balanced reasoning", false),
                        mk_opt("high", "High", "Deeper reasoning", true),
                        mk_opt("xhigh", "Extra", "Maximum reasoning effort", false),
                    ],
                    default_thinking_option_id: Some("high".to_string()),
                },
                ("codex", "gpt-5.3-codex") => PilotModelSpecDto {
                    id,
                    label: "GPT-5.3 Codex".to_string(),
                    is_default,
                    context_label: None,
                    thinking_options: vec![
                        mk_opt("low", "Low", "Faster reasoning", false),
                        mk_opt("medium", "Medium", "Balanced reasoning", true),
                        mk_opt("high", "High", "Deeper reasoning", false),
                    ],
                    default_thinking_option_id: Some("medium".to_string()),
                },
                ("codex", "o3") => PilotModelSpecDto {
                    id,
                    label: "o3".to_string(),
                    is_default,
                    context_label: None,
                    thinking_options: vec![
                        mk_opt("low", "Low", "Faster reasoning", false),
                        mk_opt("medium", "Medium", "Balanced reasoning", true),
                        mk_opt("high", "High", "Deeper reasoning", false),
                    ],
                    default_thinking_option_id: Some("medium".to_string()),
                },
                _ => {
                    let label = if id.is_empty() || id == "default" {
                        format_pilot_provider_name(provider_id)
                    } else {
                        id.strip_prefix("claude-")
                            .unwrap_or(&id)
                            .replace("-4-6", " 4.6")
                            .replace("-4-5", " 4.5")
                    };
                    PilotModelSpecDto {
                        id,
                        label,
                        is_default,
                        context_label: None,
                        thinking_options: Vec::new(),
                        default_thinking_option_id: None,
                    }
                }
            }
        })
        .collect()
}

/// Concise terminal install command shown in the collapsible uninstalled-harness drawer.
pub fn pilot_harness_install_command(provider_id: &str) -> &'static str {
    match provider_id {
        "claude" => "npm i -g @anthropic-ai/claude-code",
        "codex" => "npm i -g @openai/codex",
        "antigravity" => "curl -fsSL https://antigravity.dev/install.sh | sh",
        "copilot" => "gh extension install github/gh-copilot",
        "opencode" => "brew install opencode",
        "pi" => "npm i -g @mariozechner/pi-coding-agent",
        "omp" => "npm i -g oh-my-pi",
        "mistral-vibe" => "uv tool install mistral-vibe",
        "gemini" => "npm i -g @google/gemini-cli",
        "cline" => "npm i -g cline",
        "qwen-code" => "npm i -g @qwen-code/qwen-code",
        "goose" => "brew install block/tap/goose",
        _ => "paseo providers",
    }
}

impl PilotHarnessCapabilityDto {
    /// Returns the effective model descriptors (preferring runner-probed `model_specs`, falling back
    /// cleanly to `default_model_specs_for_provider` for backward compatibility).
    pub fn effective_model_specs(&self) -> Vec<PilotModelSpecDto> {
        if !self.model_specs.is_empty() {
            self.model_specs.clone()
        } else {
            default_model_specs_for_provider(
                &self.provider_id,
                self.default_model.as_deref(),
                &self.models,
            )
        }
    }

    /// Returns the effective human-readable permission modes (empty for providers like Pi that
    /// intentionally expose zero permission modes).
    pub fn effective_mode_specs(&self) -> Vec<PilotModeSpecDto> {
        if self.provider_id == "pi" {
            return Vec::new();
        }
        if !self.mode_specs.is_empty() {
            self.mode_specs.clone()
        } else {
            default_mode_specs_for_provider(&self.provider_id, &self.modes)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_harness_catalog_has_unique_ids_and_matches_paseo() {
        let mut seen = std::collections::HashSet::new();
        for spec in PILOT_BUILTIN_HARNESSES {
            assert!(
                seen.insert(spec.provider_id),
                "duplicate provider_id {}",
                spec.provider_id
            );
            assert!(!spec.display_name.is_empty());
            assert!(!spec.default_models.is_empty());
        }
        assert!(PILOT_BUILTIN_HARNESSES.len() >= 45);
        for required in [
            "claude",
            "codex",
            "antigravity",
            "copilot",
            "opencode",
            "pi",
            "omp",
            "mistral-vibe",
            "fx",
            "hoplite",
            "gemini",
            "cursor",
            "cline",
            "qwen-code",
            "kimi",
            "traecli",
            "goose",
            "hermes",
            "junie",
            "kilo",
            "kiro",
        ] {
            assert!(
                find_builtin_harness(required).is_some(),
                "missing Paseo harness {required}"
            );
        }
    }

    #[test]
    fn approval_signing_bytes_are_deterministic_and_domain_separated() {
        let a = pilot_approval_signing_bytes(
            "perm_1",
            "allow",
            "abcdef0123",
            "/repo/worktree",
            "nonce-99",
            1_798_600_000,
        );
        let b = pilot_approval_signing_bytes(
            "perm_1",
            "allow",
            "abcdef0123",
            "/repo/worktree",
            "nonce-99",
            1_798_600_000,
        );
        let c = pilot_approval_signing_bytes(
            "perm_1",
            "allow",
            "DIFFERENT_HASH",
            "/repo/worktree",
            "nonce-99",
            1_798_600_000,
        );
        assert_eq!(a, b);
        assert_ne!(a, c);
        assert!(
            std::str::from_utf8(&a)
                .unwrap()
                .starts_with(PILOT_APPROVAL_SIGNING_DOMAIN)
        );
    }

    #[test]
    fn pilot_card_redacted_placeholder_strips_sensitive_fields() {
        let card = PilotCardDto::redacted_placeholder();
        assert!(card.redacted);
        assert_eq!(card.card_kind, "redacted");
        assert!(card.pilot_workspace_id.is_none());
        assert!(card.project_name.is_none());
        assert!(card.branch.is_none());
        assert!(card.host_name.is_none());
        assert!(card.title.is_empty());
        assert!(card.summary.is_empty());
    }

    #[test]
    fn pilot_relay_envelope_roundtrips_json() {
        let env = PilotRelayEnvelopeDto {
            pilot_workspace_id: "pws_demo".to_string(),
            seq: 42,
            kind: "e2ee_frame".to_string(),
            ciphertext_b64: Some("AQID".to_string()),
            nonce_b64: Some("BAUG".to_string()),
            sender_device_id: Some("dev_mbp".to_string()),
            control: None,
            ts: Utc::now(),
        };
        let encoded = serde_json::to_string(&env).unwrap();
        let decoded: PilotRelayEnvelopeDto = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, env);
    }
}
