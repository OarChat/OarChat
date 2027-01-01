//! Reactive client state for OarChat Issues (100% Pure Rust NSH, shared Desktop & Mobile).

use chrono::{Datelike, Duration, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG, ISSUE_PRIORITY_HIGH, ISSUE_PRIORITY_LOW,
    ISSUE_PRIORITY_MEDIUM, ISSUE_PRIORITY_URGENT, ISSUE_PROJECT_STATUS_COMPLETED,
    ISSUE_PROJECT_STATUS_IN_PROGRESS, ISSUE_PROJECT_STATUS_NEAR_LAUNCH,
    ISSUE_PROJECT_STATUS_PLANNED, ISSUE_STATUS_BACKLOG, ISSUE_STATUS_DONE,
    ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE,
    IssueActivityDto, IssueBurnupPointDto, IssueCycleDto, IssueDto, IssueGitBranchConfigDto,
    IssueGitWebhookDto, IssueLabelDto, IssueProjectDto, IssueSubtaskDto, default_issue_label_tone,
    generate_issue_git_branch,
};
use std::collections::HashSet;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesNavSection {
    Triage,
    MyIssues,
    AllIssues,
    ActiveCycle,
    Projects,
    Channel(Uuid),
    Project(Uuid),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesViewMode {
    List,
    Board,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesGroupBy {
    Status,
    Priority,
    Assignee,
    Channel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriageSourceFilter {
    All,
    Beacon,
    Support,
    Chat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TriageSort {
    Priority,
    Newest,
    Oldest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesActivityFilter {
    All,
    CommentsOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesActivityOrder {
    Chronological,
    NewestFirst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesGitConfigTab {
    BranchRules,
    Webhooks,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesProjectsViewMode {
    Timeline,
    List,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MobileProjectsViewMode {
    Roadmap,
    All,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssuesActivityQuote {
    pub issue_id: Uuid,
    pub activity_id: Uuid,
    pub actor_name: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct TriageSessionStats {
    pub accepted: u32,
    pub backlog: u32,
    pub merged: u32,
    pub declined: u32,
    pub snoozed: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageUndoEntry {
    pub issue: IssueDto,
    pub action: &'static str,
}

/// Returns `true` when an issue is actively waiting in Triage (not snoozed into the future).
pub fn is_issue_active_triage(iss: &IssueDto, now: chrono::DateTime<Utc>) -> bool {
    iss.status == ISSUE_STATUS_TRIAGE && iss.snoozed_until.is_none_or(|until| until <= now)
}

/// Returns `true` when a Triage issue is currently snoozed until a future timestamp.
pub fn is_issue_snoozed_triage(iss: &IssueDto, now: chrono::DateTime<Utc>) -> bool {
    iss.status == ISSUE_STATUS_TRIAGE && iss.snoozed_until.is_some_and(|until| until > now)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IssuesPopoverAnchor {
    CreateModal,
    HeaderDisplay,
    BatchBar,
    Inspector,
    Triage,
    TriageMore,
    ListRow(Uuid),
    Keyboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssuesPopover {
    None,
    Display,
    Status {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Priority {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Assignee {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Cycle {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Project {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Channel {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    Labels {
        target_ids: Vec<Uuid>,
        for_create: bool,
        anchor: IssuesPopoverAnchor,
    },
    LabelFilter,
    TriageAcceptMore {
        issue_id: Uuid,
    },
    TriageMoreActions {
        issue_id: Uuid,
    },
    TriageSnooze {
        issue_id: Uuid,
        anchor: IssuesPopoverAnchor,
    },
    TriageMerge {
        issue_id: Uuid,
        anchor: IssuesPopoverAnchor,
    },
    TriageDecline {
        issue_id: Uuid,
    },
    TriageFilters,
    CycleSwitcher,
    ProjectFormStatus,
    ProjectFormLead,
    ProjectFormChannel,
    ProjectFormNotebook,
    ProjectFormStartDate,
    ProjectFormTargetDate,
}

impl IssuesPopover {
    pub fn is_keyboard_anchored(&self) -> bool {
        matches!(
            self,
            Self::Status {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Priority {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Assignee {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Cycle {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Project {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Channel {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::Labels {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::TriageSnooze {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            } | Self::TriageMerge {
                anchor: IssuesPopoverAnchor::Keyboard,
                ..
            }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssuesModal {
    None,
    CreateIssue,
    CreateProject,
    EditProject {
        project_id: Uuid,
    },
    ConfirmDeleteProject {
        project_id: Uuid,
        name: String,
    },
    CreateCycle,
    ManageLabels,
    ConfirmDeleteLabel {
        label_id: Uuid,
        name: String,
        affected_count: u32,
    },
    GitWebhooks,
    ConfirmDelete {
        issue_ids: Vec<Uuid>,
        key_hint: String,
    },
    ConfirmDeleteComment {
        issue_id: Uuid,
        activity_id: Uuid,
        actor_name: String,
    },
    ConfirmDeleteSubtask {
        issue_id: Uuid,
        subtask_id: Uuid,
        title: String,
    },
    ConfirmRevokeGitWebhook {
        webhook_id: Uuid,
        name: String,
    },
    Shortcuts,
    MobileSheetStatus {
        issue_id: Uuid,
    },
    MobileSheetPriority {
        issue_id: Uuid,
    },
    MobileSheetAssignee {
        issue_id: Uuid,
    },
    MobileSheetCycle {
        issue_id: Uuid,
    },
    MobileSheetCycleSwitcher,
    MobileSheetProject {
        issue_id: Uuid,
    },
    MobileSheetChannel {
        issue_id: Uuid,
    },
    MobileSheetLabels {
        issue_id: Option<Uuid>,
        for_create: bool,
    },
    MobileSheetLabelFilter,
    MobileSheetCommentActions {
        issue_id: Uuid,
        activity_id: Uuid,
    },
    MobileSheetGitBranch {
        issue_id: Uuid,
    },
    MobileSheetProjectActions {
        project_id: Uuid,
    },
    MobileProjectForm {
        project_id: Option<Uuid>,
    },
    MobileSheetNavSwitcher,
    MobileTriageFilters,
    MobileTriageActions {
        issue_id: Uuid,
    },
    MobileTriageSnooze {
        issue_id: Uuid,
    },
    MobileTriageMerge {
        issue_id: Uuid,
    },
    MobileQuickCreate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MobileIssuesTab {
    Triage,
    MyIssues,
    AllIssues,
    ActiveCycle,
    Projects,
}

#[derive(Clone, Copy)]
pub struct IssuesClientState {
    pub issues: Signal<Vec<IssueDto>>,
    pub projects: Signal<Vec<IssueProjectDto>>,
    pub cycles: Signal<Vec<IssueCycleDto>>,
    pub workspace_labels: Signal<Vec<IssueLabelDto>>,
    pub key_prefix: Signal<String>,
    pub active_nav: Signal<IssuesNavSection>,
    pub view_mode: Signal<IssuesViewMode>,
    pub cycle_summary_collapsed: Signal<bool>,
    pub selected_cycle_id: Signal<Option<Uuid>>,
    pub kanban_expanded_empty_cols: Signal<HashSet<String>>,
    pub mobile_cycle_status_filter: Signal<Option<String>>,
    pub mobile_cycle_chart_open: Signal<bool>,
    pub group_by: Signal<IssuesGroupBy>,
    pub show_completed: Signal<bool>,
    pub collapsed_groups: Signal<HashSet<String>>,
    pub checked_ids: Signal<HashSet<Uuid>>,
    pub selected_issue_id: Signal<Option<Uuid>>,
    pub selected_triage_id: Signal<Option<Uuid>>,
    pub inspector_open: Signal<bool>,
    pub search_query: Signal<String>,
    pub filter_priority: Signal<Option<String>>,
    pub filter_mine_only: Signal<bool>,
    pub filter_label: Signal<Option<String>>,
    // Triage 5-tier adaptive workstation state
    pub triage_source_filter: Signal<TriageSourceFilter>,
    pub triage_sort: Signal<TriageSort>,
    pub triage_unassigned_only: Signal<bool>,
    pub triage_show_snoozed: Signal<bool>,
    pub triage_narrow_detail_open: Signal<bool>,
    pub triage_sidebar_pinned: Signal<bool>,
    pub triage_merge_query: Signal<String>,
    pub triage_comment_draft: Signal<String>,
    pub triage_editing_title: Signal<bool>,
    pub triage_title_draft: Signal<String>,
    pub triage_editing_desc: Signal<bool>,
    pub triage_desc_draft: Signal<String>,
    pub triage_stats: Signal<TriageSessionStats>,
    pub triage_undo_stack: Signal<Vec<TriageUndoEntry>>,
    pub popover: Signal<IssuesPopover>,
    pub modal: Signal<IssuesModal>,
    // Inline editing & create draft signals
    pub draft_title: Signal<String>,
    pub draft_desc: Signal<String>,
    pub draft_status: Signal<String>,
    pub draft_priority: Signal<String>,
    pub draft_assignee_id: Signal<Option<Uuid>>,
    pub draft_channel_id: Signal<Option<Uuid>>,
    pub draft_cycle_id: Signal<Option<Uuid>>,
    pub draft_project_id: Signal<Option<Uuid>>,
    pub draft_labels: Signal<Vec<String>>,
    pub label_picker_query: Signal<String>,
    pub label_picker_new_tone: Signal<String>,
    pub label_mgr_search: Signal<String>,
    pub label_mgr_new_name: Signal<String>,
    pub label_mgr_new_desc: Signal<String>,
    pub label_mgr_new_tone: Signal<String>,
    pub label_mgr_edit_id: Signal<Option<Uuid>>,
    pub label_mgr_edit_name: Signal<String>,
    pub label_mgr_edit_desc: Signal<String>,
    pub label_mgr_edit_tone: Signal<String>,
    pub draft_source_type: Signal<Option<String>>,
    pub draft_source_label: Signal<Option<String>>,
    pub draft_source_quote: Signal<Option<String>>,
    pub draft_source_message_id: Signal<Option<Uuid>>,
    pub draft_source_beacon_node_id: Signal<Option<String>>,
    pub draft_source_support_session_id: Signal<Option<Uuid>>,
    pub draft_post_card: Signal<bool>,
    pub draft_create_more: Signal<bool>,
    pub draft_project_name: Signal<String>,
    pub draft_project_desc: Signal<String>,
    pub draft_project_status: Signal<String>,
    pub draft_project_lead_id: Signal<Option<Uuid>>,
    pub draft_project_start_date: Signal<String>,
    pub draft_project_target_date: Signal<String>,
    pub draft_project_channel_id: Signal<Option<Uuid>>,
    pub draft_project_notebook_id: Signal<Option<Uuid>>,
    pub draft_project_notebook_title: Signal<Option<String>>,
    pub draft_project_date_error: Signal<Option<String>>,
    pub project_cal_year: Signal<i32>,
    pub project_cal_month: Signal<u32>,
    pub projects_view_mode: Signal<IssuesProjectsViewMode>,
    pub projects_status_filter: Signal<Option<String>>,
    pub roadmap_month_offset: Signal<i32>,
    pub sb_workspace_collapsed: Signal<bool>,
    pub sb_projects_collapsed: Signal<bool>,
    pub sb_channels_collapsed: Signal<bool>,
    pub mobile_projects_mode: Signal<MobileProjectsViewMode>,
    pub draft_cycle_name: Signal<String>,
    pub git_webhooks: Signal<Vec<IssueGitWebhookDto>>,
    pub git_webhook_name_draft: Signal<String>,
    pub last_created_webhook_url: Signal<Option<String>>,
    // Workspace Git branch convention + per-issue inline override signals
    pub git_branch_config: Signal<IssueGitBranchConfigDto>,
    pub git_cfg_tab: Signal<IssuesGitConfigTab>,
    pub git_cfg_key_prefix: Signal<String>,
    pub git_cfg_format: Signal<String>,
    pub git_cfg_default_prefix: Signal<String>,
    pub git_cfg_auto_fix: Signal<bool>,
    pub git_cfg_cjk_key_only: Signal<bool>,
    pub branch_editing_issue_id: Signal<Option<Uuid>>,
    pub branch_edit_draft: Signal<String>,
    pub kanban_drop_status: Signal<Option<String>>,
    pub inspector_title_draft: Signal<String>,
    pub inspector_desc_draft: Signal<String>,
    pub inspector_editing_desc: Signal<bool>,
    pub inspector_adding_subtask: Signal<bool>,
    pub inspector_subtask_draft: Signal<String>,
    pub inspector_comment_draft: Signal<String>,
    // Unified Activity Timeline & Comments controls (shared across Desktop Canvas, Inspector & Mobile)
    pub activity_filter: Signal<IssuesActivityFilter>,
    pub activity_order: Signal<IssuesActivityOrder>,
    pub activity_expanded_groups: Signal<HashSet<String>>,
    pub activity_quote: Signal<Option<IssuesActivityQuote>>,
    // Mobile NavStack signals
    pub mobile_tab: Signal<MobileIssuesTab>,
    pub mobile_search_query: Signal<String>,
    pub mobile_detail_open: Signal<bool>,
    pub mobile_channel_issues_id: Signal<Option<Uuid>>,
    pub mobile_channel_filter: Signal<Option<Uuid>>,
    pub mobile_project_id: Signal<Option<Uuid>>,
    pub mobile_swiped_id: Signal<Option<Uuid>>,
    // Sync & async guards
    pub loading: Signal<bool>,
    pub busy: Signal<bool>,
    pub error_msg: Signal<Option<String>>,
    pub hydrated_workspace_id: Signal<Option<Uuid>>,
    pub hydrate_seq: Signal<u64>,
    pub next_local_number: Signal<i32>,
    /// Per-issue monotonic mutation generation + last server `updated_at` + recently deleted IDs
    /// to prevent out-of-order `PATCH` responses from overwriting newer state or resurrecting deleted issues.
    pub issue_mutation_seq: Signal<std::collections::HashMap<Uuid, u64>>,
    pub server_updated_at: Signal<std::collections::HashMap<Uuid, chrono::DateTime<Utc>>>,
    pub deleted_issue_ids: Signal<HashSet<Uuid>>,
}

impl Default for IssuesClientState {
    fn default() -> Self {
        Self::new()
    }
}

impl IssuesClientState {
    pub fn new() -> Self {
        let today = Utc::now().date_naive();
        Self {
            issues: signal(Vec::new()),
            projects: signal(Vec::new()),
            cycles: signal(Vec::new()),
            workspace_labels: signal(Vec::new()),
            key_prefix: signal("OAR".to_string()),
            active_nav: signal(IssuesNavSection::AllIssues),
            view_mode: signal(IssuesViewMode::List),
            cycle_summary_collapsed: signal(true),
            selected_cycle_id: signal(None),
            kanban_expanded_empty_cols: signal(HashSet::new()),
            mobile_cycle_status_filter: signal(None),
            mobile_cycle_chart_open: signal(false),
            group_by: signal(IssuesGroupBy::Status),
            show_completed: signal(true),
            collapsed_groups: signal(HashSet::new()),
            checked_ids: signal(HashSet::new()),
            selected_issue_id: signal(None),
            selected_triage_id: signal(None),
            inspector_open: signal(false),
            search_query: signal(String::new()),
            filter_priority: signal(None),
            filter_mine_only: signal(false),
            filter_label: signal(None),
            triage_source_filter: signal(TriageSourceFilter::All),
            triage_sort: signal(TriageSort::Priority),
            triage_unassigned_only: signal(false),
            triage_show_snoozed: signal(false),
            triage_narrow_detail_open: signal(false),
            triage_sidebar_pinned: signal(false),
            triage_merge_query: signal(String::new()),
            triage_comment_draft: signal(String::new()),
            triage_editing_title: signal(false),
            triage_title_draft: signal(String::new()),
            triage_editing_desc: signal(false),
            triage_desc_draft: signal(String::new()),
            triage_stats: signal(TriageSessionStats::default()),
            triage_undo_stack: signal(Vec::new()),
            popover: signal(IssuesPopover::None),
            modal: signal(IssuesModal::None),
            draft_title: signal(String::new()),
            draft_desc: signal(String::new()),
            draft_status: signal(ISSUE_STATUS_TODO.to_string()),
            draft_priority: signal(ISSUE_PRIORITY_HIGH.to_string()),
            draft_assignee_id: signal(None),
            draft_channel_id: signal(None),
            draft_cycle_id: signal(None),
            draft_project_id: signal(None),
            draft_labels: signal(Vec::new()),
            label_picker_query: signal(String::new()),
            label_picker_new_tone: signal("blue".to_string()),
            label_mgr_search: signal(String::new()),
            label_mgr_new_name: signal(String::new()),
            label_mgr_new_desc: signal(String::new()),
            label_mgr_new_tone: signal("blue".to_string()),
            label_mgr_edit_id: signal(None),
            label_mgr_edit_name: signal(String::new()),
            label_mgr_edit_desc: signal(String::new()),
            label_mgr_edit_tone: signal("blue".to_string()),
            draft_source_type: signal(None),
            draft_source_label: signal(None),
            draft_source_quote: signal(None),
            draft_source_message_id: signal(None),
            draft_source_beacon_node_id: signal(None),
            draft_source_support_session_id: signal(None),
            draft_post_card: signal(false),
            draft_create_more: signal(false),
            draft_project_name: signal(String::new()),
            draft_project_desc: signal(String::new()),
            draft_project_status: signal(ISSUE_PROJECT_STATUS_PLANNED.to_string()),
            draft_project_lead_id: signal(None),
            draft_project_start_date: signal(String::new()),
            draft_project_target_date: signal(String::new()),
            draft_project_channel_id: signal(None),
            draft_project_notebook_id: signal(None),
            draft_project_notebook_title: signal(None),
            draft_project_date_error: signal(None),
            project_cal_year: signal(today.year()),
            project_cal_month: signal(today.month()),
            projects_view_mode: signal(IssuesProjectsViewMode::Timeline),
            projects_status_filter: signal(None),
            roadmap_month_offset: signal(0),
            sb_workspace_collapsed: signal(false),
            sb_projects_collapsed: signal(false),
            sb_channels_collapsed: signal(false),
            mobile_projects_mode: signal(MobileProjectsViewMode::Roadmap),
            draft_cycle_name: signal(String::new()),
            git_webhooks: signal(Vec::new()),
            git_webhook_name_draft: signal(String::new()),
            last_created_webhook_url: signal(None),
            git_branch_config: signal(IssueGitBranchConfigDto::default()),
            git_cfg_tab: signal(IssuesGitConfigTab::BranchRules),
            git_cfg_key_prefix: signal("OAR".to_string()),
            git_cfg_format: signal(ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG.to_string()),
            git_cfg_default_prefix: signal("feat".to_string()),
            git_cfg_auto_fix: signal(true),
            git_cfg_cjk_key_only: signal(true),
            branch_editing_issue_id: signal(None),
            branch_edit_draft: signal(String::new()),
            kanban_drop_status: signal(None),
            inspector_title_draft: signal(String::new()),
            inspector_desc_draft: signal(String::new()),
            inspector_editing_desc: signal(false),
            inspector_adding_subtask: signal(false),
            inspector_subtask_draft: signal(String::new()),
            inspector_comment_draft: signal(String::new()),
            activity_filter: signal(IssuesActivityFilter::All),
            activity_order: signal(IssuesActivityOrder::Chronological),
            activity_expanded_groups: signal(HashSet::new()),
            activity_quote: signal(None),
            mobile_tab: signal(MobileIssuesTab::Triage),
            mobile_search_query: signal(String::new()),
            mobile_detail_open: signal(false),
            mobile_channel_issues_id: signal(None),
            mobile_channel_filter: signal(None),
            mobile_project_id: signal(None),
            mobile_swiped_id: signal(None),
            loading: signal(false),
            busy: signal(false),
            error_msg: signal(None),
            hydrated_workspace_id: signal(None),
            hydrate_seq: signal(0),
            next_local_number: signal(155),
            issue_mutation_seq: signal(std::collections::HashMap::new()),
            server_updated_at: signal(std::collections::HashMap::new()),
            deleted_issue_ids: signal(HashSet::new()),
        }
    }

    pub fn triage_count(self) -> u32 {
        let now = Utc::now();
        self.issues.with(|list| {
            list.iter()
                .filter(|i| is_issue_active_triage(i, now))
                .count() as u32
        })
    }

    pub fn snoozed_triage_count(self) -> u32 {
        let now = Utc::now();
        self.issues.with(|list| {
            list.iter()
                .filter(|i| is_issue_snoozed_triage(i, now))
                .count() as u32
        })
    }

    pub fn select_triage_issue(self, id: Uuid, open_narrow_detail: bool) {
        let found = self
            .issues
            .with_untracked(|list| list.iter().find(|i| i.id == id).cloned());
        batch(|| {
            self.selected_triage_id.set(Some(id));
            self.triage_editing_title.set(false);
            self.triage_editing_desc.set(false);
            self.triage_comment_draft.set(String::new());
            self.activity_quote.set(None);
            self.branch_editing_issue_id.set(None);
            self.popover.set(IssuesPopover::None);
            if let Some(iss) = found {
                self.triage_title_draft.set(iss.title);
                self.triage_desc_draft.set(iss.description);
            }
            if open_narrow_detail {
                self.triage_narrow_detail_open.set(true);
            }
        });
    }

    pub fn has_open_modal_or_popover(self) -> bool {
        self.modal.with(|m| !matches!(m, IssuesModal::None))
            || self.popover.with(|p| !matches!(p, IssuesPopover::None))
    }

    pub fn has_open_modal_or_popover_untracked(self) -> bool {
        self.modal
            .with_untracked(|m| !matches!(m, IssuesModal::None))
            || self
                .popover
                .with_untracked(|p| !matches!(p, IssuesPopover::None))
    }

    pub fn dismiss_popovers(self) {
        batch(|| {
            self.popover.set(IssuesPopover::None);
            self.label_picker_query.set(String::new());
        });
    }

    pub fn close_modal(self) {
        self.modal.set(IssuesModal::None);
    }

    pub fn reset_mobile_nav(self) {
        batch(|| {
            self.mobile_detail_open.set(false);
            self.mobile_channel_issues_id.set(None);
            self.mobile_channel_filter.set(None);
            self.mobile_project_id.set(None);
            self.mobile_swiped_id.set(None);
            self.modal.set(IssuesModal::None);
            self.popover.set(IssuesPopover::None);
        });
    }

    pub fn select_issue(self, id: Uuid, open_inspector: bool) {
        let found = self
            .issues
            .with_untracked(|list| list.iter().find(|i| i.id == id).cloned());
        batch(|| {
            self.selected_issue_id.set(Some(id));
            self.inspector_editing_desc.set(false);
            self.inspector_adding_subtask.set(false);
            self.inspector_subtask_draft.set(String::new());
            self.triage_comment_draft.set(String::new());
            self.activity_quote.set(None);
            self.branch_editing_issue_id.set(None);
            if let Some(iss) = found {
                self.inspector_title_draft.set(iss.title);
                self.inspector_desc_draft.set(iss.description);
            }
            if open_inspector {
                self.inspector_open.set(true);
            }
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn prepare_create_draft(
        self,
        title: String,
        desc: String,
        status: &str,
        priority: &str,
        channel_id: Option<Uuid>,
        source_type: Option<String>,
        source_label: Option<String>,
        source_quote: Option<String>,
        source_message_id: Option<Uuid>,
        post_card: bool,
    ) {
        let active_cycle = if status != ISSUE_STATUS_TRIAGE
            && status != ISSUE_STATUS_BACKLOG
            && self.active_nav.get_untracked() == IssuesNavSection::ActiveCycle
        {
            let picked = self.selected_cycle_id.get_untracked();
            self.cycles.with_untracked(|cs| {
                picked
                    .and_then(|id| cs.iter().find(|c| c.id == id).map(|c| c.id))
                    .or_else(|| cs.iter().find(|c| c.status == "active").map(|c| c.id))
                    .or_else(|| cs.first().map(|c| c.id))
            })
        } else {
            None
        };
        let default_proj = match self.active_nav.get_untracked() {
            IssuesNavSection::Project(pid) => Some(pid),
            _ => None,
        };
        batch(|| {
            self.draft_title.set(title);
            self.draft_desc.set(desc);
            self.draft_status.set(status.to_string());
            self.draft_priority.set(priority.to_string());
            self.draft_assignee_id.set(None);
            self.draft_channel_id.set(channel_id);
            self.draft_cycle_id.set(active_cycle);
            self.draft_project_id.set(default_proj);
            self.draft_labels.set(Vec::new());
            self.label_picker_query.set(String::new());
            self.draft_source_type.set(source_type);
            self.draft_source_label.set(source_label);
            self.draft_source_quote.set(source_quote);
            self.draft_source_message_id.set(source_message_id);
            self.draft_source_beacon_node_id.set(None);
            self.draft_source_support_session_id.set(None);
            self.draft_post_card.set(post_card);
            self.draft_create_more.set(false);
            self.popover.set(IssuesPopover::None);
        });
    }

    /// Resets all Create Project fields cleanly. Lead strictly defaults to `None` (unassigned).
    pub fn prepare_create_project_draft(self) {
        batch(|| {
            self.draft_project_name.set(String::new());
            self.draft_project_desc.set(String::new());
            self.draft_project_status
                .set(ISSUE_PROJECT_STATUS_PLANNED.to_string());
            self.draft_project_lead_id.set(None);
            self.draft_project_start_date.set(String::new());
            self.draft_project_target_date.set(String::new());
            self.draft_project_channel_id.set(None);
            self.draft_project_notebook_id.set(None);
            self.draft_project_notebook_title.set(None);
            self.draft_project_date_error.set(None);
            self.popover.set(IssuesPopover::None);
        });
    }

    /// Populates Project form fields from an existing `IssueProjectDto` for editing.
    pub fn prepare_edit_project_draft(self, proj: &IssueProjectDto) {
        batch(|| {
            self.draft_project_name.set(proj.name.clone());
            self.draft_project_desc.set(proj.description.clone());
            self.draft_project_status.set(proj.status.clone());
            self.draft_project_lead_id.set(proj.lead_id);
            self.draft_project_start_date
                .set(proj.start_date.clone().unwrap_or_default());
            self.draft_project_target_date
                .set(proj.target_date.clone().unwrap_or_default());
            self.draft_project_channel_id.set(proj.channel_id);
            self.draft_project_notebook_id.set(proj.notebook_note_id);
            self.draft_project_notebook_title
                .set(proj.notebook_title.clone());
            self.draft_project_date_error.set(None);
            self.popover.set(IssuesPopover::None);
        });
    }

    pub fn clear_for_guest_downgrade(self) {
        self.clear_for_guest_downgrade_with_channels(None);
    }

    pub fn clear_for_guest_downgrade_with_channels(
        self,
        allowed_channel_ids: Option<&HashSet<Uuid>>,
    ) {
        batch(|| {
            // Bump hydrate_seq so any pre-downgrade in-flight `GET /issues` response is discarded.
            self.hydrate_seq.update(|s| *s = s.wrapping_add(1));
            self.loading.set(false);
            self.busy.set(false);
            self.issues.update(|list| {
                list.retain(|i| {
                    let ch_ok = match (i.channel_id, allowed_channel_ids) {
                        (Some(cid), Some(allowed)) => allowed.contains(&cid),
                        (Some(_), None) => true,
                        (None, _) => false,
                    };
                    ch_ok
                        && i.status != ISSUE_STATUS_TRIAGE
                        && i.source_type.as_deref() != Some("beacon")
                });
                for i in list.iter_mut() {
                    i.project_id = None;
                    i.cycle_id = None;
                    i.cycle_name = None;
                    i.notebook_note_id = None;
                    i.notebook_title = None;
                    i.source_beacon_node_id = None;
                }
            });
            let remaining_ids: HashSet<Uuid> = self
                .issues
                .with_untracked(|l| l.iter().map(|i| i.id).collect());
            if self
                .selected_issue_id
                .get_untracked()
                .is_some_and(|sid| !remaining_ids.contains(&sid))
            {
                self.selected_issue_id.set(None);
                self.inspector_open.set(false);
            }
            self.selected_triage_id.set(None);
            let cur_nav = self.active_nav.get_untracked();
            let nav_valid_for_guest = match cur_nav {
                IssuesNavSection::Channel(cid) => {
                    allowed_channel_ids.is_none_or(|a| a.contains(&cid))
                }
                _ => false,
            };
            if !nav_valid_for_guest {
                let first_ch = self
                    .issues
                    .with_untracked(|l| l.iter().find_map(|i| i.channel_id));
                self.active_nav.set(match first_ch {
                    Some(cid) => IssuesNavSection::Channel(cid),
                    None => IssuesNavSection::AllIssues,
                });
            }
            self.mobile_tab.set(MobileIssuesTab::AllIssues);
            self.projects.set(Vec::new());
            self.cycles.set(Vec::new());
            self.selected_cycle_id.set(None);
            self.workspace_labels.update(|lbs| {
                let allowed: HashSet<String> = self.issues.with_untracked(|list| {
                    list.iter()
                        .flat_map(|i| i.labels.iter().map(|l| l.trim().to_ascii_lowercase()))
                        .collect()
                });
                lbs.retain(|l| allowed.contains(&l.name.to_ascii_lowercase()));
            });
            self.filter_label.set(None);
            self.search_query.set(String::new());
            self.mobile_search_query.set(String::new());
            self.git_webhooks.set(Vec::new());
            self.last_created_webhook_url.set(None);
            self.checked_ids.set(HashSet::new());
            self.popover.set(IssuesPopover::None);
            self.modal.set(IssuesModal::None);
            self.triage_show_snoozed.set(false);
            self.triage_narrow_detail_open.set(false);
            self.triage_editing_title.set(false);
            self.triage_editing_desc.set(false);
            self.triage_title_draft.set(String::new());
            self.triage_desc_draft.set(String::new());
            self.triage_comment_draft.set(String::new());
            self.inspector_title_draft.set(String::new());
            self.inspector_desc_draft.set(String::new());
            self.inspector_subtask_draft.set(String::new());
            self.inspector_comment_draft.set(String::new());
            self.activity_quote.set(None);
            self.draft_title.set(String::new());
            self.draft_desc.set(String::new());
            self.draft_assignee_id.set(None);
            self.draft_channel_id.set(None);
            self.draft_cycle_id.set(None);
            self.draft_labels.set(Vec::new());
            self.draft_source_type.set(None);
            self.draft_source_label.set(None);
            self.draft_source_quote.set(None);
            self.draft_source_message_id.set(None);
            self.draft_source_beacon_node_id.set(None);
            self.draft_source_support_session_id.set(None);
            self.draft_post_card.set(false);
            self.draft_create_more.set(false);
            self.draft_cycle_name.set(String::new());
            self.draft_project_id.set(None);
            self.prepare_create_project_draft();
            self.triage_undo_stack.set(Vec::new());
            self.mobile_detail_open.set(false);
            self.mobile_channel_issues_id.set(None);
            self.mobile_channel_filter.set(None);
            self.mobile_project_id.set(None);
            self.issue_mutation_seq
                .set(std::collections::HashMap::new());
            self.server_updated_at.set(std::collections::HashMap::new());
            self.deleted_issue_ids.set(HashSet::new());
        });
    }

    pub fn reset(self) {
        batch(|| {
            self.issues.set(Vec::new());
            self.projects.set(Vec::new());
            self.cycles.set(Vec::new());
            self.workspace_labels.set(Vec::new());
            self.filter_label.set(None);
            self.draft_labels.set(Vec::new());
            self.label_picker_query.set(String::new());
            self.label_mgr_search.set(String::new());
            self.label_mgr_new_name.set(String::new());
            self.label_mgr_new_desc.set(String::new());
            self.label_mgr_edit_id.set(None);
            self.git_webhooks.set(Vec::new());
            self.git_webhook_name_draft.set(String::new());
            self.last_created_webhook_url.set(None);
            self.git_branch_config
                .set(IssueGitBranchConfigDto::default());
            self.git_cfg_tab.set(IssuesGitConfigTab::BranchRules);
            self.git_cfg_key_prefix.set("OAR".to_string());
            self.git_cfg_format
                .set(ISSUE_BRANCH_FORMAT_TYPE_KEY_SLUG.to_string());
            self.git_cfg_default_prefix.set("feat".to_string());
            self.git_cfg_auto_fix.set(true);
            self.git_cfg_cjk_key_only.set(true);
            self.branch_editing_issue_id.set(None);
            self.branch_edit_draft.set(String::new());
            self.active_nav.set(IssuesNavSection::AllIssues);
            self.view_mode.set(IssuesViewMode::List);
            self.cycle_summary_collapsed.set(true);
            self.selected_cycle_id.set(None);
            self.kanban_expanded_empty_cols.set(HashSet::new());
            self.mobile_cycle_status_filter.set(None);
            self.mobile_cycle_chart_open.set(false);
            self.group_by.set(IssuesGroupBy::Status);
            self.show_completed.set(true);
            self.collapsed_groups.set(HashSet::new());
            self.checked_ids.set(HashSet::new());
            self.selected_issue_id.set(None);
            self.selected_triage_id.set(None);
            self.inspector_open.set(false);
            self.search_query.set(String::new());
            self.filter_priority.set(None);
            self.filter_mine_only.set(false);
            self.triage_source_filter.set(TriageSourceFilter::All);
            self.triage_sort.set(TriageSort::Priority);
            self.triage_unassigned_only.set(false);
            self.triage_show_snoozed.set(false);
            self.triage_narrow_detail_open.set(false);
            self.triage_merge_query.set(String::new());
            self.triage_comment_draft.set(String::new());
            self.activity_filter.set(IssuesActivityFilter::All);
            self.activity_order.set(IssuesActivityOrder::Chronological);
            self.activity_expanded_groups.set(HashSet::new());
            self.activity_quote.set(None);
            self.triage_editing_title.set(false);
            self.triage_title_draft.set(String::new());
            self.triage_editing_desc.set(false);
            self.triage_desc_draft.set(String::new());
            self.triage_stats.set(TriageSessionStats::default());
            self.triage_undo_stack.set(Vec::new());
            self.popover.set(IssuesPopover::None);
            self.modal.set(IssuesModal::None);
            self.mobile_detail_open.set(false);
            self.mobile_channel_issues_id.set(None);
            self.mobile_channel_filter.set(None);
            self.mobile_project_id.set(None);
            self.mobile_swiped_id.set(None);
            self.projects_view_mode
                .set(IssuesProjectsViewMode::Timeline);
            self.projects_status_filter.set(None);
            self.roadmap_month_offset.set(0);
            self.sb_workspace_collapsed.set(false);
            self.sb_projects_collapsed.set(false);
            self.sb_channels_collapsed.set(false);
            self.mobile_projects_mode
                .set(MobileProjectsViewMode::Roadmap);
            self.prepare_create_project_draft();
            self.loading.set(false);
            self.busy.set(false);
            self.error_msg.set(None);
            self.hydrated_workspace_id.set(None);
            self.hydrate_seq.update(|s| *s = s.wrapping_add(1));
            self.issue_mutation_seq
                .set(std::collections::HashMap::new());
            self.server_updated_at.set(std::collections::HashMap::new());
            self.deleted_issue_ids.set(HashSet::new());
        });
    }
}

/// Deterministic offline/sandbox demo data matching Quiet Precision v5.0 fixtures.
pub fn build_demo_issues_fixture(
    workspace_id: Uuid,
    channels: &[(Uuid, String)],
    me_id: Option<Uuid>,
    me_name: &str,
) -> (Vec<IssueDto>, Vec<IssueProjectDto>, Vec<IssueCycleDto>) {
    let now = Utc::now();
    let ch_eng = channels
        .iter()
        .find(|(_, n)| n == "engineering")
        .or_else(|| channels.first())
        .cloned();
    let ch_des = channels
        .iter()
        .find(|(_, n)| n == "product-design")
        .or_else(|| channels.get(1))
        .or(ch_eng.as_ref())
        .cloned();

    let cycle_id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0012);
    let proj_issues_id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101);
    let proj_qp_id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0102);

    let today = now.date_naive();
    let d_fmt = |days_offset: i64| -> String {
        (today + Duration::days(days_offset))
            .format("%Y-%m-%d")
            .to_string()
    };

    let proj_issues = IssueProjectDto {
        id: proj_issues_id,
        workspace_id,
        name: "OarChat Issues MVP".into(),
        description:
            "Linear-grade issue tracking fused with channels, E2EE Notebook, and 4-Role RBAC."
                .into(),
        status: ISSUE_PROJECT_STATUS_IN_PROGRESS.into(),
        lead_id: me_id,
        lead_name: Some(me_name.to_string()),
        start_date: Some(d_fmt(-14)),
        target_date: Some(d_fmt(24)),
        channel_id: ch_des.as_ref().map(|c| c.0),
        channel_name: ch_des.as_ref().map(|c| c.1.clone()),
        notebook_note_id: None,
        notebook_title: Some("E2EE · Issues Spec v1.0".into()),
        issue_count: 4,
        done_count: 1,
        created_at: now - Duration::days(14),
    };
    let proj_qp = IssueProjectDto {
        id: proj_qp_id,
        workspace_id,
        name: "Quiet Precision v5.1 Polish".into(),
        description:
            "4pt grid, 14.1:1 AAA contrast, <55 MB idle RAM, and resilient SQLite WAL sync.".into(),
        status: ISSUE_PROJECT_STATUS_NEAR_LAUNCH.into(),
        lead_id: me_id,
        lead_name: Some(me_name.to_string()),
        start_date: Some(d_fmt(-22)),
        target_date: Some(d_fmt(10)),
        channel_id: ch_eng.as_ref().map(|c| c.0),
        channel_name: ch_eng.as_ref().map(|c| c.1.clone()),
        notebook_note_id: None,
        notebook_title: Some("E2EE · v5.1 Audit Checklist".into()),
        issue_count: 3,
        done_count: 2,
        created_at: now - Duration::days(21),
    };
    let proj_planned = IssueProjectDto {
        id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0103),
        workspace_id,
        name: "Pulse Funnel & Retention".into(),
        description:
            "Cookie-free conversion funnels, attribution breakdown, and three-layer anomaly defense."
                .into(),
        status: ISSUE_PROJECT_STATUS_PLANNED.into(),
        lead_id: None,
        lead_name: None,
        start_date: Some(d_fmt(18)),
        target_date: Some(d_fmt(65)),
        channel_id: ch_des.as_ref().map(|c| c.0),
        channel_name: ch_des.as_ref().map(|c| c.1.clone()),
        notebook_note_id: None,
        notebook_title: None,
        issue_count: 6,
        done_count: 0,
        created_at: now - Duration::days(5),
    };
    let proj_done = IssueProjectDto {
        id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0104),
        workspace_id,
        name: "Mobile Liquid Glass Shell".into(),
        description:
            "320px accessibility scaling, Bottom Sheet touch choreography, and offline SQLite cache."
                .into(),
        status: ISSUE_PROJECT_STATUS_COMPLETED.into(),
        lead_id: me_id,
        lead_name: Some(me_name.to_string()),
        start_date: Some(d_fmt(-28)),
        target_date: Some(d_fmt(-2)),
        channel_id: ch_des.as_ref().map(|c| c.0),
        channel_name: ch_des.as_ref().map(|c| c.1.clone()),
        notebook_note_id: None,
        notebook_title: Some("E2EE · Quiet Precision v5".into()),
        issue_count: 8,
        done_count: 8,
        created_at: now - Duration::days(28),
    };
    let proj_unscheduled = IssueProjectDto {
        id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0105),
        workspace_id,
        name: "Enterprise SSO / SCIM Sync".into(),
        description: "Okta & Entra ID incremental directory sync with tamper-evident audit trails."
            .into(),
        status: ISSUE_PROJECT_STATUS_PLANNED.into(),
        lead_id: None,
        lead_name: None,
        start_date: None,
        target_date: None,
        channel_id: None,
        channel_name: None,
        notebook_note_id: None,
        notebook_title: None,
        issue_count: 0,
        done_count: 0,
        created_at: now - Duration::days(2),
    };

    let mk = |num: i32,
              title: &str,
              desc: &str,
              status: &str,
              priority: &str,
              ch: Option<&(Uuid, String)>,
              proj: Option<Uuid>,
              cyc: Option<Uuid>,
              labels: &[&str],
              src: Option<(&str, &str, &str)>,
              pr: Option<&str>,
              subs: &[(&str, bool)]| {
        let id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0001_0000 + num as u128);
        let key = format!("OAR-{num}");
        let subtasks = subs
            .iter()
            .enumerate()
            .map(|(idx, (t, d))| IssueSubtaskDto {
                id: Uuid::from_u128(
                    0x1550_0000_0000_4000_8000_0000_0002_0000 + (num as u128) * 10 + idx as u128,
                ),
                issue_id: id,
                title: (*t).to_string(),
                done: *d,
                sort_order: idx as i32,
                created_at: now - Duration::hours(2),
            })
            .collect();
        IssueDto {
            id,
            workspace_id,
            number: num,
            key: key.clone(),
            title: title.to_string(),
            description: desc.to_string(),
            status: status.to_string(),
            priority: priority.to_string(),
            assignee_id: me_id,
            assignee_name: Some(me_name.to_string()),
            creator_id: me_id,
            creator_name: me_name.to_string(),
            channel_id: ch.map(|c| c.0),
            channel_name: ch.map(|c| c.1.clone()),
            project_id: proj,
            cycle_id: cyc,
            cycle_name: cyc.map(|_| "Cycle 12".to_string()),
            labels: labels.iter().map(|s| (*s).to_string()).collect(),
            source_type: src.map(|s| s.0.to_string()),
            source_label: src.map(|s| s.1.to_string()),
            source_quote: src.map(|s| s.2.to_string()),
            source_message_id: None,
            source_beacon_node_id: src
                .filter(|s| s.0 == "beacon")
                .map(|_| "prod-eu-01".to_string()),
            source_support_session_id: None,
            snoozed_until: None,
            notebook_note_id: None,
            notebook_title: proj.map(|_| "E2EE · Issues Spec v1.0".to_string()),
            git_branch: generate_issue_git_branch(
                &IssueGitBranchConfigDto::default(),
                &key,
                title,
                &labels.iter().map(|s| (*s).to_string()).collect::<Vec<_>>(),
                Some(me_name),
            ),
            git_branch_custom: false,
            pr_ref: pr.map(ToString::to_string),
            card_message_id: None,
            subtasks,
            activities: vec![IssueActivityDto {
                id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0003_0000 + num as u128),
                issue_id: id,
                actor_id: me_id,
                actor_name: me_name.to_string(),
                kind: "system".into(),
                body: format!("Created {key}"),
                created_at: now - Duration::minutes((num % 50 + 5) as i64),
            }],
            created_at: now - Duration::hours((num % 24 + 1) as i64),
            updated_at: now - Duration::minutes((num % 45 + 3) as i64),
        }
    };

    let issues = vec![
        mk(
            151,
            "prod-eu-01 SQLite WAL checkpoint P99 > 850ms",
            "Escalated from OarChat Beacon. Tune wal_autocheckpoint and offload passive checkpoints.",
            ISSUE_STATUS_TRIAGE,
            ISSUE_PRIORITY_URGENT,
            ch_eng.as_ref(),
            Some(proj_qp_id),
            None,
            &["Incident", "Rust"],
            Some((
                "beacon",
                "Beacon · prod-eu-01",
                "Node prod-eu-01 (Frankfurt) triggered WAL checkpoint threshold: P99 = 892ms.",
            )),
            None,
            &[
                ("Inspect WAL frame distribution", true),
                ("Switch to async passive checkpoint", false),
            ],
        ),
        mk(
            152,
            "Safari 18 ITP drops SAML 2.0 callback cookie",
            "Escalated from Live Support #SUP-892. Switch IdP POST callback to short-lived code exchange.",
            ISSUE_STATUS_TRIAGE,
            ISSUE_PRIORITY_HIGH,
            ch_eng.as_ref(),
            Some(proj_qp_id),
            None,
            &["Support", "Security"],
            Some((
                "support",
                "Live Support · #SUP-892",
                "Customer reported blank screen after Okta redirect on Safari 18 until refresh.",
            )),
            None,
            &[],
        ),
        mk(
            153,
            "Support J/K navigation and X batch selection in Issues list",
            "Align with Linear keyboard flow to accelerate daily standups and rapid triage sessions.",
            ISSUE_STATUS_TRIAGE,
            ISSUE_PRIORITY_LOW,
            ch_des.as_ref(),
            Some(proj_issues_id),
            None,
            &["UI", "Desktop"],
            Some((
                "chat",
                "#product-design",
                "During standups with 20+ issues, pure keyboard status transitions save a ton of time.",
            )),
            None,
            &[],
        ),
        mk(
            142,
            "Fix SQLite WAL offline outbox reconnect race",
            "Ensure inflight_epoch optimistic lock prevents duplicate sends during Wi-Fi reconnect.",
            ISSUE_STATUS_IN_PROGRESS,
            ISSUE_PRIORITY_URGENT,
            ch_eng.as_ref(),
            Some(proj_qp_id),
            Some(cycle_id),
            &["Rust", "Sync"],
            Some(("chat", "#engineering", "Converted from channel discussion")),
            Some("PR 418"),
            &[
                ("Add offline reconnect regression test", true),
                ("Add inflight_epoch optimistic lock", true),
                ("Verify iOS/Android background resume", false),
            ],
        ),
        mk(
            145,
            "Design Mobile Liquid Glass dock & Issues Bottom Sheets",
            "Strict Quiet Precision v5.0: >=44pt targets, Bottom Sheet pickers, centered confirm dialog for delete.",
            ISSUE_STATUS_IN_PROGRESS,
            ISSUE_PRIORITY_HIGH,
            ch_des.as_ref(),
            Some(proj_issues_id),
            Some(cycle_id),
            &["Design", "Mobile"],
            None,
            None,
            &[
                ("Alabaster & Obsidian sheet tokens", true),
                ("Single-hand triage cards", true),
            ],
        ),
        mk(
            146,
            "Implement docked ChannelIssues right inspector panel",
            "Matches RightPanel::ChannelNotebook 364pt ceramic floating island in desktop_island.rs.",
            ISSUE_STATUS_IN_REVIEW,
            ISSUE_PRIORITY_HIGH,
            ch_des.as_ref(),
            Some(proj_issues_id),
            Some(cycle_id),
            &["UI", "Desktop"],
            None,
            Some("PR 422"),
            &[("180ms easeOutCubic drawer motion", true)],
        ),
        mk(
            148,
            "Extend local SQLite FTS5 cache for 0ms offline issue search",
            "Index issue key, title, description, and labels in issues_fts for instant Cmd+K results.",
            ISSUE_STATUS_TODO,
            ISSUE_PRIORITY_HIGH,
            ch_eng.as_ref(),
            Some(proj_issues_id),
            Some(cycle_id),
            &["Backend", "Search"],
            None,
            None,
            &[],
        ),
        mk(
            150,
            "GitHub / GitLab webhook branch auto-state transition",
            "Auto-move OAR-xxx issues to In Review on PR open and Done on merge (validated via net_guard.rs).",
            ISSUE_STATUS_BACKLOG,
            ISSUE_PRIORITY_LOW,
            ch_eng.as_ref(),
            Some(proj_issues_id),
            None,
            &["Integrations"],
            None,
            None,
            &[],
        ),
        mk(
            138,
            "Keep desktop idle RAM below 55 MB with 10k cached messages",
            "Verified 54.8 MB idle RAM on Apple Silicon with SQLite WAL enabled.",
            ISSUE_STATUS_DONE,
            ISSUE_PRIORITY_MEDIUM,
            ch_eng.as_ref(),
            Some(proj_qp_id),
            Some(cycle_id),
            &["Perf", "Rust"],
            None,
            Some("PR 409"),
            &[("Cap in-RAM channel cache to 6", true)],
        ),
    ];

    let cycle = IssueCycleDto {
        id: cycle_id,
        workspace_id,
        name: "Cycle 12".into(),
        status: "active".into(),
        starts_at: now - Duration::days(10),
        ends_at: now + Duration::days(4),
        total_count: 5,
        done_count: 1,
        in_progress_count: 3,
        burnup_points: vec![
            IssueBurnupPointDto {
                label: "D1".into(),
                scope: 4,
                in_progress: 1,
                completed: 0,
            },
            IssueBurnupPointDto {
                label: "D4".into(),
                scope: 4,
                in_progress: 2,
                completed: 0,
            },
            IssueBurnupPointDto {
                label: "D7".into(),
                scope: 5,
                in_progress: 3,
                completed: 1,
            },
            IssueBurnupPointDto {
                label: "D10".into(),
                scope: 5,
                in_progress: 4,
                completed: 1,
            },
        ],
    };

    let next_cycle = IssueCycleDto {
        id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0013),
        workspace_id,
        name: "Cycle 13".into(),
        status: "upcoming".into(),
        starts_at: now + Duration::days(4),
        ends_at: now + Duration::days(18),
        total_count: 0,
        done_count: 0,
        in_progress_count: 0,
        burnup_points: Vec::new(),
    };

    (
        issues,
        vec![
            proj_issues,
            proj_qp,
            proj_planned,
            proj_done,
            proj_unscheduled,
        ],
        vec![cycle, next_cycle],
    )
}

/// Builds a rich workspace label catalog for offline mode and merges any legacy labels
/// present on hydrated issues so every attached label is always visible & editable.
pub fn build_workspace_labels_from_issues(
    workspace_id: Uuid,
    issues: &[IssueDto],
    include_defaults: bool,
) -> Vec<IssueLabelDto> {
    let now = Utc::now();
    let mut usage: std::collections::HashMap<String, (String, u32)> =
        std::collections::HashMap::new();
    for iss in issues {
        for lb in &iss.labels {
            let key = lb.trim().to_ascii_lowercase();
            if key.is_empty() {
                continue;
            }
            let e = usage.entry(key).or_insert_with(|| (lb.clone(), 0));
            e.1 += 1;
        }
    }

    let defaults: &[(&str, &str, &str)] = &[
        ("bug", "red", "Defects & regression fixes"),
        ("Security", "red", "Zero-Peek privacy & RBAC hardening"),
        ("Incident", "red", "Production incidents & escalations"),
        ("beacon", "amber", "Beacon node alerts & monitoring"),
        ("Support", "amber", "Live Support customer escalations"),
        ("Mobile", "amber", "iOS / Android touch ergonomics"),
        ("Rust", "blue", "Native Rust engine & core runtime"),
        ("Desktop", "blue", "Desktop shell & windowing"),
        ("Backend", "blue", "Server API, SQL & sync"),
        ("Perf", "green", "Latency, RAM & render performance"),
        ("Sync", "green", "Offline cache & real-time sync"),
        ("Design", "purple", "Quiet Precision UI & motion"),
        ("UI", "purple", "Components & layout polish"),
        ("Integrations", "purple", "Webhooks, bots & external apps"),
    ];

    let mut out: Vec<IssueLabelDto> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut idx = 1u128;

    if include_defaults {
        for &(name, tone, desc) in defaults {
            let key = name.to_ascii_lowercase();
            if seen.insert(key.clone()) {
                let (display, cnt) = usage
                    .get(&key)
                    .map_or((name.to_string(), 0), |(d, c)| (d.clone(), *c));
                out.push(IssueLabelDto {
                    id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_7000 + idx),
                    workspace_id,
                    name: display,
                    color_token: tone.to_string(),
                    description: desc.to_string(),
                    issue_count: cnt,
                    created_at: now,
                    updated_at: now,
                });
                idx += 1;
            }
        }
    }

    for (key, (display, cnt)) in usage {
        if seen.insert(key) {
            out.push(IssueLabelDto {
                id: Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_7000 + idx),
                workspace_id,
                name: display.clone(),
                color_token: default_issue_label_tone(&display).to_string(),
                description: String::new(),
                issue_count: cnt,
                created_at: now,
                updated_at: now,
            });
            idx += 1;
        }
    }

    out.sort_by(|a, b| {
        b.issue_count.cmp(&a.issue_count).then_with(|| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
        })
    });
    out
}
