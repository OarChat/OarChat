use chrono::{DateTime, Utc};
use uuid::Uuid;

pub const ISSUE_STATUS_TRIAGE: &str = "triage";
pub const ISSUE_STATUS_BACKLOG: &str = "backlog";
pub const ISSUE_STATUS_TODO: &str = "todo";
pub const ISSUE_STATUS_IN_PROGRESS: &str = "in_progress";
pub const ISSUE_STATUS_IN_REVIEW: &str = "in_review";
pub const ISSUE_STATUS_DONE: &str = "done";
pub const ISSUE_STATUS_CANCELED: &str = "canceled";

pub const ALL_ISSUE_STATUSES: &[&str] = &[
    ISSUE_STATUS_TRIAGE,
    ISSUE_STATUS_BACKLOG,
    ISSUE_STATUS_TODO,
    ISSUE_STATUS_IN_PROGRESS,
    ISSUE_STATUS_IN_REVIEW,
    ISSUE_STATUS_DONE,
    ISSUE_STATUS_CANCELED,
];

pub const ISSUE_PRIORITY_URGENT: &str = "urgent";
pub const ISSUE_PRIORITY_HIGH: &str = "high";
pub const ISSUE_PRIORITY_MEDIUM: &str = "medium";
pub const ISSUE_PRIORITY_LOW: &str = "low";
pub const ISSUE_PRIORITY_NONE: &str = "none";

pub const ALL_ISSUE_PRIORITIES: &[&str] = &[
    ISSUE_PRIORITY_URGENT,
    ISSUE_PRIORITY_HIGH,
    ISSUE_PRIORITY_MEDIUM,
    ISSUE_PRIORITY_LOW,
    ISSUE_PRIORITY_NONE,
];

pub const ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG: &str = "type_key_slug";
pub const ISSUE_BRANCH_FORMAT_USER_KEY_SLUG: &str = "user_key_slug";
pub const ISSUE_BRANCH_FORMAT_KEY_SLUG: &str = "key_slug";
pub const ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY: &str = "type_key_only";

pub const ALL_ISSUE_BRANCH_FORMATS: &[&str] = &[
    ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG,
    ISSUE_BRANCH_FORMAT_USER_KEY_SLUG,
    ISSUE_BRANCH_FORMAT_KEY_SLUG,
    ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY,
];

pub const ISSUE_PROJECT_STATUS_PLANNED: &str = "planned";
pub const ISSUE_PROJECT_STATUS_IN_PROGRESS: &str = "in_progress";
pub const ISSUE_PROJECT_STATUS_NEAR_LAUNCH: &str = "near_launch";
pub const ISSUE_PROJECT_STATUS_PAUSED: &str = "paused";
pub const ISSUE_PROJECT_STATUS_COMPLETED: &str = "completed";

pub const ALL_ISSUE_PROJECT_STATUSES: &[&str] = &[
    ISSUE_PROJECT_STATUS_PLANNED,
    ISSUE_PROJECT_STATUS_IN_PROGRESS,
    ISSUE_PROJECT_STATUS_NEAR_LAUNCH,
    ISSUE_PROJECT_STATUS_PAUSED,
    ISSUE_PROJECT_STATUS_COMPLETED,
];

pub const MAX_LABELS_PER_ISSUE: usize = 8;

/// Curated 6-tone Quiet Precision semantic palette for workspace issue labels.
pub const ISSUE_LABEL_TONES: &[&str] = &["red", "amber", "blue", "green", "purple", "slate"];

/// Maps legacy or newly created label names to a deterministic Quiet Precision tone token.
pub fn default_issue_label_tone(label: &str) -> &'static str {
    match label.trim().to_ascii_lowercase().as_str() {
        "bug" | "incident" | "security" | "crash" | "regression" | "p0" => "red",
        "beacon" | "support" | "mobile" | "rbac" | "ops" | "alert" => "amber",
        "sync" | "perf" | "search" | "analytics" | "quality" => "green",
        "design" | "integrations" | "ux" | "wayland" | "enhancement" | "ui" => "purple",
        "infra" | "automation" | "chore" | "docs" | "devops" | "keyboard" => "slate",
        _ => "blue",
    }
}

fn default_label_tone_blue() -> String {
    "blue".to_string()
}

fn default_issue_key_prefix() -> String {
    "OAR".to_string()
}

fn default_issue_branch_format() -> String {
    ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG.to_string()
}

fn default_issue_branch_prefix() -> String {
    "feat".to_string()
}

fn default_true() -> bool {
    true
}

dto! {
    /// Server-controlled Issues card embedded inside `messages.body["issue_card"]`.
    /// Follows OarChat's anti-forgery and 4-Role Guest redaction boundary.
    struct IssueCardDto [PartialEq] {
        #[serde(default)]
        redacted: bool,
        issue_id: Uuid,
        issue_key: String,
        title: String,
        status: String,
        priority: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_type: Option<String>,
        #[serde(default)]
        subtask_done: u32,
        #[serde(default)]
        subtask_total: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        updated_at: Option<DateTime<Utc>>,
    }

    struct IssueSubtaskDto [PartialEq, Eq] {
        id: Uuid,
        issue_id: Uuid,
        title: String,
        done: bool,
        sort_order: i32,
        created_at: DateTime<Utc>,
    }

    struct IssueActivityDto [PartialEq, Eq] {
        id: Uuid,
        issue_id: Uuid,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        actor_id: Option<Uuid>,
        actor_name: String,
        /// `"comment"` | `"system"`
        kind: String,
        body: String,
        created_at: DateTime<Utc>,
    }

    struct IssueProjectDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        #[serde(default)]
        description: String,
        /// `"planned"` | `"in_progress"` | `"near_launch"` | `"completed"` | `"paused"`
        status: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_note_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_title: Option<String>,
        #[serde(default)]
        issue_count: u32,
        #[serde(default)]
        done_count: u32,
        created_at: DateTime<Utc>,
    }

    struct IssueBurnupPointDto [PartialEq, Eq] {
        label: String,
        scope: u32,
        in_progress: u32,
        completed: u32,
    }

    struct IssueCycleDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        /// `"active"` | `"upcoming"` | `"completed"`
        status: String,
        starts_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
        #[serde(default)]
        total_count: u32,
        #[serde(default)]
        done_count: u32,
        #[serde(default)]
        in_progress_count: u32,
        #[serde(default)]
        burnup_points: Vec<IssueBurnupPointDto>,
    }

    struct IssueDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        number: i32,
        /// Human-readable monospace identifier such as `"OAR-142"`.
        key: String,
        title: String,
        #[serde(default)]
        description: String,
        status: String,
        priority: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        creator_id: Option<Uuid>,
        #[serde(default)]
        creator_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle_name: Option<String>,
        #[serde(default)]
        labels: Vec<String>,
        /// `"chat"` | `"beacon"` | `"support"` | `"github"` | `None`
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_quote: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_message_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_beacon_node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_support_session_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_note_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_title: Option<String>,
        #[serde(default)]
        git_branch: String,
        #[serde(default)]
        git_branch_custom: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_ref: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_message_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snoozed_until: Option<DateTime<Utc>>,
        #[serde(default)]
        subtasks: Vec<IssueSubtaskDto>,
        #[serde(default)]
        activities: Vec<IssueActivityDto>,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    struct IssueGitBranchConfigDto [PartialEq, Eq] {
        #[serde(default = "default_issue_key_prefix")]
        key_prefix: String,
        /// `"type_key_slug"` | `"user_key_slug"` | `"key_slug"` | `"type_key_only"`
        #[serde(default = "default_issue_branch_format")]
        branch_format: String,
        #[serde(default = "default_issue_branch_prefix")]
        default_prefix: String,
        #[serde(default = "default_true")]
        auto_fix_for_bug: bool,
        #[serde(default = "default_true")]
        cjk_key_only: bool,
    }

    struct UpdateIssueGitBranchConfigRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        branch_format: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        default_prefix: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        auto_fix_for_bug: Option<bool>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cjk_key_only: Option<bool>,
    }

    struct IssueLabelDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        #[serde(default = "default_label_tone_blue")]
        color_token: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        issue_count: u32,
        created_at: DateTime<Utc>,
        updated_at: DateTime<Utc>,
    }

    struct CreateIssueLabelRequest [Default] {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color_token: Option<String>,
        #[serde(default)]
        description: String,
    }

    struct UpdateIssueLabelRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        color_token: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
    }

    struct DeleteIssueLabelResponse [PartialEq, Eq] {
        deleted: bool,
        label_id: Uuid,
        #[serde(default)]
        affected_issues: u32,
    }

    struct IssuesWorkspaceOverviewResponse [PartialEq, Eq] {
        workspace_id: Uuid,
        key_prefix: String,
        role: String,
        #[serde(default)]
        git_branch_config: IssueGitBranchConfigDto,
        #[serde(default)]
        issues: Vec<IssueDto>,
        #[serde(default)]
        projects: Vec<IssueProjectDto>,
        #[serde(default)]
        cycles: Vec<IssueCycleDto>,
        #[serde(default)]
        labels: Vec<IssueLabelDto>,
        #[serde(default)]
        triage_count: u32,
    }

    struct CreateIssueRequest [Default] {
        title: String,
        #[serde(default)]
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        project_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle_id: Option<Uuid>,
        #[serde(default)]
        labels: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_type: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_label: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_quote: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_message_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_beacon_node_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_support_session_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_note_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_title: Option<String>,
        #[serde(default)]
        post_card_to_channel: bool,
    }

    struct CreateIssueResponse [PartialEq] {
        issue: IssueDto,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        card_message: Option<crate::MessageDto>,
    }

    struct UpdateIssueRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        assignee_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        channel_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        project_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        cycle_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        labels: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        notebook_note_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        notebook_title: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        pr_ref: Option<Option<String>>,
        /// `None` = unchanged, `Some(Some(custom))` = set custom branch, `Some(None)` = reset to workspace auto rule.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        git_branch: Option<Option<String>>,
    }

    struct BatchUpdateIssuesRequest [Default] {
        issue_ids: Vec<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        assignee_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        cycle_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        add_labels: Option<Vec<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remove_labels: Option<Vec<String>>,
    }

    struct BatchUpdateIssuesResponse [PartialEq, Eq] {
        updated: Vec<IssueDto>,
    }

    struct BatchDeleteIssuesRequest [Default] {
        issue_ids: Vec<Uuid>,
    }

    struct BatchDeleteIssuesResponse [PartialEq, Eq] {
        deleted_ids: Vec<Uuid>,
    }

    struct TriageDecisionRequest [Default] {
        /// `"accept_cycle"` | `"accept_progress"` | `"move_backlog"` | `"merge_duplicate"` | `"snooze"` | `"cancel"` | `"decline"` | `"restore_triage"`
        action: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cycle_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        priority: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        assignee_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duplicate_of_issue_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snoozed_until: Option<DateTime<Utc>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    }

    struct TriageDecisionResponse [PartialEq, Eq] {
        deleted: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        issue: Option<IssueDto>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_issue: Option<IssueDto>,
    }

    struct CreateIssueSubtaskRequest {
        title: String,
    }

    struct UpdateIssueSubtaskRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        done: Option<bool>,
    }

    struct CreateIssueCommentRequest {
        body: String,
    }

    struct CreateIssueProjectRequest [Default] {
        name: String,
        #[serde(default)]
        description: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lead_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        start_date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target_date: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        channel_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_note_id: Option<Uuid>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        notebook_title: Option<String>,
    }

    struct UpdateIssueProjectRequest [Default] {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        name: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        description: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        lead_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        start_date: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        target_date: Option<Option<String>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        channel_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        notebook_note_id: Option<Option<Uuid>>,
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::deserialize_double_option")]
        notebook_title: Option<Option<String>>,
    }

    struct DeleteIssueProjectResponse [PartialEq, Eq] {
        deleted: bool,
        project_id: Uuid,
    }

    struct CreateIssueCycleRequest {
        name: String,
        starts_at: DateTime<Utc>,
        ends_at: DateTime<Utc>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        status: Option<String>,
    }

    struct IssueGitWebhookPayload [Default] {
        /// `"opened"` | `"ready_for_review"` | `"merged"` | `"closed"` | `"push"`
        #[serde(default)]
        action: String,
        #[serde(default)]
        branch: String,
        #[serde(default)]
        title: String,
        #[serde(default)]
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pr_ref: Option<String>,
    }

    struct IssueGitWebhookResponse [PartialEq, Eq] {
        updated_keys: Vec<String>,
    }

    struct IssueGitWebhookDto [PartialEq, Eq] {
        id: Uuid,
        workspace_id: Uuid,
        name: String,
        created_at: DateTime<Utc>,
    }

    struct CreateIssueGitWebhookRequest [Default] {
        #[serde(default)]
        name: String,
    }

    struct CreateIssueGitWebhookResponse [PartialEq, Eq] {
        webhook: IssueGitWebhookDto,
        token: String,
        webhook_path: String,
    }
}

impl Default for IssueGitBranchConfigDto {
    fn default() -> Self {
        Self {
            key_prefix: default_issue_key_prefix(),
            branch_format: default_issue_branch_format(),
            default_prefix: default_issue_branch_prefix(),
            auto_fix_for_bug: true,
            cjk_key_only: true,
        }
    }
}

/// Normalizes a workspace issue key prefix (`2..=6` uppercase ASCII letters, fallback `"OAR"`).
pub fn normalize_issue_key_prefix(raw: &str) -> Result<String, &'static str> {
    let clean: String = raw
        .trim()
        .chars()
        .filter(|c| c.is_ascii_alphabetic())
        .map(|c| c.to_ascii_uppercase())
        .collect();
    if clean.len() < 2 || clean.len() > 6 {
        return Err("invalid_issue_key_prefix");
    }
    Ok(clean)
}

/// Normalizes a default Git branch prefix such as `feat`, `dev`, or `topic` (`1..=16` safe ASCII).
pub fn normalize_issue_branch_prefix(raw: &str) -> Result<String, &'static str> {
    let clean: String = raw
        .trim()
        .trim_matches('/')
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .map(|c| c.to_ascii_lowercase())
        .collect();
    let clean = clean.trim_matches(|c| c == '-' || c == '_').to_string();
    if clean.is_empty() || clean.len() > 16 {
        return Err("invalid_issue_branch_prefix");
    }
    Ok(clean)
}

/// Validates and sanitizes a user-supplied custom Git branch name for `git checkout -b`.
pub fn sanitize_custom_git_branch(raw: &str) -> Result<String, &'static str> {
    let collapsed: String = raw
        .split_whitespace()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    if collapsed.is_empty() || collapsed.len() > 120 {
        return Err("invalid_git_branch");
    }
    if collapsed.starts_with('/')
        || collapsed.ends_with('/')
        || collapsed.starts_with('.')
        || collapsed.ends_with('.')
        || collapsed.starts_with('-')
        || collapsed.contains("..")
        || collapsed.contains("//")
        || collapsed.contains("@{")
        || collapsed.ends_with(".lock")
    {
        return Err("invalid_git_branch");
    }
    if !collapsed
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '-' | '_' | '.'))
    {
        return Err("invalid_git_branch");
    }
    Ok(collapsed)
}

fn slugify_ascii_segment(raw: &str, max_len: usize) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= max_len {
            break;
        }
    }
    slug.trim_matches('-').to_string()
}

/// Generates a deterministic Git branch name from workspace rules, issue key, title, labels,
/// and optional author handle. Shared 1:1 between backend persistence and client live previews.
pub fn generate_issue_git_branch(
    cfg: &IssueGitBranchConfigDto,
    issue_key: &str,
    title: &str,
    labels: &[String],
    author_handle: Option<&str>,
) -> String {
    let key_lc = issue_key.trim().to_ascii_lowercase();
    let is_bug = labels.iter().any(|l| {
        matches!(
            l.trim().to_ascii_lowercase().as_str(),
            "bug" | "incident" | "security" | "hotfix" | "fix"
        )
    });
    let default_prefix =
        normalize_issue_branch_prefix(&cfg.default_prefix).unwrap_or_else(|_| "feat".to_string());
    let branch_type = if cfg.auto_fix_for_bug && is_bug {
        "fix"
    } else {
        default_prefix.as_str()
    };

    let ascii_slug = slugify_ascii_segment(title, 32);
    let slug = if !ascii_slug.is_empty() {
        ascii_slug
    } else if cfg.cjk_key_only {
        String::new()
    } else {
        "task".to_string()
    };

    match cfg.branch_format.as_str() {
        ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY => format!("{branch_type}/{key_lc}"),
        ISSUE_BRANCH_FORMAT_USER_KEY_SLUG => {
            let user_slug = author_handle
                .map(|h| slugify_ascii_segment(h, 16))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "dev".to_string());
            if slug.is_empty() {
                format!("{user_slug}/{key_lc}")
            } else {
                format!("{user_slug}/{key_lc}-{slug}")
            }
        }
        ISSUE_BRANCH_FORMAT_KEY_SLUG => {
            if slug.is_empty() {
                key_lc
            } else {
                format!("{key_lc}-{slug}")
            }
        }
        _ => {
            if slug.is_empty() {
                format!("{branch_type}/{key_lc}")
            } else {
                format!("{branch_type}/{key_lc}-{slug}")
            }
        }
    }
}

impl IssueCardDto {
    pub fn is_restricted_for_guest(&self) -> bool {
        self.redacted
            || self.status == ISSUE_STATUS_TRIAGE
            || self.source_type.as_deref() == Some("beacon")
            || self.channel_id.is_none()
    }

    pub fn redacted_placeholder() -> Self {
        Self {
            redacted: true,
            issue_id: Uuid::nil(),
            issue_key: String::new(),
            title: String::new(),
            status: String::new(),
            priority: String::new(),
            assignee_id: None,
            assignee_name: None,
            channel_id: None,
            channel_name: None,
            cycle_name: None,
            pr_ref: None,
            source_type: None,
            subtask_done: 0,
            subtask_total: 0,
            updated_at: None,
        }
    }
}

impl IssueDto {
    pub fn to_card(&self) -> IssueCardDto {
        let subtask_total = self.subtasks.len() as u32;
        let subtask_done = self.subtasks.iter().filter(|s| s.done).count() as u32;
        IssueCardDto {
            redacted: false,
            issue_id: self.id,
            issue_key: self.key.clone(),
            title: self.title.clone(),
            status: self.status.clone(),
            priority: self.priority.clone(),
            assignee_id: self.assignee_id,
            assignee_name: self.assignee_name.clone(),
            channel_id: self.channel_id,
            channel_name: self.channel_name.clone(),
            cycle_name: self.cycle_name.clone(),
            pr_ref: self.pr_ref.clone(),
            source_type: self.source_type.clone(),
            subtask_done,
            subtask_total,
            updated_at: Some(self.updated_at),
        }
    }
}

/// Validates and normalizes an optional `YYYY-MM-DD` project roadmap date.
/// Empty/whitespace strings normalize to `Ok(None)`.
pub fn normalize_project_iso_date(raw: &str) -> Result<Option<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let normalized = trimmed.replace('/', "-");
    let parsed = chrono::NaiveDate::parse_from_str(&normalized, "%Y-%m-%d")
        .map_err(|_| "invalid_project_date")?;
    Ok(Some(parsed.format("%Y-%m-%d").to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_issue_request_distinguishes_omitted_vs_null_vs_value() {
        let omitted: UpdateIssueRequest =
            serde_json::from_str(r#"{"status":"in_progress"}"#).unwrap();
        assert_eq!(omitted.assignee_id, None);
        assert_eq!(omitted.cycle_id, None);

        let cleared: UpdateIssueRequest =
            serde_json::from_str(r#"{"assignee_id":null,"cycle_id":null}"#).unwrap();
        assert_eq!(cleared.assignee_id, Some(None));
        assert_eq!(cleared.cycle_id, Some(None));

        let uid = Uuid::new_v4();
        let set: UpdateIssueRequest =
            serde_json::from_str(&format!(r#"{{"assignee_id":"{uid}"}}"#)).unwrap();
        assert_eq!(set.assignee_id, Some(Some(uid)));
    }

    #[test]
    fn triage_decision_request_preserves_wire_compat_and_roundtrips_extended_fields() {
        let legacy: TriageDecisionRequest =
            serde_json::from_str(r#"{"action":"accept_cycle"}"#).unwrap();
        assert_eq!(legacy.action, "accept_cycle");
        assert_eq!(legacy.duplicate_of_issue_id, None);
        assert_eq!(legacy.snoozed_until, None);
        assert_eq!(legacy.reason, None);

        let target_id = Uuid::new_v4();
        let snooze_ts = Utc::now() + chrono::Duration::hours(3);
        let full = TriageDecisionRequest {
            action: "merge_duplicate".into(),
            cycle_id: None,
            priority: None,
            assignee_id: None,
            duplicate_of_issue_id: Some(target_id),
            snoozed_until: Some(snooze_ts),
            reason: Some("Duplicate of OAR-142".into()),
        };
        let encoded = serde_json::to_string(&full).unwrap();
        let decoded: TriageDecisionRequest = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded.action, "merge_duplicate");
        assert_eq!(decoded.duplicate_of_issue_id, Some(target_id));
        assert_eq!(decoded.snoozed_until, Some(snooze_ts));
        assert_eq!(decoded.reason.as_deref(), Some("Duplicate of OAR-142"));
    }

    #[test]
    fn generates_and_validates_git_branches_across_formats() {
        let mut cfg = IssueGitBranchConfigDto::default();
        assert_eq!(
            generate_issue_git_branch(
                &cfg,
                "OAR-1",
                "Beacon heartbeat retry",
                &["Incident".to_string()],
                Some("SuMian")
            ),
            "fix/oar-1-beacon-heartbeat-retry"
        );
        assert_eq!(
            generate_issue_git_branch(&cfg, "OAR-14", "Channel tag sync", &[], Some("SuMian")),
            "feat/oar-14-channel-tag-sync"
        );
        assert_eq!(
            generate_issue_git_branch(&cfg, "OAR-15", "修复同步竞态", &[], Some("SuMian")),
            "feat/oar-15"
        );

        cfg.cjk_key_only = false;
        assert_eq!(
            generate_issue_git_branch(&cfg, "OAR-15", "修复同步竞态", &[], Some("SuMian")),
            "feat/oar-15-task"
        );

        cfg.branch_format = ISSUE_BRANCH_FORMAT_USER_KEY_SLUG.to_string();
        cfg.cjk_key_only = true;
        assert_eq!(
            generate_issue_git_branch(&cfg, "ENG-9", "WAL race fix", &[], Some("Lin Yi")),
            "lin-yi/eng-9-wal-race-fix"
        );

        cfg.branch_format = ISSUE_BRANCH_FORMAT_KEY_SLUG.to_string();
        assert_eq!(
            generate_issue_git_branch(&cfg, "ENG-9", "WAL race fix", &[], None),
            "eng-9-wal-race-fix"
        );

        cfg.branch_format = ISSUE_BRANCH_FORMAT_TYPE_KEY_ONLY.to_string();
        cfg.default_prefix = "dev".to_string();
        cfg.auto_fix_for_bug = false;
        assert_eq!(
            generate_issue_git_branch(&cfg, "ENG-9", "WAL race fix", &["bug".to_string()], None),
            "dev/eng-9"
        );

        assert_eq!(
            sanitize_custom_git_branch(" hotfix/oar-1 urgent ").unwrap(),
            "hotfix/oar-1-urgent"
        );
        assert!(sanitize_custom_git_branch("../bad").is_err());
        assert!(sanitize_custom_git_branch("bad..branch").is_err());
        assert!(sanitize_custom_git_branch("bad.lock").is_err());
        assert!(normalize_issue_key_prefix("eng").unwrap() == "ENG");
        assert!(normalize_issue_key_prefix("a").is_err());
    }

    #[test]
    fn normalizes_project_iso_dates_and_update_double_options() {
        assert_eq!(normalize_project_iso_date("   ").unwrap(), None);
        assert_eq!(
            normalize_project_iso_date("2027-01-18").unwrap().as_deref(),
            Some("2027-01-18")
        );
        assert_eq!(
            normalize_project_iso_date("2027/2/5").unwrap().as_deref(),
            Some("2027-02-05")
        );
        assert!(normalize_project_iso_date("2027-02-30").is_err());
        assert!(normalize_project_iso_date("not-a-date").is_err());

        let parsed: UpdateIssueProjectRequest =
            serde_json::from_str(r#"{"lead_id":null,"start_date":"2027-01-01"}"#).unwrap();
        assert_eq!(parsed.lead_id, Some(None));
        assert_eq!(parsed.start_date, Some(Some("2027-01-01".to_string())));
        assert_eq!(parsed.target_date, None);
    }
}
