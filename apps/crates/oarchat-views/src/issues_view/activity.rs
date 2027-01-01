//! Unified Issues Activity Timeline & Comments (Quiet Precision v5.0).
//!
//! Shared 1:1 across:
//! - Desktop Triage & Issue Reading Canvas (`ActivitySurfaceMode::DesktopCanvas`)
//! - Desktop Narrow Right Inspector 344–364px (`ActivitySurfaceMode::DesktopInspector`)
//! - Mobile Issue Detail 390px & 320px·130% (`ActivitySurfaceMode::MobileDetail`)
//!
//! Features:
//! - Full bilingual localization for legacy + structured field-change audit events.
//! - Concrete before -> after semantic diff value pills.
//! - Smart short-window coalescing of consecutive same-actor, same-field edits with inline
//!   expandable step-by-step history.
//! - Chronological-first ordering (flowing naturally into bottom composer) + filter (`All` /
//!   `Comments`) + sort toggle (`Oldest` / `Newest`).
//! - Hairline vertical timeline spine visually separating whisper-quiet system icon nodes from
//!   elevated ceramic human comment cards with role pills, quote replies, copy & RBAC delete.

use crate::issues_api;
use crate::issues_state::{
    IssuesActivityFilter, IssuesActivityOrder, IssuesActivityQuote, IssuesModal,
};
use crate::issues_view::{
    copy_to_clipboard_with_toast, format_relative_short, priority_label_key, status_label_key,
};
use crate::row_hover_wash;
use crate::state::ClientStore;
use chrono::{DateTime, Local, Utc};
use nsh_core::element::{Composition, SubmitBehavior, input};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_PRIORITY_HIGH, ISSUE_PRIORITY_URGENT, ISSUE_STATUS_CANCELED, ISSUE_STATUS_DONE,
    ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE,
    IssueActivityDto, IssueDto,
};
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    TideAdaptivePalette as P, TideIcon as I, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

const COALESCE_WINDOW_SECS: i64 = 600;
const DIFF_ARROW: &str = "\u{2192}";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActivitySurfaceMode {
    DesktopCanvas,
    DesktopInspector,
    MobileDetail,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CoalesceField {
    Assignee,
    Status,
    Priority,
    Cycle,
    Project,
    Channel,
    Labels,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PillTone {
    Neutral,
    MutedStrike,
    Accent,
    Amber,
    Green,
    Red,
    Purple,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSystemEvent {
    Created {
        source: CreatedSource,
    },
    StatusChange {
        from: String,
        to: String,
    },
    PriorityChange {
        from: Option<String>,
        to: String,
    },
    AssigneeChange {
        from: Option<String>,
        to: Option<String>,
        legacy_unknown: bool,
    },
    CycleChange {
        from: Option<String>,
        to: Option<String>,
    },
    ProjectChange {
        from: Option<String>,
        to: Option<String>,
    },
    ChannelChange {
        from: Option<String>,
        to: Option<String>,
    },
    LabelsChange {
        summary: Option<String>,
    },
    TriageAcceptedCycle,
    TriageAcceptedProgress,
    TriageMovedBacklog,
    TriageDeclined {
        reason: Option<String>,
    },
    TriageRestored,
    TriageSnoozed {
        until: String,
    },
    TriageMergedInto {
        target: String,
    },
    GitAutomation {
        pr_ref: Option<String>,
        next_status: String,
    },
    Raw(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatedSource {
    Chat,
    Beacon,
    Support,
    Key(String),
}

impl ParsedSystemEvent {
    pub fn coalesce_field(&self) -> Option<CoalesceField> {
        match self {
            Self::AssigneeChange { .. } => Some(CoalesceField::Assignee),
            Self::StatusChange { .. } => Some(CoalesceField::Status),
            Self::PriorityChange { .. } => Some(CoalesceField::Priority),
            Self::CycleChange { .. } => Some(CoalesceField::Cycle),
            Self::ProjectChange { .. } => Some(CoalesceField::Project),
            Self::ChannelChange { .. } => Some(CoalesceField::Channel),
            Self::LabelsChange { .. } => Some(CoalesceField::Labels),
            _ => None,
        }
    }

    fn node_icon_and_tone(&self) -> (I, PillTone) {
        match self {
            Self::Created { .. } => (I::Sparkles, PillTone::Accent),
            Self::AssigneeChange { .. } => (I::User, PillTone::Purple),
            Self::StatusChange { to, .. } => (I::Clock, status_pill_tone(to)),
            Self::PriorityChange { to, .. } => (I::ArrowUp, priority_pill_tone(to)),
            Self::CycleChange { .. } => (I::RefreshCw, PillTone::Accent),
            Self::ProjectChange { .. } => (I::Layers, PillTone::Accent),
            Self::ChannelChange { .. } => (I::Hash, PillTone::Accent),
            Self::LabelsChange { .. } => (I::Bookmark, PillTone::Accent),
            Self::TriageAcceptedCycle | Self::TriageAcceptedProgress => (I::Check, PillTone::Green),
            Self::TriageMovedBacklog | Self::TriageRestored => (I::Inbox, PillTone::Accent),
            Self::TriageSnoozed { .. } => (I::Clock, PillTone::Amber),
            Self::TriageDeclined { .. } => (I::Close, PillTone::Red),
            Self::TriageMergedInto { .. } => (I::Link, PillTone::Purple),
            Self::GitAutomation { .. } => (I::Code, PillTone::Green),
            Self::Raw(_) => (I::Activity, PillTone::Neutral),
        }
    }
}

pub fn parse_system_activity(body: &str) -> ParsedSystemEvent {
    let t = body.trim();
    if t.contains("from chat message") {
        return ParsedSystemEvent::Created {
            source: CreatedSource::Chat,
        };
    }
    if t.contains("from Beacon") || t.contains("from beacon") {
        return ParsedSystemEvent::Created {
            source: CreatedSource::Beacon,
        };
    }
    if t.contains("from Live Support") || t.contains("from support") {
        return ParsedSystemEvent::Created {
            source: CreatedSource::Support,
        };
    }
    if let Some(key) = t.strip_prefix("Created ")
        && !key.contains(' ')
    {
        return ParsedSystemEvent::Created {
            source: CreatedSource::Key(key.to_string()),
        };
    }
    if let Some(rest) = t.strip_prefix("Changed status from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::StatusChange {
            from: from.trim().to_string(),
            to: to.trim().to_string(),
        };
    }
    if let Some(rest) = t.strip_prefix("Changed priority from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::PriorityChange {
            from: Some(from.trim().to_string()),
            to: to.trim().to_string(),
        };
    }
    if let Some(to) = t.strip_prefix("Changed priority to ") {
        return ParsedSystemEvent::PriorityChange {
            from: None,
            to: to.trim().to_string(),
        };
    }
    if let Some(rest) = t.strip_prefix("Changed assignee from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::AssigneeChange {
            from: Some(from.trim().to_string()),
            to: Some(to.trim().to_string()),
            legacy_unknown: false,
        };
    }
    if let Some(to) = t.strip_prefix("Assigned to ") {
        return ParsedSystemEvent::AssigneeChange {
            from: None,
            to: Some(to.trim().to_string()),
            legacy_unknown: false,
        };
    }
    if let Some(from) = t.strip_prefix("Unassigned ") {
        return ParsedSystemEvent::AssigneeChange {
            from: Some(from.trim().to_string()),
            to: None,
            legacy_unknown: false,
        };
    }
    if t == "Updated assignee" {
        return ParsedSystemEvent::AssigneeChange {
            from: None,
            to: None,
            legacy_unknown: true,
        };
    }
    if t == "Cleared assignee" {
        return ParsedSystemEvent::AssigneeChange {
            from: None,
            to: None,
            legacy_unknown: false,
        };
    }
    if let Some(rest) = t.strip_prefix("Changed cycle from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::CycleChange {
            from: Some(from.trim().to_string()),
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(to) = t.strip_prefix("Added to cycle ") {
        return ParsedSystemEvent::CycleChange {
            from: None,
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(from) = t.strip_prefix("Removed from cycle ") {
        return ParsedSystemEvent::CycleChange {
            from: Some(from.trim().to_string()),
            to: None,
        };
    }
    if t == "Cleared cycle" {
        return ParsedSystemEvent::CycleChange {
            from: None,
            to: None,
        };
    }
    if let Some(rest) = t.strip_prefix("Changed project from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::ProjectChange {
            from: Some(from.trim().to_string()),
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(to) = t.strip_prefix("Added to project ") {
        return ParsedSystemEvent::ProjectChange {
            from: None,
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(from) = t.strip_prefix("Removed from project ") {
        return ParsedSystemEvent::ProjectChange {
            from: Some(from.trim().to_string()),
            to: None,
        };
    }
    if t == "Cleared project" {
        return ParsedSystemEvent::ProjectChange {
            from: None,
            to: None,
        };
    }
    if let Some(rest) = t.strip_prefix("Changed channel from ")
        && let Some((from, to)) = rest.split_once(" to ")
    {
        return ParsedSystemEvent::ChannelChange {
            from: Some(from.trim().to_string()),
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(to) = t.strip_prefix("Linked channel ") {
        return ParsedSystemEvent::ChannelChange {
            from: None,
            to: Some(to.trim().to_string()),
        };
    }
    if let Some(from) = t.strip_prefix("Unlinked channel ") {
        return ParsedSystemEvent::ChannelChange {
            from: Some(from.trim().to_string()),
            to: None,
        };
    }
    if t == "Unlinked channel" {
        return ParsedSystemEvent::ChannelChange {
            from: None,
            to: None,
        };
    }
    if let Some(rest) = t.strip_prefix("Updated labels: ") {
        return ParsedSystemEvent::LabelsChange {
            summary: Some(rest.trim().to_string()),
        };
    }
    if t == "Cleared labels" {
        return ParsedSystemEvent::LabelsChange { summary: None };
    }
    match t {
        "Accepted from Triage into active cycle" => return ParsedSystemEvent::TriageAcceptedCycle,
        "Accepted from Triage directly into In Progress" => {
            return ParsedSystemEvent::TriageAcceptedProgress;
        }
        "Moved from Triage to Backlog" => return ParsedSystemEvent::TriageMovedBacklog,
        "Declined and archived from Triage" => {
            return ParsedSystemEvent::TriageDeclined { reason: None };
        }
        "Restored to Triage (undo)" => return ParsedSystemEvent::TriageRestored,
        _ => {}
    }
    if let Some(reason) = t.strip_prefix("Declined from Triage: ") {
        return ParsedSystemEvent::TriageDeclined {
            reason: Some(reason.trim().to_string()),
        };
    }
    if let Some(until) = t.strip_prefix("Snoozed in Triage until ") {
        return ParsedSystemEvent::TriageSnoozed {
            until: until.trim().to_string(),
        };
    }
    if let Some(target) = t.strip_prefix("Merged into ") {
        return ParsedSystemEvent::TriageMergedInto {
            target: target.trim().to_string(),
        };
    }
    if let Some(target) = t.strip_prefix("Marked as duplicate and merged into ") {
        return ParsedSystemEvent::TriageMergedInto {
            target: target.trim().to_string(),
        };
    }
    if let Some(rest) = t.strip_prefix("Git ")
        && let Some((lhs, next_status)) = rest.split_once("-> moved to ")
    {
        let pr_ref = lhs.find('(').and_then(|s| {
            lhs[s + 1..]
                .find(')')
                .map(|e| lhs[s + 1..s + 1 + e].trim().to_string())
        });
        return ParsedSystemEvent::GitAutomation {
            pr_ref,
            next_status: next_status.trim().to_string(),
        };
    }
    ParsedSystemEvent::Raw(body.to_string())
}

/// Translates known English backend/system activity strings into the active UI locale while
/// preserving user-authored comments verbatim.
pub fn localize_issue_activity_body(store: ClientStore, kind: &str, body: &str) -> String {
    if kind != "system" {
        return body.to_string();
    }
    match parse_system_activity(body) {
        ParsedSystemEvent::Created { source } => match source {
            CreatedSource::Chat => store.tr("issuesActCreatedChat"),
            CreatedSource::Beacon => store.tr("issuesActCreatedBeacon"),
            CreatedSource::Support => store.tr("issuesActCreatedSupport"),
            CreatedSource::Key(k) => store.tr_args("issuesActCreated", &[("key", &k)]),
        },
        ParsedSystemEvent::StatusChange { from, to } => format!(
            "{} {} {DIFF_ARROW} {}",
            store.tr("issuesActVerbStatusFrom"),
            store.tr(status_label_key(&from)),
            store.tr(status_label_key(&to))
        ),
        ParsedSystemEvent::PriorityChange { from, to } => match from {
            Some(old) => format!(
                "{} {} {DIFF_ARROW} {}",
                store.tr("issuesActVerbPriorityFrom"),
                store.tr(priority_label_key(&old)),
                store.tr(priority_label_key(&to))
            ),
            None => format!(
                "{} {}",
                store.tr("issuesActVerbPriorityTo"),
                store.tr(priority_label_key(&to))
            ),
        },
        ParsedSystemEvent::AssigneeChange {
            from,
            to,
            legacy_unknown,
        } => match (from, to) {
            (Some(old), Some(new)) => format!(
                "{} {} {DIFF_ARROW} {}",
                store.tr("issuesActVerbAssigneeFrom"),
                old,
                new
            ),
            (None, Some(new)) => format!("{} {}", store.tr("issuesActVerbAssignedTo"), new),
            (Some(old), None) => format!("{} {}", store.tr("issuesActVerbUnassigned"), old),
            (None, None) if legacy_unknown => store.tr("issuesActVerbUpdatedAssignee"),
            (None, None) => store.tr("issuesActVerbClearedAssignee"),
        },
        ParsedSystemEvent::CycleChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => format!(
                "{} {} {DIFF_ARROW} {}",
                store.tr("issuesActVerbCycleFrom"),
                old,
                new
            ),
            (None, Some(new)) => format!("{} {}", store.tr("issuesActVerbCycleAdded"), new),
            (Some(old), None) => format!("{} {}", store.tr("issuesActVerbCycleRemoved"), old),
            (None, None) => store.tr("issuesActCoalescedCycle"),
        },
        ParsedSystemEvent::ProjectChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => format!(
                "{} {} {DIFF_ARROW} {}",
                store.tr("issuesActVerbProjectFrom"),
                old,
                new
            ),
            (None, Some(new)) => format!("{} {}", store.tr("issuesActVerbProjectAdded"), new),
            (Some(old), None) => format!("{} {}", store.tr("issuesActVerbProjectRemoved"), old),
            (None, None) => store.tr("issuesActCoalescedProject"),
        },
        ParsedSystemEvent::ChannelChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => format!(
                "{} {} {DIFF_ARROW} {}",
                store.tr("issuesActVerbChannelFrom"),
                old,
                new
            ),
            (None, Some(new)) => format!("{} {}", store.tr("issuesActVerbChannelLinked"), new),
            (Some(old), None) => format!("{} {}", store.tr("issuesActVerbChannelUnlinked"), old),
            (None, None) => store.tr("issuesActCoalescedChannel"),
        },
        ParsedSystemEvent::LabelsChange { summary } => match summary {
            Some(s) => format!("{} {}", store.tr("issuesActVerbUpdatedLabels"), s),
            None => store.tr("issuesActVerbClearedLabels"),
        },
        ParsedSystemEvent::TriageAcceptedCycle => store.tr("issuesActAcceptedCycle"),
        ParsedSystemEvent::TriageAcceptedProgress => store.tr("issuesActAcceptedProgress"),
        ParsedSystemEvent::TriageMovedBacklog => store.tr("issuesActMovedBacklog"),
        ParsedSystemEvent::TriageDeclined { reason } => match reason {
            Some(r) => format!("{} {}", store.tr("issuesActVerbDeclinedReason"), r),
            None => store.tr("issuesActDeclinedArchive"),
        },
        ParsedSystemEvent::TriageRestored => store.tr("issuesActRestoredTriage"),
        ParsedSystemEvent::TriageSnoozed { until } => {
            format!("{} {}", store.tr("issuesActVerbSnoozedUntil"), until)
        }
        ParsedSystemEvent::TriageMergedInto { target } => {
            store.tr_args("issuesActMergedInto", &[("target", &target)])
        }
        ParsedSystemEvent::GitAutomation {
            pr_ref,
            next_status,
        } => {
            let status_txt = store.tr(status_label_key(&next_status));
            match pr_ref {
                Some(pr) => format!("{} ({pr}) {status_txt}", store.tr("issuesActVerbGitMoved")),
                None => format!("{} {status_txt}", store.tr("issuesActVerbGitMoved")),
            }
        }
        ParsedSystemEvent::Raw(raw) => raw,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoalescedHop {
    pub activity: IssueActivityDto,
    pub parsed: ParsedSystemEvent,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineEntry {
    Comment(IssueActivityDto),
    System {
        activity: IssueActivityDto,
        parsed: ParsedSystemEvent,
    },
    CoalescedGroup {
        group_key: String,
        field: CoalesceField,
        actor_name: String,
        hops: Vec<CoalescedHop>,
        latest_at: DateTime<Utc>,
    },
}

/// Builds stably ordered, short-window coalesced timeline entries + raw `(comment_count, change_count)`.
pub fn build_timeline_entries(
    activities: &[IssueActivityDto],
    filter: IssuesActivityFilter,
    order: IssuesActivityOrder,
) -> (Vec<TimelineEntry>, usize, usize) {
    let mut sorted: Vec<IssueActivityDto> = activities.to_vec();
    sorted.sort_by(|a, b| {
        a.created_at
            .cmp(&b.created_at)
            .then_with(|| a.id.cmp(&b.id))
    });

    let comment_count = sorted.iter().filter(|a| a.kind == "comment").count();
    let change_count = sorted.len().saturating_sub(comment_count);

    let mut entries: Vec<TimelineEntry> = Vec::with_capacity(sorted.len());
    for act in sorted {
        if act.kind == "comment" {
            entries.push(TimelineEntry::Comment(act));
            continue;
        }
        if filter == IssuesActivityFilter::CommentsOnly {
            continue;
        }
        let parsed = parse_system_activity(&act.body);
        if let Some(field) = parsed.coalesce_field() {
            let can_merge_prev = match entries.last() {
                Some(TimelineEntry::System {
                    activity: prev_act,
                    parsed: prev_parsed,
                }) => {
                    prev_parsed.coalesce_field() == Some(field)
                        && same_actor(prev_act, &act)
                        && (act.created_at - prev_act.created_at).num_seconds().abs()
                            <= COALESCE_WINDOW_SECS
                }
                Some(TimelineEntry::CoalescedGroup {
                    field: prev_field,
                    hops,
                    latest_at,
                    ..
                }) => {
                    *prev_field == field
                        && hops.last().is_some_and(|h| same_actor(&h.activity, &act))
                        && (act.created_at - *latest_at).num_seconds().abs() <= COALESCE_WINDOW_SECS
                }
                _ => false,
            };

            if can_merge_prev {
                let prev = entries.pop();
                match prev {
                    Some(TimelineEntry::System {
                        activity: prev_act,
                        parsed: prev_parsed,
                    }) => {
                        let group_key = format!("grp-{}-{:?}", prev_act.id, field);
                        let actor_name = act.actor_name.clone();
                        let latest_at = act.created_at;
                        entries.push(TimelineEntry::CoalescedGroup {
                            group_key,
                            field,
                            actor_name,
                            hops: vec![
                                CoalescedHop {
                                    activity: prev_act,
                                    parsed: prev_parsed,
                                },
                                CoalescedHop {
                                    activity: act,
                                    parsed,
                                },
                            ],
                            latest_at,
                        });
                    }
                    Some(TimelineEntry::CoalescedGroup {
                        group_key,
                        field,
                        actor_name,
                        mut hops,
                        ..
                    }) => {
                        let latest_at = act.created_at;
                        hops.push(CoalescedHop {
                            activity: act,
                            parsed,
                        });
                        entries.push(TimelineEntry::CoalescedGroup {
                            group_key,
                            field,
                            actor_name,
                            hops,
                            latest_at,
                        });
                    }
                    _ => {}
                }
                continue;
            }
        }
        entries.push(TimelineEntry::System {
            activity: act,
            parsed,
        });
    }

    if order == IssuesActivityOrder::NewestFirst {
        entries.reverse();
    }
    (entries, comment_count, change_count)
}

fn same_actor(a: &IssueActivityDto, b: &IssueActivityDto) -> bool {
    match (a.actor_id, b.actor_id) {
        (Some(x), Some(y)) => x == y,
        _ => a.actor_name.trim() == b.actor_name.trim(),
    }
}

/// Extracts optional persisted quote header (`> **Actor**: snippet\n\nbody`) from a comment body.
pub fn parse_comment_quote(raw: &str) -> (Option<(String, String)>, String) {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("> **")
        && let Some((actor, after_actor)) = rest.split_once("**: ")
    {
        if let Some((snippet, body)) = after_actor.split_once("\n\n") {
            let clean_body = body.trim();
            if !clean_body.is_empty() {
                return (
                    Some((actor.trim().to_string(), snippet.trim().to_string())),
                    clean_body.to_string(),
                );
            }
        } else if let Some((snippet, body)) = after_actor.split_once('\n') {
            let clean_body = body.trim();
            if !clean_body.is_empty() {
                return (
                    Some((actor.trim().to_string(), snippet.trim().to_string())),
                    clean_body.to_string(),
                );
            }
        }
    }
    (None, trimmed.to_string())
}

pub fn make_quote_snippet(raw_body: &str) -> String {
    let (_, clean_body) = parse_comment_quote(raw_body);
    let single_line: String = clean_body.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = single_line.chars();
    let snippet: String = chars.by_ref().take(48).collect();
    if chars.next().is_some() {
        format!("{snippet}\u{2026}")
    } else {
        snippet
    }
}

fn status_pill_tone(status: &str) -> PillTone {
    match status {
        ISSUE_STATUS_DONE => PillTone::Green,
        ISSUE_STATUS_IN_PROGRESS | ISSUE_STATUS_TODO => PillTone::Accent,
        ISSUE_STATUS_IN_REVIEW => PillTone::Purple,
        ISSUE_STATUS_TRIAGE => PillTone::Amber,
        ISSUE_STATUS_CANCELED => PillTone::Red,
        _ => PillTone::Neutral,
    }
}

fn priority_pill_tone(priority: &str) -> PillTone {
    match priority {
        ISSUE_PRIORITY_URGENT => PillTone::Red,
        ISSUE_PRIORITY_HIGH => PillTone::Amber,
        _ => PillTone::Neutral,
    }
}

fn tone_colors(tone: PillTone) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match tone {
        PillTone::Neutral => (P::ink(), P::subtle(), P::line()),
        PillTone::MutedStrike => (P::ink3(), P::subtle(), P::line()),
        PillTone::Accent => (P::accent(), P::accent_soft(), P::accent_border()),
        PillTone::Amber => (P::amber_text(), P::amber_soft(), P::amber_border()),
        PillTone::Green => (P::green_text(), P::green_soft(), P::green_border()),
        PillTone::Red => (P::red_text(), P::red_soft(), P::danger_border()),
        PillTone::Purple => (P::purple(), P::purple_soft(), P::purple_border()),
    }
}

fn actor_avatar_colors(name: &str) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    let hash = name.bytes().fold(0u32, |acc, b| {
        acc.wrapping_mul(31).wrapping_add(u32::from(b))
    });
    match hash % 4 {
        0 => (P::purple(), P::purple_soft(), P::purple_border()),
        1 => (P::accent(), P::accent_soft(), P::accent_border()),
        2 => (P::green_text(), P::green_soft(), P::green_border()),
        _ => (P::amber_text(), P::amber_soft(), P::amber_border()),
    }
}

fn actor_initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn value_pill(label: String, tone: PillTone) -> View {
    let (fg, bg, bd) = tone_colors(tone);
    view()
        .flex_shrink_0()
        .px(px(6.5))
        .py(px(1.5))
        .rounded(px(R::XS))
        .bg(bg)
        .border_1()
        .border_color(bd)
        .child(ui_txt(
            label,
            T::MICRO,
            if matches!(tone, PillTone::MutedStrike) {
                FontWeight::NORMAL
            } else {
                FontWeight::MEDIUM
            },
            fg,
        ))
}

fn actor_value_pill(name: &str, muted: bool) -> View {
    let tone = if muted {
        PillTone::MutedStrike
    } else {
        PillTone::Neutral
    };
    let (fg, bg, bd) = tone_colors(tone);
    let (a_fg, a_bg, _) = actor_avatar_colors(name);
    let mut row = ui_row(4.0)
        .flex_shrink_0()
        .items_center()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(R::XS))
        .bg(bg)
        .border_1()
        .border_color(bd);
    if !muted {
        row = row.child(
            view()
                .w(px(14.0))
                .h(px(14.0))
                .rounded(px(R::FULL))
                .bg(a_bg)
                .items_center()
                .justify_center()
                .child(ui_txt(actor_initial(name), 9.0, FontWeight::BOLD, a_fg)),
        );
    }
    row.child(ui_txt(
        name.to_string(),
        T::MICRO,
        if muted {
            FontWeight::NORMAL
        } else {
            FontWeight::MEDIUM
        },
        fg,
    ))
}

fn diff_arrow_txt() -> Text {
    ui_txt(
        DIFF_ARROW.to_string(),
        T::MICRO,
        FontWeight::MEDIUM,
        P::ink3(),
    )
}

fn system_node_badge(icon: I, tone: PillTone, size: f32) -> View {
    let (fg, bg, bd) = if matches!(tone, PillTone::Neutral) {
        (P::ink3(), P::surface(), P::line_strong())
    } else {
        tone_colors(tone)
    };
    view()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(bd)
        .items_center()
        .justify_center()
        .child(tide_icon(icon, (size * 0.50).max(11.0), fg))
}

fn comment_avatar_badge(name: &str, size: f32) -> View {
    let (fg, bg, bd) = actor_avatar_colors(name);
    view()
        .w(px(size))
        .h(px(size))
        .flex_shrink_0()
        .rounded(px(R::SM))
        .bg(bg)
        .border_1()
        .border_color(bd)
        .items_center()
        .justify_center()
        .child(ui_txt(
            actor_initial(name),
            if size >= 24.0 { T::MICRO } else { 10.5 },
            FontWeight::BOLD,
            fg,
        ))
}

fn render_parsed_system_inline(
    store: ClientStore,
    actor: Option<&str>,
    parsed: &ParsedSystemEvent,
    channel_hint: Option<&str>,
) -> View {
    let mut row = ui_row(4.0)
        .flex_1()
        .min_w(px(0.0))
        .flex_wrap()
        .items_center();
    if let Some(a) = actor {
        row = row.child(ui_txt(
            a.to_string(),
            T::CAPTION,
            FontWeight::SEMIBOLD,
            P::ink2(),
        ));
    }

    match parsed {
        ParsedSystemEvent::Created { source } => match source {
            CreatedSource::Chat => {
                if let Some(ch) = channel_hint {
                    row = row
                        .child(ui_txt(
                            store.tr("issuesActCreatedFromChannel"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        ))
                        .child(value_pill(format!("#{ch}"), PillTone::Accent));
                } else {
                    row = row.child(ui_txt(
                        store.tr("issuesActCreatedChat"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                }
            }
            CreatedSource::Beacon => {
                row = row.child(ui_txt(
                    store.tr("issuesActCreatedBeacon"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            CreatedSource::Support => {
                row = row.child(ui_txt(
                    store.tr("issuesActCreatedSupport"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            CreatedSource::Key(k) => {
                row = row.child(ui_txt(
                    store.tr_args("issuesActCreated", &[("key", k)]),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
        },
        ParsedSystemEvent::StatusChange { from, to } => {
            row = row
                .child(ui_txt(
                    store.tr("issuesActVerbStatusFrom"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ))
                .child(value_pill(
                    store.tr(status_label_key(from)),
                    PillTone::MutedStrike,
                ))
                .child(diff_arrow_txt())
                .child(value_pill(
                    store.tr(status_label_key(to)),
                    status_pill_tone(to),
                ));
        }
        ParsedSystemEvent::PriorityChange { from, to } => {
            if let Some(old) = from {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbPriorityFrom"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(
                        store.tr(priority_label_key(old)),
                        PillTone::MutedStrike,
                    ))
                    .child(diff_arrow_txt())
                    .child(value_pill(
                        store.tr(priority_label_key(to)),
                        priority_pill_tone(to),
                    ));
            } else {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbPriorityTo"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(
                        store.tr(priority_label_key(to)),
                        priority_pill_tone(to),
                    ));
            }
        }
        ParsedSystemEvent::AssigneeChange {
            from,
            to,
            legacy_unknown,
        } => match (from, to) {
            (Some(old), Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbAssigneeFrom"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(actor_value_pill(old, true))
                    .child(diff_arrow_txt())
                    .child(actor_value_pill(new, false));
            }
            (None, Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbAssignedTo"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(actor_value_pill(new, false));
            }
            (Some(old), None) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbUnassigned"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(actor_value_pill(old, true))
                    .child(diff_arrow_txt())
                    .child(value_pill(
                        store.tr("issuesActUnassignedVal"),
                        PillTone::Neutral,
                    ));
            }
            (None, None) if *legacy_unknown => {
                row = row.child(ui_txt(
                    store.tr("issuesActVerbUpdatedAssignee"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
            (None, None) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbClearedAssignee"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(
                        store.tr("issuesActUnassignedVal"),
                        PillTone::Neutral,
                    ));
            }
        },
        ParsedSystemEvent::CycleChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbCycleFrom"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike))
                    .child(diff_arrow_txt())
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (None, Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbCycleAdded"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (Some(old), None) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbCycleRemoved"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike));
            }
            (None, None) => {
                row = row.child(ui_txt(
                    store.tr("issuesActCoalescedCycle"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
        },
        ParsedSystemEvent::ProjectChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbProjectFrom"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike))
                    .child(diff_arrow_txt())
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (None, Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbProjectAdded"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (Some(old), None) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbProjectRemoved"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike));
            }
            (None, None) => {
                row = row.child(ui_txt(
                    store.tr("issuesActCoalescedProject"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
        },
        ParsedSystemEvent::ChannelChange { from, to } => match (from, to) {
            (Some(old), Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbChannelFrom"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike))
                    .child(diff_arrow_txt())
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (None, Some(new)) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbChannelLinked"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(new.clone(), PillTone::Accent));
            }
            (Some(old), None) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbChannelUnlinked"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(old.clone(), PillTone::MutedStrike));
            }
            (None, None) => {
                row = row.child(ui_txt(
                    store.tr("issuesActCoalescedChannel"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
        },
        ParsedSystemEvent::LabelsChange { summary } => match summary {
            Some(s) => {
                row = row
                    .child(ui_txt(
                        store.tr("issuesActVerbUpdatedLabels"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ))
                    .child(value_pill(s.clone(), PillTone::Accent));
            }
            None => {
                row = row.child(ui_txt(
                    store.tr("issuesActVerbClearedLabels"),
                    T::CAPTION,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
            }
        },
        ParsedSystemEvent::GitAutomation {
            pr_ref,
            next_status,
        } => {
            row = row.child(ui_txt(
                store.tr("issuesActVerbGitMoved"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
            if let Some(pr) = pr_ref {
                row = row.child(value_pill(pr.clone(), PillTone::Neutral));
            }
            row = row.child(value_pill(
                store.tr(status_label_key(next_status)),
                status_pill_tone(next_status),
            ));
        }
        other => {
            let localized = localize_issue_activity_body(
                store,
                "system",
                match other {
                    ParsedSystemEvent::TriageAcceptedCycle => {
                        "Accepted from Triage into active cycle"
                    }
                    ParsedSystemEvent::TriageAcceptedProgress => {
                        "Accepted from Triage directly into In Progress"
                    }
                    ParsedSystemEvent::TriageMovedBacklog => "Moved from Triage to Backlog",
                    ParsedSystemEvent::TriageRestored => "Restored to Triage (undo)",
                    ParsedSystemEvent::TriageDeclined { reason: None } => {
                        "Declined and archived from Triage"
                    }
                    _ => "",
                },
            );
            let final_txt = match other {
                ParsedSystemEvent::TriageDeclined { reason: Some(r) } => {
                    format!("{} {r}", store.tr("issuesActVerbDeclinedReason"))
                }
                ParsedSystemEvent::TriageSnoozed { until } => {
                    format!("{} {until}", store.tr("issuesActVerbSnoozedUntil"))
                }
                ParsedSystemEvent::TriageMergedInto { target } => {
                    store.tr_args("issuesActMergedInto", &[("target", target)])
                }
                ParsedSystemEvent::Raw(raw) => raw.clone(),
                _ => localized,
            };
            row = row.child(ui_txt(final_txt, T::CAPTION, FontWeight::NORMAL, P::ink3()));
        }
    }
    row
}

fn coalesced_verb_key(field: CoalesceField) -> &'static str {
    match field {
        CoalesceField::Assignee => "issuesActCoalescedAssignee",
        CoalesceField::Status => "issuesActCoalescedStatus",
        CoalesceField::Priority => "issuesActCoalescedPriority",
        CoalesceField::Cycle => "issuesActCoalescedCycle",
        CoalesceField::Project => "issuesActCoalescedProject",
        CoalesceField::Channel => "issuesActCoalescedChannel",
        CoalesceField::Labels => "issuesActCoalescedLabels",
    }
}

fn render_coalesced_final_pill(
    store: ClientStore,
    field: CoalesceField,
    hops: &[CoalescedHop],
    issue: &IssueDto,
) -> Option<View> {
    let last = hops.last()?;
    match (field, &last.parsed) {
        (
            CoalesceField::Assignee,
            ParsedSystemEvent::AssigneeChange {
                to, legacy_unknown, ..
            },
        ) => match to {
            Some(name) => Some(actor_value_pill(name, false)),
            None if *legacy_unknown => issue
                .assignee_name
                .as_deref()
                .map(|n| actor_value_pill(n, false)),
            None => Some(value_pill(
                store.tr("issuesActUnassignedVal"),
                PillTone::Neutral,
            )),
        },
        (CoalesceField::Status, ParsedSystemEvent::StatusChange { to, .. }) => Some(value_pill(
            store.tr(status_label_key(to)),
            status_pill_tone(to),
        )),
        (CoalesceField::Priority, ParsedSystemEvent::PriorityChange { to, .. }) => Some(
            value_pill(store.tr(priority_label_key(to)), priority_pill_tone(to)),
        ),
        (CoalesceField::Cycle, ParsedSystemEvent::CycleChange { to, .. }) => {
            to.as_ref().map(|n| value_pill(n.clone(), PillTone::Accent))
        }
        (CoalesceField::Project, ParsedSystemEvent::ProjectChange { to, .. }) => {
            to.as_ref().map(|n| value_pill(n.clone(), PillTone::Accent))
        }
        (CoalesceField::Channel, ParsedSystemEvent::ChannelChange { to, .. }) => {
            to.as_ref().map(|n| value_pill(n.clone(), PillTone::Accent))
        }
        (CoalesceField::Labels, ParsedSystemEvent::LabelsChange { summary }) => summary
            .as_ref()
            .map(|s| value_pill(s.clone(), PillTone::Accent)),
        _ => None,
    }
}

fn format_clock_hms(dt: DateTime<Utc>) -> String {
    dt.with_timezone(&Local).format("%H:%M:%S").to_string()
}

/// Dismissible quote preview banner mounted directly above any comment input bar.
pub fn quote_preview_bar(store: ClientStore, issue_id: Uuid) -> AnyElement {
    let st = store.issues;
    dynamic(move || {
        let Some(q) = st.activity_quote.get().filter(|q| q.issue_id == issue_id) else {
            return view();
        };
        view()
            .test_id("issues-act-quote-preview")
            .relative()
            .w_full()
            .rounded(px(R::XS))
            .bg(P::accent_soft())
            .overflow_hidden()
            .child(
                view()
                    .absolute()
                    .left_0()
                    .top_0()
                    .bottom_0()
                    .w(px(2.5))
                    .bg(P::accent()),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .pl(px(10.0))
                    .pr(px(8.0))
                    .py(px(5.0))
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(4.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .child(ui_txt(
                                store
                                    .tr_args("issuesActQuotingPrefix", &[("actor", &q.actor_name)]),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::accent(),
                            ))
                            .child(
                                ui_txt(q.snippet, T::MICRO, FontWeight::NORMAL, P::ink2())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui_pressable("issues-act-quote-clear", move || {
                            st.activity_quote.set(None);
                        })
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(R::XS))
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(row_hover_wash()))
                        .child(tide_icon(I::Close, 12.0, P::ink3())),
                    ),
            )
    })
}

/// Unified, zero-box-in-box multiline comment composer shared across Desktop Triage Canvas,
/// Desktop Right Inspector, and Mobile Detail (auto-wrapping, CJK IME safe, quote-aware).
pub fn issues_comment_composer(
    store: ClientStore,
    issue_id: Option<Uuid>,
    draft: Signal<String>,
    input_id: &'static str,
    send_id: &'static str,
    placeholder_key: &'static str,
    mode: ActivitySurfaceMode,
) -> View {
    let st = store.issues;
    let is_mobile = mode == ActivitySurfaceMode::MobileDetail;
    let is_canvas = mode == ActivitySurfaceMode::DesktopCanvas;
    let focused = signal(false);
    let composing = signal(false);

    let resolve_issue_id = move || issue_id.or_else(|| st.selected_issue_id.get_untracked());
    let send_now = move || {
        let Some(iid) = resolve_issue_id() else {
            return;
        };
        let body = draft.get_untracked();
        if !body.trim().is_empty() {
            issues_api::add_comment(store, iid, body);
        }
    };

    let has_text = move || composing.get() || draft.with(|d| !d.trim().is_empty());

    let quote_banner = dynamic(move || {
        let Some(iid) = issue_id.or_else(|| st.selected_issue_id.get()) else {
            return view().into_element();
        };
        quote_preview_bar(store, iid)
    });

    let body_sz = if is_mobile {
        T::BODY_MOBILE
    } else {
        T::BODY_DESKTOP
    };
    let body_lh = if is_mobile { 21.0 } else { 20.0 };

    let editor = input()
        .test_id(input_id)
        .multiline(true)
        .w_full()
        .min_h(px(if is_canvas { 40.0 } else { 36.0 }))
        .max_h(px(if is_mobile { 112.0 } else { 148.0 }))
        .px(px(if is_mobile { 10.0 } else { 12.0 }))
        .pt(px(if is_mobile { 8.0 } else { 10.0 }))
        .pb(px(if is_mobile { 8.0 } else { 4.0 }))
        .bg(P::transparent())
        .text_size(px(body_sz))
        .line_height(px(body_lh))
        .text_color(P::ink())
        .value(move || draft.get())
        .placeholder(move || store.tr(placeholder_key))
        .submit_behavior(move || {
            if !is_mobile && store.enter_to_send.get() {
                SubmitBehavior::Submit
            } else {
                SubmitBehavior::Newline
            }
        })
        .on_focus(move |_: &()| focused.set(true))
        .on_blur(move |_: &()| focused.set(false))
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
        .on_change(move |next: &str| draft.set(next.to_string()))
        .on_submit(move |_: &str| {
            if !is_mobile && !composing.get_untracked() && store.enter_to_send.get_untracked() {
                send_now();
            }
        });

    if is_mobile {
        let send_btn = ui_pressable(send_id, send_now)
            .flex_shrink_0()
            .w(px(36.0))
            .h(px(36.0))
            .rounded(px(R::FULL))
            .bg(move || {
                if has_text() {
                    P::brand_surface()
                } else {
                    P::well()
                }
            })
            .items_center()
            .justify_center()
            .child(tide_icon(I::Send, 15.0, move || {
                if has_text() { P::on_brand() } else { P::ink4() }
            }));

        return ui_col(6.0).w_full().child(quote_banner).child(
            ui_row(6.0)
                .w_full()
                .pr(px(5.0))
                .pb(px(4.0))
                .rounded(px(R::LG))
                .bg(move || {
                    if focused.get() {
                        P::surface()
                    } else {
                        P::subtle()
                    }
                })
                .border_1()
                .border_color(move || {
                    if focused.get() {
                        P::accent()
                    } else {
                        P::line_strong()
                    }
                })
                .items_end()
                .child(view().flex_1().min_w(px(0.0)).child(editor))
                .child(view().pb(px(2.0)).child(send_btn)),
        );
    }

    let send_pill = ui_pressable(send_id, send_now)
        .flex_shrink_0()
        .h(px(28.0))
        .px(px(12.0))
        .rounded(px(R::SM))
        .bg(move || if has_text() { P::ink() } else { P::well() })
        .items_center()
        .justify_center()
        .child(
            text(move || store.tr("issuesCommentSend"))
                .text_size(px(T::MICRO))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(move || if has_text() { P::on_ink() } else { P::ink4() }),
        );

    let hint = if is_canvas {
        ui_txt(
            move || {
                if store.enter_to_send.get() {
                    store.tr("nshComposerHint")
                } else {
                    store.tr("modEnterToSend")
                }
            },
            T::MICRO,
            FontWeight::NORMAL,
            P::ink4(),
        )
        .into_element()
    } else {
        view().into_element()
    };

    ui_col(2.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if focused.get() {
                P::accent()
            } else {
                P::line_strong()
            }
        })
        .child(
            view()
                .w_full()
                .px(px(10.0))
                .pt(move || {
                    let has_q = st.activity_quote.with(|q| {
                        q.as_ref()
                            .is_some_and(|x| issue_id.is_none_or(|iid| x.issue_id == iid))
                    });
                    px(if has_q { 8.0 } else { 0.0 })
                })
                .child(quote_banner),
        )
        .child(editor)
        .child(
            ui_row(8.0)
                .w_full()
                .px(px(10.0))
                .pt(px(2.0))
                .pb(px(8.0))
                .items_center()
                .justify_between()
                .child(hint)
                .child(send_pill),
        )
}

/// Unified Activity Timeline & Comments section for Desktop Canvas, Narrow Inspector, and Mobile.
pub fn issues_activity_section(
    store: ClientStore,
    issue_id: Uuid,
    mode: ActivitySurfaceMode,
) -> AnyElement {
    let st = store.issues;
    let is_mobile = mode == ActivitySurfaceMode::MobileDetail;
    let is_narrow = mode != ActivitySurfaceMode::DesktopCanvas;
    let node_size = if is_narrow { 22.0 } else { 24.0 };
    let spine_left = (node_size / 2.0) - 0.5;

    dynamic(move || {
        let Some(issue) = st
            .issues
            .with(|list| list.iter().find(|i| i.id == issue_id).cloned())
        else {
            return view();
        };
        let filter = st.activity_filter.get();
        let order = st.activity_order.get();
        let expanded_set = st.activity_expanded_groups.get();

        let (entries, comment_count, change_count) =
            build_timeline_entries(&issue.activities, filter, order);

        let stats_txt = store.tr_args(
            "issuesActStatsSummary",
            &[
                ("comments", &comment_count.to_string()),
                ("changes", &change_count.to_string()),
            ],
        );

        let sort_label = store.tr(if order == IssuesActivityOrder::Chronological {
            "issuesActSortAsc"
        } else {
            "issuesActSortDesc"
        });

        let sort_btn = ui_pressable("issues-act-sort-toggle", move || {
            st.activity_order.update(|o| {
                *o = if *o == IssuesActivityOrder::Chronological {
                    IssuesActivityOrder::NewestFirst
                } else {
                    IssuesActivityOrder::Chronological
                };
            });
        })
        .flex_shrink_0()
        .min_h(px(if is_mobile { 32.0 } else { 26.0 }))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::subtle()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::ArrowUpDown, 11.5, P::ink3()))
        .child(ui_txt(sort_label, T::MICRO, FontWeight::MEDIUM, P::ink2()));

        let header = if is_mobile {
            let filter_pills = ui_row(6.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .child(mobile_filter_pill(
                    "issues-act-m-filter-all",
                    store.tr("issuesActFilterAllMobile"),
                    filter == IssuesActivityFilter::All,
                    move || st.activity_filter.set(IssuesActivityFilter::All),
                ))
                .child(mobile_filter_pill(
                    "issues-act-m-filter-comments",
                    store.tr_args(
                        "issuesActFilterCommentsCount",
                        &[("n", &comment_count.to_string())],
                    ),
                    filter == IssuesActivityFilter::CommentsOnly,
                    move || st.activity_filter.set(IssuesActivityFilter::CommentsOnly),
                ));
            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(6.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_center()
                                .flex_wrap()
                                .child(ui_txt(
                                    store.tr("issuesActivity"),
                                    T::CAPTION,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(ui_txt(stats_txt, T::MICRO, FontWeight::NORMAL, P::ink3())),
                        )
                        .child(sort_btn),
                )
                .child(filter_pills)
        } else {
            let seg = ui_row(2.0)
                .flex_shrink_0()
                .p(px(2.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .items_center()
                .child(desktop_filter_tab(
                    "issues-act-filter-all",
                    store.tr("issuesActFilterAll"),
                    filter == IssuesActivityFilter::All,
                    move || st.activity_filter.set(IssuesActivityFilter::All),
                ))
                .child(desktop_filter_tab(
                    "issues-act-filter-comments",
                    store.tr("issuesActFilterComments"),
                    filter == IssuesActivityFilter::CommentsOnly,
                    move || st.activity_filter.set(IssuesActivityFilter::CommentsOnly),
                ));

            let controls = ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(seg)
                .child(sort_btn);

            if is_narrow {
                ui_col(6.0)
                    .w_full()
                    .child(
                        ui_row(6.0)
                            .w_full()
                            .items_center()
                            .flex_wrap()
                            .child(ui_txt(
                                store.tr("issuesActivity"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(stats_txt, T::MICRO, FontWeight::NORMAL, P::ink3())),
                    )
                    .child(controls)
            } else {
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(8.0)
                            .items_center()
                            .child(ui_txt(
                                store.tr("issuesActivity"),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ))
                            .child(ui_txt(stats_txt, T::MICRO, FontWeight::NORMAL, P::ink3())),
                    )
                    .child(controls)
            }
        };

        let mut timeline_col = ui_col(10.0).relative().w_full();
        if entries.len() > 1 {
            timeline_col = timeline_col.child(
                view()
                    .absolute()
                    .left(px(spine_left))
                    .top(px(node_size * 0.5))
                    .bottom(px(node_size * 0.5))
                    .w(px(1.0))
                    .bg(P::line_strong()),
            );
        }

        if entries.is_empty() {
            let empty_key = if issue.activities.is_empty() {
                "issuesActEmptyAll"
            } else {
                "issuesActEmptyFiltered"
            };
            timeline_col = timeline_col.child(
                view()
                    .w_full()
                    .py(px(14.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(
                        store.tr(empty_key),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );
        } else {
            for entry in entries {
                match entry {
                    TimelineEntry::System { activity, parsed } => {
                        let (icon, tone) = parsed.node_icon_and_tone();
                        let time_txt = format_relative_short(store, activity.created_at);
                        let content = render_parsed_system_inline(
                            store,
                            Some(&activity.actor_name),
                            &parsed,
                            issue.channel_name.as_deref(),
                        );
                        let main_block = if is_narrow {
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .pt(px(1.0))
                                .child(content)
                                .child(ui_txt(time_txt, T::MICRO, FontWeight::NORMAL, P::ink4()))
                        } else {
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .pt(px(2.0))
                                .items_center()
                                .justify_between()
                                .child(content)
                                .child(
                                    ui_txt(time_txt, T::MICRO, FontWeight::NORMAL, P::ink4())
                                        .flex_shrink_0(),
                                )
                        };
                        timeline_col = timeline_col.child(
                            ui_row(10.0)
                                .w_full()
                                .items_start()
                                .child(system_node_badge(icon, tone, node_size))
                                .child(main_block),
                        );
                    }
                    TimelineEntry::CoalescedGroup {
                        group_key,
                        field,
                        actor_name,
                        hops,
                        latest_at,
                    } => {
                        let open = expanded_set.contains(&group_key);
                        let (icon, tone) = hops
                            .last()
                            .map(|h| h.parsed.node_icon_and_tone())
                            .unwrap_or((I::Activity, PillTone::Neutral));
                        let time_txt = format_relative_short(store, latest_at);
                        let gk_click = group_key.clone();
                        let merged_badge = ui_pressable(
                            &format!("issues-act-coalesce-toggle-{group_key}"),
                            move || {
                                st.activity_expanded_groups.update(|set| {
                                    if !set.remove(&gk_click) {
                                        set.insert(gk_click.clone());
                                    }
                                });
                            },
                        )
                        .flex_shrink_0()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::well())
                        .hover(|s| s.bg(P::accent_soft()))
                        .flex_row()
                        .items_center()
                        .gap(px(3.0))
                        .child(ui_txt(
                            store
                                .tr_args("issuesActMergedCount", &[("n", &hops.len().to_string())]),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(tide_icon(
                            if open { I::ChevronUp } else { I::ChevronDown },
                            11.0,
                            P::ink3(),
                        ));

                        let mut summary_row = ui_row(4.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_wrap()
                            .items_center();
                        summary_row = summary_row
                            .child(ui_txt(
                                actor_name,
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink2(),
                            ))
                            .child(ui_txt(
                                store.tr(coalesced_verb_key(field)),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::ink3(),
                            ));
                        if let Some(final_pill) =
                            render_coalesced_final_pill(store, field, &hops, &issue)
                        {
                            summary_row = summary_row.child(diff_arrow_txt()).child(final_pill);
                        }
                        summary_row = summary_row.child(merged_badge);

                        let main_block = if is_narrow {
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .pt(px(1.0))
                                .child(summary_row)
                                .child(ui_txt(time_txt, T::MICRO, FontWeight::NORMAL, P::ink4()))
                        } else {
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .pt(px(2.0))
                                .items_center()
                                .justify_between()
                                .child(summary_row)
                                .child(
                                    ui_txt(time_txt, T::MICRO, FontWeight::NORMAL, P::ink4())
                                        .flex_shrink_0(),
                                )
                        };

                        let mut grp_col = ui_col(6.0).w_full().child(
                            ui_row(10.0)
                                .w_full()
                                .items_start()
                                .child(system_node_badge(icon, tone, node_size))
                                .child(main_block),
                        );

                        if open {
                            let mut hops_box = ui_col(5.0)
                                .test_id(&format!("issues-act-coalesce-hops-{group_key}"))
                                .w_full()
                                .ml(px(node_size + 10.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(R::SM))
                                .bg(if is_mobile { P::surface() } else { P::subtle() })
                                .border_1()
                                .border_color(P::line_strong());
                            for (idx, hop) in hops.iter().enumerate() {
                                hops_box = hops_box.child(
                                    ui_row(6.0)
                                        .w_full()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            ui_row(5.0)
                                                .flex_1()
                                                .min_w(px(0.0))
                                                .items_center()
                                                .child(
                                                    ui_txt(
                                                        format!("{}.", idx + 1),
                                                        T::MICRO,
                                                        FontWeight::MEDIUM,
                                                        P::ink4(),
                                                    )
                                                    .flex_shrink_0(),
                                                )
                                                .child(render_parsed_system_inline(
                                                    store,
                                                    None,
                                                    &hop.parsed,
                                                    issue.channel_name.as_deref(),
                                                )),
                                        )
                                        .child(
                                            ui_txt(
                                                format_clock_hms(hop.activity.created_at),
                                                T::MICRO,
                                                FontWeight::NORMAL,
                                                P::ink4(),
                                            )
                                            .flex_shrink_0(),
                                        ),
                                );
                            }
                            grp_col = grp_col.child(hops_box);
                        }

                        timeline_col = timeline_col.child(grp_col);
                    }
                    TimelineEntry::Comment(act) => {
                        let role_tag = comment_role_key(&issue, &act).map(|k| store.tr(k));
                        let time_txt = format_relative_short(store, act.created_at);
                        let (quote_opt, body_text) = parse_comment_quote(&act.body);
                        let can_del = issues_api::can_delete_comment(store, &act);

                        let mut author_row = ui_row(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .flex_wrap()
                            .items_center()
                            .child(ui_txt(
                                act.actor_name.clone(),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            ));
                        if let Some(r_txt) = role_tag {
                            author_row = author_row.child(
                                view()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.0))
                                    .rounded(px(R::FULL))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(ui_txt(r_txt, 10.0, FontWeight::SEMIBOLD, P::ink3())),
                            );
                        }
                        author_row = author_row.child(ui_txt(
                            time_txt,
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink4(),
                        ));

                        let act_id = act.id;
                        let actor_for_quote = act.actor_name.clone();
                        let snippet_for_quote = make_quote_snippet(&act.body);
                        let body_for_copy = body_text.clone();
                        let actor_for_del = act.actor_name.clone();

                        let actions = if is_mobile {
                            ui_pressable(&format!("issues-act-m-more-{act_id}"), move || {
                                st.modal.set(IssuesModal::MobileSheetCommentActions {
                                    issue_id,
                                    activity_id: act_id,
                                });
                            })
                            .flex_shrink_0()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(R::SM))
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(tide_icon(
                                I::MoreHoriz,
                                15.0,
                                P::ink3(),
                            ))
                        } else {
                            let mut row = ui_row(2.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(
                                    ui_pressable(
                                        &format!("issues-act-quote-{act_id}"),
                                        move || {
                                            st.activity_quote.set(Some(IssuesActivityQuote {
                                                issue_id,
                                                activity_id: act_id,
                                                actor_name: actor_for_quote.clone(),
                                                snippet: snippet_for_quote.clone(),
                                            }));
                                        },
                                    )
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(R::XS))
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(P::subtle()))
                                    .child(tide_icon(
                                        I::Reply,
                                        12.5,
                                        P::ink3(),
                                    )),
                                )
                                .child(
                                    ui_pressable(&format!("issues-act-copy-{act_id}"), move || {
                                        copy_to_clipboard_with_toast(
                                            store,
                                            body_for_copy.clone(),
                                            "issuesActCopiedComment",
                                        );
                                    })
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(R::XS))
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(P::subtle()))
                                    .child(tide_icon(
                                        I::Copy,
                                        12.5,
                                        P::ink3(),
                                    )),
                                );
                            if can_del {
                                row = row.child(
                                    ui_pressable(&format!("issues-act-del-{act_id}"), move || {
                                        st.modal.set(IssuesModal::ConfirmDeleteComment {
                                            issue_id,
                                            activity_id: act_id,
                                            actor_name: actor_for_del.clone(),
                                        });
                                    })
                                    .w(px(24.0))
                                    .h(px(24.0))
                                    .rounded(px(R::XS))
                                    .items_center()
                                    .justify_center()
                                    .hover(|s| s.bg(P::red_soft()))
                                    .child(tide_icon(
                                        I::Trash,
                                        12.5,
                                        P::ink3(),
                                    )),
                                );
                            }
                            row
                        };

                        let mut card = ui_col(6.0)
                            .test_id(&format!("issues-act-comment-card-{act_id}"))
                            .flex_1()
                            .min_w(px(0.0))
                            .px(px(if is_narrow { 11.0 } else { 13.0 }))
                            .py(px(if is_narrow { 9.0 } else { 11.0 }))
                            .rounded(px(R::MD))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line_strong())
                            .child(
                                ui_row(6.0)
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .child(author_row)
                                    .child(actions),
                            );

                        if let Some((q_actor, q_snippet)) = quote_opt {
                            card = card.child(
                                view()
                                    .relative()
                                    .w_full()
                                    .rounded(px(R::XS))
                                    .bg(P::subtle())
                                    .overflow_hidden()
                                    .child(
                                        view()
                                            .absolute()
                                            .left_0()
                                            .top_0()
                                            .bottom_0()
                                            .w(px(2.5))
                                            .bg(P::quote_accent_bar()),
                                    )
                                    .child(
                                        ui_row(4.0)
                                            .w_full()
                                            .flex_wrap()
                                            .pl(px(10.0))
                                            .pr(px(8.0))
                                            .py(px(5.0))
                                            .child(ui_txt(
                                                store.tr_args(
                                                    "issuesActQuotingPrefix",
                                                    &[("actor", &q_actor)],
                                                ),
                                                T::MICRO,
                                                FontWeight::SEMIBOLD,
                                                P::ink2(),
                                            ))
                                            .child(ui_txt(
                                                q_snippet,
                                                T::MICRO,
                                                FontWeight::NORMAL,
                                                P::ink3(),
                                            )),
                                    ),
                            );
                        }

                        card = card.child(ui_txt(
                            body_text,
                            if is_mobile {
                                T::BODY_MOBILE
                            } else {
                                T::BODY_DESKTOP
                            },
                            FontWeight::NORMAL,
                            P::ink(),
                        ));

                        timeline_col = timeline_col.child(
                            ui_row(10.0)
                                .w_full()
                                .items_start()
                                .child(comment_avatar_badge(&act.actor_name, node_size))
                                .child(card),
                        );
                    }
                }
            }
        }

        ui_col(12.0)
            .test_id("issues-activity-section")
            .w_full()
            .pt(px(if is_mobile { 12.0 } else { 18.0 }))
            .border_t_1()
            .border_color(P::line())
            .child(header)
            .child(timeline_col)
    })
}

fn comment_role_key(issue: &IssueDto, act: &IssueActivityDto) -> Option<&'static str> {
    if let (Some(cid), Some(aid)) = (issue.creator_id, act.actor_id)
        && cid == aid
    {
        return Some("issuesActRoleCreator");
    }
    if let (Some(as_id), Some(aid)) = (issue.assignee_id, act.actor_id)
        && as_id == aid
    {
        return Some("issuesActRoleAssignee");
    }
    if !issue.creator_name.trim().is_empty() && issue.creator_name.trim() == act.actor_name.trim() {
        return Some("issuesActRoleCreator");
    }
    if issue
        .assignee_name
        .as_deref()
        .is_some_and(|n| !n.trim().is_empty() && n.trim() == act.actor_name.trim())
    {
        return Some("issuesActRoleAssignee");
    }
    None
}

fn desktop_filter_tab(
    id: &'static str,
    label: String,
    active: bool,
    on_click: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_click)
        .h(px(22.0))
        .px(px(9.0))
        .rounded(px(R::XS))
        .bg(if active {
            P::surface()
        } else {
            P::transparent()
        })
        .items_center()
        .justify_center()
        .child(ui_txt(
            label,
            T::MICRO,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::ink() } else { P::ink3() },
        ))
}

fn mobile_filter_pill(
    id: &'static str,
    label: String,
    active: bool,
    on_click: impl Fn() + 'static,
) -> View {
    ui_pressable(id, on_click)
        .min_h(px(32.0))
        .px(px(11.0))
        .rounded(px(R::FULL))
        .bg(if active {
            P::accent_soft()
        } else {
            P::surface()
        })
        .border_1()
        .border_color(if active {
            P::accent_border()
        } else {
            P::line()
        })
        .items_center()
        .justify_center()
        .child(ui_txt(
            label,
            T::MICRO,
            if active {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if active { P::accent() } else { P::ink2() },
        ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issues_view::dialogs::render_issues_overlays;
    use chrono::Duration;

    fn mk_act(
        id_seed: u128,
        issue_id: Uuid,
        actor_id: Option<Uuid>,
        actor_name: &str,
        kind: &str,
        body: &str,
        created_at: DateTime<Utc>,
    ) -> IssueActivityDto {
        IssueActivityDto {
            id: Uuid::from_u128(id_seed),
            issue_id,
            actor_id,
            actor_name: actor_name.to_string(),
            kind: kind.to_string(),
            body: body.to_string(),
            created_at,
        }
    }

    #[test]
    fn parses_and_coalesces_consecutive_same_field_edits_within_window() {
        let iss_id = Uuid::from_u128(1);
        let u1 = Some(Uuid::from_u128(10));
        let u2 = Some(Uuid::from_u128(20));
        let t0 = Utc::now() - Duration::minutes(15);

        // Input deliberately unsorted (newest-first, matching backend DESC) to verify chronological sorting.
        let acts = vec![
            mk_act(
                5,
                iss_id,
                u2,
                "Lin",
                "comment",
                "LGTM!",
                t0 + Duration::minutes(5),
            ),
            mk_act(
                4,
                iss_id,
                u1,
                "Su",
                "system",
                "Changed assignee from Shen to Lin",
                t0 + Duration::minutes(3),
            ),
            mk_act(
                3,
                iss_id,
                u1,
                "Su",
                "system",
                "Changed assignee from Su to Shen",
                t0 + Duration::minutes(2),
            ),
            mk_act(
                2,
                iss_id,
                u1,
                "Su",
                "system",
                "Assigned to Su",
                t0 + Duration::minutes(1),
            ),
            mk_act(1, iss_id, u1, "Su", "comment", "First note", t0),
        ];

        let (entries, comments, changes) = build_timeline_entries(
            &acts,
            IssuesActivityFilter::All,
            IssuesActivityOrder::Chronological,
        );
        assert_eq!(comments, 2);
        assert_eq!(changes, 3);
        assert_eq!(
            entries.len(),
            3,
            "3 consecutive assignee edits must coalesce into 1 group"
        );

        assert!(matches!(&entries[0], TimelineEntry::Comment(c) if c.body == "First note"));
        match &entries[1] {
            TimelineEntry::CoalescedGroup {
                field,
                actor_name,
                hops,
                ..
            } => {
                assert_eq!(*field, CoalesceField::Assignee);
                assert_eq!(actor_name, "Su");
                assert_eq!(hops.len(), 3);
            }
            other => panic!("expected CoalescedGroup at index 1, got {other:?}"),
        }
        assert!(matches!(&entries[2], TimelineEntry::Comment(c) if c.body == "LGTM!"));

        // CommentsOnly filter drops system events cleanly while preserving counts.
        let (only_comments, c2, ch2) = build_timeline_entries(
            &acts,
            IssuesActivityFilter::CommentsOnly,
            IssuesActivityOrder::NewestFirst,
        );
        assert_eq!(c2, 2);
        assert_eq!(ch2, 3);
        assert_eq!(only_comments.len(), 2);
        assert!(matches!(&only_comments[0], TimelineEntry::Comment(c) if c.body == "LGTM!"));
        assert!(matches!(&only_comments[1], TimelineEntry::Comment(c) if c.body == "First note"));
    }

    #[test]
    fn coalesces_legacy_repeated_updated_assignee_and_respects_window_boundary() {
        let iss_id = Uuid::from_u128(2);
        let u1 = Some(Uuid::from_u128(11));
        let t0 = Utc::now() - Duration::minutes(30);
        let acts = vec![
            mk_act(1, iss_id, u1, "Su", "system", "Updated assignee", t0),
            mk_act(
                2,
                iss_id,
                u1,
                "Su",
                "system",
                "Updated assignee",
                t0 + Duration::seconds(20),
            ),
            mk_act(
                3,
                iss_id,
                u1,
                "Su",
                "system",
                "Updated assignee",
                t0 + Duration::seconds(45),
            ),
            // Beyond 10-minute window -> separate entry
            mk_act(
                4,
                iss_id,
                u1,
                "Su",
                "system",
                "Cleared assignee",
                t0 + Duration::minutes(15),
            ),
        ];
        let (entries, _, _) = build_timeline_entries(
            &acts,
            IssuesActivityFilter::All,
            IssuesActivityOrder::Chronological,
        );
        assert_eq!(entries.len(), 2);
        assert!(matches!(
            &entries[0],
            TimelineEntry::CoalescedGroup { hops, .. } if hops.len() == 3
        ));
        assert!(matches!(&entries[1], TimelineEntry::System { .. }));
    }

    #[test]
    fn parses_persisted_comment_quote_headers() {
        let (q, body) = parse_comment_quote("> **Alice**: Please carry channel tag\n\nDone!");
        assert_eq!(
            q,
            Some(("Alice".to_string(), "Please carry channel tag".to_string()))
        );
        assert_eq!(body, "Done!");

        let (q_none, plain) = parse_comment_quote("Plain comment without quote");
        assert!(q_none.is_none());
        assert_eq!(plain, "Plain comment without quote");
    }

    #[test]
    fn localizes_all_legacy_and_structured_field_diffs_without_leaking_english_in_zh() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn ActivityLocalizationProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.locale.set(oarchat_i18n::Locale::ZhCn);

            let cases = [
                "Updated assignee",
                "Cleared assignee",
                "Assigned to Alice",
                "Changed assignee from Alice to Bob",
                "Unassigned Bob",
                "Changed status from todo to in_progress",
                "Changed priority to high",
                "Changed priority from medium to urgent",
                "Changed cycle from Cycle 11 to Cycle 12",
                "Linked channel #design",
                "Git pr_merged (#184) -> moved to done",
            ];
            for raw in cases {
                let localized = localize_issue_activity_body(store, "system", raw);
                assert!(
                    !localized.contains("Updated assignee")
                        && !localized.contains("Cleared assignee")
                        && !localized.contains("Changed status")
                        && !localized.contains("Changed priority")
                        && !localized.contains("Changed assignee")
                        && !localized.contains("Assigned to ")
                        && !localized.contains("Unassigned ")
                        && !localized.contains("Linked channel ")
                        && !localized.contains("-> moved to"),
                    "raw English leaked under zh-CN for `{raw}` -> `{localized}`"
                );
            }

            // Comments must remain verbatim even when matching system phrasing.
            assert_eq!(
                localize_issue_activity_body(store, "comment", "Updated assignee"),
                "Updated assignee"
            );

            // Seed 3 consecutive assignee updates + 2 comments onto first issue and mount real UI.
            issues_api::hydrate_issues(store, false);
            let issue_id = store
                .issues
                .issues
                .with_untracked(|l| l.first().expect("fixture issue").id);
            let me_id = store.current_user_id.get_untracked();
            let me_name = store.current_user_name.get_untracked();
            let t0 = Utc::now() - Duration::minutes(12);
            let group_first_id = Uuid::from_u128(0xAA02);
            let comment_id = Uuid::from_u128(0xAA01);
            store.issues.issues.update(|list| {
                if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
                    iss.activities = vec![
                        mk_act(
                            0xAA04,
                            issue_id,
                            me_id,
                            &me_name,
                            "system",
                            "Changed assignee from Shen to Lin",
                            t0 + Duration::seconds(90),
                        ),
                        mk_act(
                            0xAA03,
                            issue_id,
                            me_id,
                            &me_name,
                            "system",
                            "Changed assignee from Su to Shen",
                            t0 + Duration::seconds(45),
                        ),
                        IssueActivityDto {
                            id: group_first_id,
                            issue_id,
                            actor_id: me_id,
                            actor_name: me_name.clone(),
                            kind: "system".into(),
                            body: "Assigned to Su".into(),
                            created_at: t0 + Duration::seconds(15),
                        },
                        IssueActivityDto {
                            id: comment_id,
                            issue_id,
                            actor_id: me_id,
                            actor_name: me_name.clone(),
                            kind: "comment".into(),
                            body: "Initial test comment".into(),
                            created_at: t0,
                        },
                    ];
                }
            });

            view()
                .size_full()
                .flex_col()
                .child(issues_activity_section(
                    store,
                    issue_id,
                    ActivitySurfaceMode::DesktopCanvas,
                ))
                .child(issues_comment_composer(
                    store,
                    Some(issue_id),
                    store.issues.triage_comment_draft,
                    "issues-triage-note-input",
                    "issues-triage-note-send",
                    "issuesTriageNotePlaceholder",
                    ActivitySurfaceMode::DesktopCanvas,
                ))
                .child(render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<ActivityLocalizationProbe>());
        cfg.viewport = Size::new(Points(720.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start ActivityLocalizationProbe");
        app.wait_for("id:issues-activity-section")
            .expect("unified activity section mounted");
        app.wait_for("id:issues-triage-note-input")
            .expect("multiline comment composer mounted");

        // Long text wraps vertically in multiline composer instead of horizontally overflowing.
        let long_payload = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        app.type_text("id:issues-triage-note-input", long_payload)
            .expect("type long comment payload");
        let comp_bounds = app
            .screen()
            .layout("id:issues-triage-note-input")
            .expect("query composer bounds")
            .expect("composer laid out")
            .bounds;
        assert!(
            comp_bounds.size.width.0 <= 720.0 + 0.5,
            "multiline comment composer must stay strictly within viewport width ({comp_bounds:?})"
        );
        assert!(
            comp_bounds.size.height.0 > 44.0,
            "multiline comment composer must expand vertically on long text instead of single-line clipping ({comp_bounds:?})"
        );

        let grp_key = format!("grp-{}-Assignee", Uuid::from_u128(0xAA02));
        let toggle_sel = format!("id:issues-act-coalesce-toggle-{grp_key}");
        let hops_sel = format!("id:issues-act-coalesce-hops-{grp_key}");
        app.wait_for(&toggle_sel)
            .expect("3 consecutive assignee updates coalesced into expandable toggle");
        app.press(&toggle_sel).expect("click coalesce toggle");
        app.wait_for(&hops_sel)
            .expect("clicking coalesce badge reveals inline 3-step history");

        // Quote action mounts dismissible quote preview strip.
        let quote_sel = format!("id:issues-act-quote-{}", Uuid::from_u128(0xAA01));
        app.press(&quote_sel).expect("click quote reply");
        app.wait_for("id:issues-act-quote-preview")
            .expect("quote preview bar mounted");

        // Comments-only filter hides coalesced system toggle while keeping comment card mounted.
        app.press("id:issues-act-filter-comments")
            .expect("switch to comments only");
        let card_sel = format!("id:issues-act-comment-card-{}", Uuid::from_u128(0xAA01));
        app.wait_for(&card_sel)
            .expect("comment card remains mounted under comments-only filter");

        // Destructive comment delete opens centered oarchat_confirm_dialog.
        let del_sel = format!("id:issues-act-del-{}", Uuid::from_u128(0xAA01));
        app.press(&del_sel).expect("click delete comment");
        app.wait_for("id:issues-confirm-delete-comment")
            .expect("centered destructive confirm dialog mounted");

        // Mobile Detail: clicking comment `...` opens Quiet Precision Bottom Sheet.
        #[component]
        fn ActivityMobileSheetProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_mobile_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);
            let issue_id = store
                .issues
                .issues
                .with_untracked(|l| l.first().expect("fixture issue").id);
            let me_id = store.current_user_id.get_untracked();
            let me_name = store.current_user_name.get_untracked();
            store.issues.issues.update(|list| {
                if let Some(iss) = list.iter_mut().find(|i| i.id == issue_id) {
                    iss.activities = vec![IssueActivityDto {
                        id: Uuid::from_u128(0xBB01),
                        issue_id,
                        actor_id: me_id,
                        actor_name: me_name.clone(),
                        kind: "comment".into(),
                        body: "Mobile test comment".into(),
                        created_at: Utc::now(),
                    }];
                }
            });
            view()
                .size_full()
                .flex_col()
                .child(issues_activity_section(
                    store,
                    issue_id,
                    ActivitySurfaceMode::MobileDetail,
                ))
                .child(render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<ActivityMobileSheetProbe>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start ActivityMobileSheetProbe");
        let more_sel = format!("id:issues-act-m-more-{}", Uuid::from_u128(0xBB01));
        mapp.wait_for(&more_sel)
            .expect("mobile comment more button mounted");
        mapp.press(&more_sel).expect("click mobile comment more");
        mapp.wait_for("id:issues-mobile-comment-actions-sheet")
            .expect("mobile comment actions Bottom Sheet mounted");
    }

    #[test]
    fn shared_textarea_wraps_multiline_and_search_input_clears_without_nested_borders() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};
        use oarchat_ui::{ViewportProfile, oarchat_search_input, oarchat_textarea};

        #[component]
        fn SharedInputsProbe() -> impl IntoElement {
            let vp = ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            };
            let desc = signal(String::new());
            let query = signal(String::new());
            view()
                .size_full()
                .p(px(16.0))
                .flex_col()
                .gap(px(12.0))
                .child(oarchat_search_input(
                    "probe-search",
                    Some("probe-search-clear"),
                    query,
                    "Search",
                    vp,
                ))
                .child(
                    oarchat_textarea("probe-textarea", desc, "Description", vp, 76.0, 180.0)
                        .w_full(),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<SharedInputsProbe>());
        cfg.viewport = Size::new(Points(420.0), Points(480.0));
        let mut app = Headless::start(cfg).expect("start SharedInputsProbe");

        app.wait_for("id:probe-search")
            .expect("search input mounted");
        app.type_text("id:probe-search", "OAR-3")
            .expect("type search query");
        app.wait_for("id:probe-search-clear")
            .expect("clear button appears when query non-empty");
        app.press("id:probe-search-clear")
            .expect("click clear button");

        let long_desc = "line1 aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        app.type_text("id:probe-textarea", long_desc)
            .expect("type long description");
        let tb = app
            .screen()
            .layout("id:probe-textarea")
            .expect("query textarea bounds")
            .expect("textarea laid out")
            .bounds;
        assert!(
            tb.size.width.0 <= 388.5,
            "textarea must stay strictly inside parent width ({tb:?})"
        );
        assert!(
            tb.size.height.0 >= 76.0,
            "textarea must render at multiline height >= 76pt ({tb:?})"
        );
    }
}
