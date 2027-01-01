//! OarChat Issues / Linear-grade Issue Tracker UI (100% Pure Rust NSH, Quiet Precision v5.0).
//!
//! Shared across Desktop Floating Islands, Docked Channel Issues Panel (`RightPanel::ChannelIssues`),
//! Embedded Live Issue Cards in Chat Streams, and Mobile Hub Level-2/3 screens + Bottom Sheets.

pub mod activity;
pub mod channel_panel;
pub mod desktop;
pub mod dialogs;
pub mod git_branch;
pub mod mobile;
pub mod projects;

pub use activity::localize_issue_activity_body;
pub use channel_panel::channel_issues_panel;
pub use dialogs::render_issues_overlays;
pub use mobile::{
    issues_mobile_channel_screen, issues_mobile_detail_screen, issues_mobile_list_screen,
};

use crate::issues_api;
use crate::issues_state::{
    IssuesNavSection, TriageSort, TriageSourceFilter, is_issue_active_triage,
    is_issue_snoozed_triage,
};
use crate::state::{ClientStore, RailView, WorkspaceAppId};
use chrono::{DateTime, Utc};
use nsh_core::element::{ClipboardWrite, ImageSrc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ISSUE_PRIORITY_HIGH, ISSUE_PRIORITY_LOW, ISSUE_PRIORITY_MEDIUM, ISSUE_PRIORITY_NONE,
    ISSUE_PRIORITY_URGENT, ISSUE_STATUS_BACKLOG, ISSUE_STATUS_CANCELED, ISSUE_STATUS_DONE,
    ISSUE_STATUS_IN_PROGRESS, ISSUE_STATUS_IN_REVIEW, ISSUE_STATUS_TODO, ISSUE_STATUS_TRIAGE,
    IssueBurnupPointDto, IssueCardDto, IssueCycleDto, IssueDto,
};
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    TideAdaptivePalette as P, TideIcon as I, oarchat_tooltip, tide_icon, ui_card, ui_col,
    ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

/// Strictly bounded single-line truncated text inside a horizontal flex row.
/// Chains `flex_1().min_w(0).truncate()` so Taffy `min-width: auto` never lets long
/// CJK/Latin labels paint over trailing counts, chevrons, or hover actions.
#[inline]
pub(crate) fn trunc_flex(t: Text) -> Text {
    t.flex_1().min_w(px(0.0)).truncate()
}

/// Shrink-only truncated text inside a horizontal flex row (e.g., header titles followed
/// immediately by inline count pills, or centered segmented tab labels).
#[inline]
pub(crate) fn trunc_shrink(t: Text) -> Text {
    t.flex_shrink_1().min_w(px(0.0)).truncate()
}

/// Flex-1 `min-width: 0` `overflow: hidden` container for 2-zone flex isolation and
/// wrapping `dynamic(...)` text slots inside horizontal flex rows.
#[inline]
pub(crate) fn flex_min0(v: View) -> View {
    v.flex_1().min_w(px(0.0)).overflow_hidden()
}

pub const WORKFLOW_STATUS_ORDER: &[&str] = &[
    ISSUE_STATUS_IN_PROGRESS,
    ISSUE_STATUS_IN_REVIEW,
    ISSUE_STATUS_TODO,
    ISSUE_STATUS_BACKLOG,
    ISSUE_STATUS_DONE,
    ISSUE_STATUS_CANCELED,
];

pub const ALL_PICKABLE_STATUSES: &[&str] = &[
    ISSUE_STATUS_TRIAGE,
    ISSUE_STATUS_BACKLOG,
    ISSUE_STATUS_TODO,
    ISSUE_STATUS_IN_PROGRESS,
    ISSUE_STATUS_IN_REVIEW,
    ISSUE_STATUS_DONE,
    ISSUE_STATUS_CANCELED,
];

pub const ALL_PICKABLE_PRIORITIES: &[&str] = &[
    ISSUE_PRIORITY_URGENT,
    ISSUE_PRIORITY_HIGH,
    ISSUE_PRIORITY_MEDIUM,
    ISSUE_PRIORITY_LOW,
    ISSUE_PRIORITY_NONE,
];

pub const PRESET_ISSUE_LABELS: &[&str] = &[
    "Rust",
    "Sync",
    "Design",
    "Mobile",
    "UI",
    "Desktop",
    "Security",
    "RBAC",
    "Backend",
    "Search",
    "Perf",
    "Integrations",
    "Incident",
    "Support",
];

pub fn label_chip(label: &str) -> View {
    let (fg, bg) = match label {
        "Incident" | "Security" => (P::red_text(), P::red_soft()),
        "Support" | "Mobile" | "RBAC" => (P::amber_text(), P::amber_soft()),
        "Sync" | "Perf" | "Search" => (P::green_text(), P::green_soft()),
        "Design" | "Integrations" => (P::purple(), P::purple_soft()),
        _ => (P::accent(), P::accent_soft()),
    };
    view()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(ui_txt(label.to_string(), T::MICRO, FontWeight::MEDIUM, fg))
}

/// Extracts unique issue keys like `OAR-142` referenced inside free-form chat text.
pub fn extract_issue_keys_from_text(body: &str, prefix: &str) -> Vec<String> {
    let pfx = prefix.trim().to_ascii_uppercase();
    if pfx.is_empty() || !body.contains('-') {
        return Vec::new();
    }
    let bytes = body.as_bytes();
    let pfx_bytes = pfx.as_bytes();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + pfx_bytes.len() + 2 <= bytes.len() {
        let prev_ok = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        if prev_ok
            && bytes[i..i + pfx_bytes.len()].eq_ignore_ascii_case(pfx_bytes)
            && bytes[i + pfx_bytes.len()] == b'-'
        {
            let start_num = i + pfx_bytes.len() + 1;
            let mut end_num = start_num;
            while end_num < bytes.len() && bytes[end_num].is_ascii_digit() {
                end_num += 1;
            }
            if end_num > start_num && end_num - start_num <= 7 {
                let next_ok = end_num == bytes.len() || !bytes[end_num].is_ascii_alphanumeric();
                if next_ok {
                    let key = format!("{pfx}-{}", &body[start_num..end_num]);
                    if !out.contains(&key) {
                        out.push(key);
                        if out.len() >= 5 {
                            break;
                        }
                    }
                    i = end_num;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Renders clickable ceramic inline chips below any chat message mentioning `OAR-xxx` keys.
pub(crate) fn render_inline_issue_chips_el(store: ClientStore, body: &str) -> AnyElement {
    let prefix = store.issues.key_prefix.get_untracked();
    let keys = extract_issue_keys_from_text(body, &prefix);
    if keys.is_empty() {
        return view().into_element();
    }
    dynamic(move || {
        let is_guest = store.is_workspace_guest();
        let resolved: Vec<(Uuid, String, String, String)> = store.issues.issues.with(|list| {
            keys.iter()
                .filter_map(|k| {
                    list.iter().find(|iss| {
                        iss.key.eq_ignore_ascii_case(k)
                            && (!is_guest
                                || (iss.channel_id.is_some()
                                    && iss.status != ISSUE_STATUS_TRIAGE
                                    && iss.source_type.as_deref() != Some("beacon")))
                    })
                })
                .map(|iss| {
                    (
                        iss.id,
                        iss.key.clone(),
                        iss.status.clone(),
                        iss.title.clone(),
                    )
                })
                .collect()
        });
        if resolved.is_empty() {
            return view();
        }
        let mut row = ui_row(6.0).w_full().flex_wrap().mt(px(6.0));
        for (id, key, status, title) in resolved {
            let (st_ic, st_col) = status_icon_and_color(&status);
            row = row.child(
                ui_pressable(
                    &format!("inline-issue-chip-{}", key.to_ascii_lowercase()),
                    move || {
                        open_issue_detail_from_anywhere(store, id);
                    },
                )
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .max_w(px(280.0))
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .hover(|s| s.bg(P::accent_soft_hover()))
                .child(tide_icon(st_ic, 12.0, st_col))
                .child(ui_txt(key, T::MICRO, FontWeight::SEMIBOLD, P::accent()).flex_shrink_0())
                .child(
                    ui_txt(title, T::MICRO, FontWeight::MEDIUM, P::ink2())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                ),
            );
        }
        row
    })
}

pub fn status_label_key(status: &str) -> &'static str {
    match status {
        ISSUE_STATUS_TRIAGE => "issuesStatusTriage",
        ISSUE_STATUS_BACKLOG => "issuesStatusBacklog",
        ISSUE_STATUS_TODO => "issuesStatusTodo",
        ISSUE_STATUS_IN_PROGRESS => "issuesStatusInProgress",
        ISSUE_STATUS_IN_REVIEW => "issuesStatusInReview",
        ISSUE_STATUS_DONE => "issuesStatusDone",
        ISSUE_STATUS_CANCELED => "issuesStatusCanceled",
        _ => "issuesStatusTodo",
    }
}

pub fn status_icon_and_color(status: &str) -> (I, AdaptiveColor) {
    match status {
        ISSUE_STATUS_TRIAGE => (I::Inbox, P::amber()),
        ISSUE_STATUS_BACKLOG => (I::Clock, P::ink3()),
        ISSUE_STATUS_TODO => (I::ListChecks, P::ink2()),
        ISSUE_STATUS_IN_PROGRESS => (I::RefreshCw, P::accent()),
        ISSUE_STATUS_IN_REVIEW => (I::Eye, P::purple()),
        ISSUE_STATUS_DONE => (I::CheckCircle, P::green()),
        ISSUE_STATUS_CANCELED => (I::Close, P::ink4()),
        _ => (I::ListChecks, P::ink2()),
    }
}

pub fn status_pill_colors(status: &str) -> (AdaptiveColor, AdaptiveColor) {
    match status {
        ISSUE_STATUS_TRIAGE => (P::amber_text(), P::amber_soft()),
        ISSUE_STATUS_IN_PROGRESS => (P::accent(), P::accent_soft()),
        ISSUE_STATUS_IN_REVIEW => (P::purple(), P::purple_soft()),
        ISSUE_STATUS_DONE => (P::green_text(), P::green_soft()),
        ISSUE_STATUS_CANCELED => (P::ink3(), P::well()),
        _ => (P::ink2(), P::well()),
    }
}

pub fn priority_label_key(priority: &str) -> &'static str {
    match priority {
        ISSUE_PRIORITY_URGENT => "issuesPriorityUrgent",
        ISSUE_PRIORITY_HIGH => "issuesPriorityHigh",
        ISSUE_PRIORITY_MEDIUM => "issuesPriorityMedium",
        ISSUE_PRIORITY_LOW => "issuesPriorityLow",
        _ => "issuesPriorityNone",
    }
}

pub fn priority_icon_and_colors(priority: &str) -> (I, AdaptiveColor, AdaptiveColor) {
    match priority {
        ISSUE_PRIORITY_URGENT => (I::AlertTriangle, P::red_text(), P::red_soft()),
        ISSUE_PRIORITY_HIGH => (I::ArrowUp, P::amber_text(), P::amber_soft()),
        ISSUE_PRIORITY_MEDIUM => (I::Sliders, P::accent(), P::accent_soft()),
        ISSUE_PRIORITY_LOW => (I::ArrowDown, P::ink2(), P::well()),
        _ => (I::Minus, P::ink3(), P::well()),
    }
}

pub fn status_pill(store: ClientStore, status: &str) -> View {
    let (icon, ic_col) = status_icon_and_color(status);
    let (fg, bg) = status_pill_colors(status);
    ui_row(4.0)
        .flex_shrink_0()
        .items_center()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tide_icon(icon, 11.0, ic_col))
        .child(ui_txt(
            store.tr(status_label_key(status)),
            T::MICRO,
            FontWeight::SEMIBOLD,
            fg,
        ))
}

pub fn priority_pill(store: ClientStore, priority: &str) -> View {
    let (icon, fg, bg) = priority_icon_and_colors(priority);
    ui_row(4.0)
        .flex_shrink_0()
        .items_center()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tide_icon(icon, 11.0, fg))
        .child(ui_txt(
            store.tr(priority_label_key(priority)),
            T::MICRO,
            FontWeight::SEMIBOLD,
            fg,
        ))
}

pub fn source_badge(store: ClientStore, src_type: &str, label: Option<&str>) -> View {
    let (icon, key, fg, bg) = match src_type {
        "beacon" => (
            I::Server,
            "issuesSourceBeacon",
            P::red_text(),
            P::red_soft(),
        ),
        "support" => (
            I::Headset,
            "issuesSourceSupport",
            P::amber_text(),
            P::amber_soft(),
        ),
        "github" => (
            I::BrandGithub,
            "issuesSourceGithub",
            P::purple(),
            P::purple_soft(),
        ),
        _ => (I::Chat, "issuesSourceChat", P::accent(), P::accent_soft()),
    };
    let txt = label
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| store.tr(key));
    ui_row(4.0)
        .self_start()
        .flex_shrink_0()
        .max_w(px(220.0))
        .overflow_hidden()
        .items_center()
        .px(px(7.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(view().flex_shrink_0().child(tide_icon(icon, 11.0, fg)))
        .child(trunc_shrink(ui_txt(txt, T::MICRO, FontWeight::MEDIUM, fg)))
}

/// Minimal Linear-style priority signal icon (avoids noisy rainbow pills inside queues and borderless inspectors).
pub fn priority_signal_icon(priority: &str) -> View {
    match priority {
        ISSUE_PRIORITY_URGENT => view()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .rounded(px(4.0))
            .bg(P::red())
            .items_center()
            .justify_center()
            .child(tide_icon(I::AlertTriangle, 10.5, P::on_brand())),
        ISSUE_PRIORITY_HIGH => view()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::ArrowUp, 13.0, P::amber_text())),
        ISSUE_PRIORITY_MEDIUM => view()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Sliders, 12.0, P::ink3())),
        ISSUE_PRIORITY_LOW => view()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::ArrowDown, 12.5, P::ink4())),
        _ => view()
            .flex_shrink_0()
            .w(px(16.0))
            .h(px(16.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Minus, 12.0, P::ink4())),
    }
}

/// Quiet micro source label (`6px` semantic dot + crisp text, zero heavy capsule clutter inside queue cards).
pub fn source_micro_tag(store: ClientStore, src_type: &str, label: Option<&str>) -> View {
    let (dot_col, key) = match src_type {
        "beacon" => (P::red(), "issuesSourceBeacon"),
        "support" => (P::amber(), "issuesSourceSupport"),
        "github" => (P::purple(), "issuesSourceGithub"),
        _ => (P::accent(), "issuesSourceChat"),
    };
    let txt = label
        .filter(|s| !s.trim().is_empty())
        .map(ToString::to_string)
        .unwrap_or_else(|| store.tr(key));
    ui_row(5.0)
        .self_start()
        .flex_shrink_0()
        .max_w(px(210.0))
        .items_center()
        .child(
            view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(dot_col),
        )
        .child(
            ui_txt(txt, T::MICRO, FontWeight::MEDIUM, P::ink2())
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
}

/// Maps a curated 6-tone Quiet Precision label token (`red|amber|blue|green|purple|slate`)
/// to its adaptive `TideAdaptivePalette` dot color (automatic Light/Dark contrast, zero raw hex).
pub fn label_tone_color(tone: &str) -> AdaptiveColor {
    match tone.trim().to_ascii_lowercase().as_str() {
        "red" => P::red(),
        "amber" => P::amber(),
        "green" => P::green(),
        "purple" => P::purple(),
        "slate" => P::ink3(),
        _ => P::accent(),
    }
}

/// Resolves the live semantic tone token for a label name from `store.issues.workspace_labels`,
/// falling back to `oarchat_protocol::default_issue_label_tone`.
pub fn resolved_label_tone(store: ClientStore, label: &str) -> String {
    let key = label.trim().to_ascii_lowercase();
    store
        .issues
        .workspace_labels
        .with(|lbs| {
            lbs.iter()
                .find(|l| l.name.trim().to_ascii_lowercase() == key)
                .map(|l| l.color_token.clone())
        })
        .unwrap_or_else(|| oarchat_protocol::default_issue_label_tone(label).to_string())
}

/// Quiet dot-accent label chip used in borderless inspectors, cards, and list rows.
pub fn quiet_label_chip(label: &str) -> View {
    let dot_col = label_tone_color(oarchat_protocol::default_issue_label_tone(label));
    ui_row(5.0)
        .flex_shrink_0()
        .items_center()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .w(px(5.5))
                .h(px(5.5))
                .rounded(px(R::FULL))
                .bg(dot_col),
        )
        .child(ui_txt(
            label.to_string(),
            T::MICRO,
            FontWeight::MEDIUM,
            P::ink2(),
        ))
}

/// Reactive Quiet Precision label chip whose 6px semantic color dot updates live whenever
/// workspace label colors are edited in Workspace Labels Manager.
pub fn quiet_label_chip_for(store: ClientStore, label: &str) -> View {
    let lbl_owned = label.to_string();
    let lbl_for_color = lbl_owned.clone();
    ui_row(5.0)
        .flex_shrink_0()
        .items_center()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .w(px(5.5))
                .h(px(5.5))
                .rounded(px(R::FULL))
                .bg(move || label_tone_color(&resolved_label_tone(store, &lbl_for_color))),
        )
        .child(ui_txt(lbl_owned, T::MICRO, FontWeight::MEDIUM, P::ink2()))
}

/// Quiet Precision label chip with a compact inline `×` quick-remove trigger for inspectors,
/// Triage inline properties bar, and Create Issue draft rows.
pub fn quiet_label_chip_removable(
    store: ClientStore,
    label: &str,
    remove_id: String,
    on_remove: impl Fn() + 'static,
) -> View {
    let lbl_owned = label.to_string();
    let lbl_for_color = lbl_owned.clone();
    let tip_lbl = store.tr_args("issuesLabelRemoveTooltip", &[("name", label)]);
    ui_row(4.5)
        .flex_shrink_0()
        .items_center()
        .pl(px(8.0))
        .pr(px(4.5))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .w(px(5.5))
                .h(px(5.5))
                .rounded(px(R::FULL))
                .bg(move || label_tone_color(&resolved_label_tone(store, &lbl_for_color))),
        )
        .child(ui_txt(lbl_owned, T::MICRO, FontWeight::MEDIUM, P::ink2()))
        .child(
            ui_pressable(&remove_id, on_remove)
                .w(px(15.0))
                .h(px(15.0))
                .rounded(px(R::FULL))
                .items_center()
                .justify_center()
                .bg(P::transparent())
                .hover(|s| s.bg(P::well()))
                .tooltip(oarchat_tooltip(move || tip_lbl.clone()))
                .child(tide_icon(I::Close, 9.5, P::ink3())),
        )
}

pub fn priority_rank(priority: &str) -> u8 {
    match priority {
        ISSUE_PRIORITY_URGENT => 0,
        ISSUE_PRIORITY_HIGH => 1,
        ISSUE_PRIORITY_MEDIUM => 2,
        ISSUE_PRIORITY_LOW => 3,
        _ => 4,
    }
}

pub fn jump_to_issue_source(store: ClientStore, iss: &IssueDto) {
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    match iss.source_type.as_deref() {
        Some("beacon") => {
            if store.is_workspace_guest_untracked() {
                return;
            }
            let node_id = iss.source_beacon_node_id.clone();
            batch(|| {
                store.dismiss_workspace_app_transient_overlays(true);
                store.open_workspace_app(WorkspaceAppId::Beacon);
                if let Some(nid) = node_id {
                    store.monitor.active_node_id.set(Some(nid));
                    if is_compact {
                        store.monitor.mobile_node_open.set(true);
                    }
                }
            });
        }
        Some("support") => {
            let sess_id = iss.source_support_session_id;
            batch(|| {
                store.dismiss_workspace_app_transient_overlays(true);
                store.active_workspace_app.set(None);
                store.rail_view.set(RailView::Support);
                if let Some(sid) = sess_id {
                    store.support.active_session_id.set(Some(sid));
                }
            });
        }
        _ => {
            if let Some(cid) = iss.channel_id {
                jump_to_channel(store, cid);
            }
        }
    }
}

fn is_duplicate_ascii_stopword(tok: &str) -> bool {
    matches!(
        tok,
        "the"
            | "and"
            | "for"
            | "with"
            | "from"
            | "that"
            | "this"
            | "into"
            | "when"
            | "have"
            | "been"
            | "will"
            | "issue"
            | "issues"
            | "support"
            | "channel"
            | "channels"
            | "message"
            | "messages"
            | "feature"
            | "update"
            | "create"
            | "button"
            | "dialog"
            | "triage"
            | "workspace"
            | "oarchat"
            | "click"
            | "allow"
            | "using"
            | "after"
            | "before"
            | "should"
            | "check"
            | "added"
            | "fixed"
    )
}

fn is_duplicate_cjk_glue_char(c: char) -> bool {
    matches!(
        c as u32,
        0x7684
            | 0x5728
            | 0x4E2D
            | 0x5E76
            | 0x548C
            | 0x4E0E
            | 0x4E3A
            | 0x4E86
            | 0x6309
            | 0x5C06
            | 0x628A
            | 0x4ECE
            | 0x5BF9
            | 0x81F3
            | 0x662F
            | 0x65F6
    )
}

fn is_duplicate_cjk_stopword_pair(a: char, b: char) -> bool {
    if is_duplicate_cjk_glue_char(a) || is_duplicate_cjk_glue_char(b) {
        return true;
    }
    matches!(
        (a as u32, b as u32),
        (0x652F, 0x6301)
            | (0x8BAE, 0x9898)
            | (0x9891, 0x9053)
            | (0x529F, 0x80FD)
            | (0x4F18, 0x5316)
            | (0x95EE, 0x9898)
            | (0x4FEE, 0x590D)
            | (0x6D88, 0x606F)
            | (0x5217, 0x8868)
            | (0x70B9, 0x51FB)
            | (0x9875, 0x9762)
            | (0x7EC4, 0x4EF6)
            | (0x72B6, 0x6001)
            | (0x4F7F, 0x7528)
            | (0x9700, 0x8981)
            | (0x53EF, 0x4EE5)
            | (0x8FDB, 0x884C)
            | (0x5904, 0x7406)
            | (0x7CFB, 0x7EDF)
            | (0x5DE5, 0x4F5C)
            | (0x7528, 0x6237)
            | (0x6570, 0x636E)
            | (0x663E, 0x793A)
            | (0x8BBE, 0x7F6E)
            | (0x83DC, 0x5355)
            | (0x6309, 0x94AE)
            | (0x5361, 0x7247)
            | (0x67E5, 0x770B)
            | (0x6DFB, 0x52A0)
            | (0x521B, 0x5EFA)
            | (0x66F4, 0x65B0)
            | (0x5220, 0x9664)
            | (0x8BB0, 0x5F55)
            | (0x76F8, 0x5173)
            | (0x901A, 0x8FC7)
            | (0x5B9E, 0x73B0)
            | (0x63D0, 0x4F9B)
            | (0x5BF9, 0x5E94)
            | (0x5DF2, 0x6709)
            | (0x5F53, 0x524D)
            | (0x6240, 0x6709)
            | (0x4E00, 0x4E2A)
            | (0x65E0, 0x6CD5)
            | (0x6CA1, 0x6709)
            | (0x5DF2, 0x7ECF)
            | (0x81EA, 0x52A8)
            | (0x76F4, 0x63A5)
            | (0x9ED8, 0x8BA4)
            | (0x540C, 0x65F6)
            | (0x4EE5, 0x53CA)
            | (0x6216, 0x8005)
            | (0x5982, 0x679C)
            | (0x65F6, 0x5019)
            | (0x5E94, 0x8BE5)
            | (0x7EE7, 0x7EED)
            | (0x786E, 0x8BA4)
            | (0x5B8C, 0x6210)
            | (0x6D4B, 0x8BD5)
            | (0x4E00, 0x952E)
            | (0x53F3, 0x952E)
            | (0x6279, 0x91CF)
            | (0x5207, 0x6362)
            | (0x9009, 0x4E2D)
            | (0x8F6C, 0x4E3A)
    )
}

fn tokenize_similarity(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let lower = text.to_ascii_lowercase();
    for raw in lower.split(|c: char| !c.is_ascii_alphanumeric()) {
        if raw.len() >= 3 && !is_duplicate_ascii_stopword(raw) && !out.iter().any(|x| x == raw) {
            out.push(raw.to_string());
        }
    }
    let cjk: Vec<char> = text
        .chars()
        .filter(|c| ('\u{4E00}'..='\u{9FFF}').contains(c))
        .collect();
    for win in cjk.windows(2) {
        if !is_duplicate_cjk_stopword_pair(win[0], win[1]) {
            let bi: String = win.iter().collect();
            if !out.iter().any(|x| x == &bi) {
                out.push(bi);
            }
        }
    }
    out
}

/// Finds the strongest high-confidence non-triage, non-canceled duplicate candidate in the workspace.
pub fn find_similar_issue_for_triage(
    store: ClientStore,
    iss: &IssueDto,
) -> Option<(Uuid, String, String)> {
    let src_tokens = tokenize_similarity(&format!(
        "{} {}",
        iss.title,
        iss.source_quote.as_deref().unwrap_or("")
    ));
    if src_tokens.is_empty() {
        return None;
    }
    store.issues.issues.with(|list| {
        let mut best: Option<(u32, Uuid, String, String)> = None;
        for cand in list {
            if cand.id == iss.id
                || cand.status == ISSUE_STATUS_TRIAGE
                || cand.status == ISSUE_STATUS_CANCELED
            {
                continue;
            }
            let cand_tokens = tokenize_similarity(&format!("{} {}", cand.title, cand.description));
            let mut matched_tokens = 0u32;
            let mut score = 0u32;
            for tok in &src_tokens {
                if cand_tokens.iter().any(|c| c == tok) {
                    matched_tokens += 1;
                    score += if tok.is_ascii() && tok.len() >= 4 {
                        4
                    } else {
                        3
                    };
                }
            }
            // Require at least 2 independent non-stopword matching tokens to avoid false positives.
            if matched_tokens < 2 {
                continue;
            }
            if iss.channel_id.is_some() && iss.channel_id == cand.channel_id {
                score += 2;
            }
            for lb in &iss.labels {
                if cand.labels.iter().any(|cl| cl == lb) {
                    score += 2;
                }
            }
            if score >= 8 && best.as_ref().is_none_or(|b| score > b.0) {
                best = Some((score, cand.id, cand.key.clone(), cand.title.clone()));
            }
        }
        best.map(|(_, id, key, title)| (id, key, title))
    })
}

fn triage_source_matches(iss: &IssueDto, filter: TriageSourceFilter) -> bool {
    match filter {
        TriageSourceFilter::All => true,
        TriageSourceFilter::Beacon => iss.source_type.as_deref() == Some("beacon"),
        TriageSourceFilter::Support => iss.source_type.as_deref() == Some("support"),
        TriageSourceFilter::Chat => {
            !matches!(iss.source_type.as_deref(), Some("beacon") | Some("support"))
        }
    }
}

fn sort_triage_vec(items: &mut [IssueDto], sort: TriageSort) {
    match sort {
        TriageSort::Priority => items.sort_by(|a, b| {
            priority_rank(&a.priority)
                .cmp(&priority_rank(&b.priority))
                .then_with(|| b.created_at.cmp(&a.created_at))
        }),
        TriageSort::Newest => items.sort_by_key(|a| std::cmp::Reverse(a.created_at)),
        TriageSort::Oldest => items.sort_by_key(|a| a.created_at),
    }
}

pub fn triage_source_counts(store: ClientStore) -> (usize, usize, usize, usize) {
    let now = Utc::now();
    store.issues.issues.with(|list| {
        let mut all = 0usize;
        let mut beacon = 0usize;
        let mut support = 0usize;
        let mut chat = 0usize;
        for iss in list {
            if !is_issue_active_triage(iss, now) {
                continue;
            }
            all += 1;
            match iss.source_type.as_deref() {
                Some("beacon") => beacon += 1,
                Some("support") => support += 1,
                _ => chat += 1,
            }
        }
        (all, beacon, support, chat)
    })
}

pub fn filter_triage_issues_for_mobile(store: ClientStore) -> Vec<IssueDto> {
    let st = store.issues;
    let q = st.mobile_search_query.get().trim().to_ascii_lowercase();
    let src_filter = st.triage_source_filter.get();
    let fp = st.filter_priority.get();
    let unassigned_only = st.triage_unassigned_only.get();
    let show_snoozed = st.triage_show_snoozed.get();
    let sort = st.triage_sort.get();
    let now = Utc::now();
    let mut items: Vec<IssueDto> = st.issues.with(|list| {
        list.iter()
            .filter(|iss| {
                let triage_ok = if show_snoozed {
                    is_issue_snoozed_triage(iss, now)
                } else {
                    is_issue_active_triage(iss, now)
                };
                if !triage_ok {
                    return false;
                }
                if !triage_source_matches(iss, src_filter) {
                    return false;
                }
                // Triage only exposes an "Urgent only" priority filter; never let non-triage
                // workspace priority filters (e.g. "high") ghost-hide Triage items.
                if fp.as_deref() == Some(ISSUE_PRIORITY_URGENT)
                    && iss.priority != ISSUE_PRIORITY_URGENT
                {
                    return false;
                }
                if unassigned_only && iss.assignee_id.is_some() {
                    return false;
                }
                if !q.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {}",
                        iss.key,
                        iss.title,
                        iss.source_label.as_deref().unwrap_or(""),
                        iss.source_quote.as_deref().unwrap_or(""),
                        iss.labels.join(" ")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&q) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect()
    });
    sort_triage_vec(&mut items, sort);
    items
}

pub fn format_relative_short(store: ClientStore, ts: DateTime<Utc>) -> String {
    let secs = (Utc::now() - ts).num_seconds().max(0);
    if secs < 60 {
        store.tr("beaconAgoJustNow")
    } else if secs < 3600 {
        store.tr_args("beaconAgoMins", &[("n", &(secs / 60).to_string())])
    } else if secs < 86_400 {
        store.tr_args("beaconAgoHours", &[("n", &(secs / 3600).to_string())])
    } else {
        store.tr_args("beaconAgoDays", &[("n", &(secs / 86_400).to_string())])
    }
}

pub fn copy_to_clipboard_with_toast(store: ClientStore, val: String, toast_key: &'static str) {
    let write = set_clipboard_text(val);
    crate::live_api::spawn_app(async move {
        if !matches!(write.await, ClipboardWrite::Failed) {
            store.show_toast(store.tr(toast_key), OpsToastTone::Info);
        }
    });
}

pub fn jump_to_channel(store: ClientStore, channel_id: Uuid) {
    if channel_id.is_nil() {
        return;
    }
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    batch(|| {
        store.dismiss_workspace_app_transient_overlays(true);
        store.active_workspace_app.set(None);
        store.rail_view.set(RailView::Home);
        store.select_channel(channel_id);
        if is_compact {
            store.mobile_chat_open.set(true);
        }
    });
}

pub fn open_issue_detail_from_anywhere(store: ClientStore, issue_id: Uuid) {
    let is_guest = store.is_workspace_guest_untracked();
    let guest_channel_id = if is_guest {
        let from_issues = store.issues.issues.with_untracked(|list| {
            list.iter().find(|i| i.id == issue_id).and_then(|iss| {
                (iss.channel_id.is_some()
                    && iss.status != ISSUE_STATUS_TRIAGE
                    && iss.source_type.as_deref() != Some("beacon"))
                .then_some(iss.channel_id)
                .flatten()
            })
        });
        from_issues.or_else(|| {
            store.issue_cards.with_untracked(|cards| {
                cards
                    .values()
                    .find(|c| c.issue_id == issue_id && !c.is_restricted_for_guest())
                    .and_then(|c| c.channel_id)
            })
        })
    } else {
        None
    };
    if is_guest {
        let Some(cid) = guest_channel_id else {
            return;
        };
        store.open_guest_channel_issue(cid, issue_id);
        return;
    }
    let is_compact = store.viewport_flags_memo.get_untracked().is_compact_shell;
    store.open_workspace_app(WorkspaceAppId::Issues);
    issues_api::hydrate_issues(store, false);
    store.issues.select_issue(issue_id, !is_compact);
    if is_compact {
        store.issues.mobile_detail_open.set(true);
    }
}

/// Resolves the currently displayed Cycle: explicit `selected_cycle_id` if present,
/// otherwise the `"active"` cycle, otherwise the first available cycle.
pub(crate) fn resolved_active_cycle(store: ClientStore) -> Option<IssueCycleDto> {
    let st = store.issues;
    let picked = st.selected_cycle_id.get();
    st.cycles.with(|cs| {
        picked
            .and_then(|id| cs.iter().find(|c| c.id == id).cloned())
            .or_else(|| cs.iter().find(|c| c.status == "active").cloned())
            .or_else(|| cs.first().cloned())
    })
}

/// Formats a calm relative countdown badge for a cycle (`"剩余 10 天"` / `"10d left"` / `"Ended"`).
pub(crate) fn cycle_countdown_label(store: ClientStore, cycle: &IssueCycleDto) -> String {
    let now = Utc::now();
    if cycle.status == "completed" || cycle.ends_at <= now {
        return store.tr("issuesCycleEnded");
    }
    if cycle.status == "upcoming" && cycle.starts_at > now {
        let days = (cycle.starts_at - now).num_days().max(1);
        return store.tr_args("issuesCycleStartsIn", &[("n", &days.to_string())]);
    }
    let days = (cycle.ends_at - now).num_days().max(1);
    store.tr_args("issuesCycleDaysLeft", &[("n", &days.to_string())])
}

/// Crisp 4-series theme-reactive SVG Burn-up curve (`Scope`, `Ideal`, `Active`, `Completed`)
/// driven purely by `currentColor` palette tokens (zero hardcoded hex colors, zero clipping).
/// Note: `IssueBurnupPointDto::in_progress` is cumulative (`completed + active`), matching
/// `backend/src/issues.rs::build_cycle_burnup` and offline fixtures.
pub(crate) fn render_cycle_burnup_svg(points: &[IssueBurnupPointDto], height_pt: f32) -> View {
    let fallback_pts: Vec<IssueBurnupPointDto>;
    let effective_pts: &[IssueBurnupPointDto] = if points.is_empty() {
        fallback_pts = vec![
            IssueBurnupPointDto {
                label: "D1".into(),
                scope: 0,
                in_progress: 0,
                completed: 0,
            },
            IssueBurnupPointDto {
                label: "D7".into(),
                scope: 0,
                in_progress: 0,
                completed: 0,
            },
            IssueBurnupPointDto {
                label: "D14".into(),
                scope: 0,
                in_progress: 0,
                completed: 0,
            },
        ];
        &fallback_pts
    } else {
        points
    };

    let wf = 540.0_f64;
    let hf = f64::from(height_pt.max(64.0));
    let pad_l = 4.0_f64;
    let pad_r = 6.0_f64;
    let pad_t = 8.0_f64;
    let pad_b = 6.0_f64;
    let plot_w = (wf - pad_l - pad_r).max(1.0);
    let plot_h = (hf - pad_t - pad_b).max(1.0);

    let max_raw = effective_pts
        .iter()
        .map(|p| p.scope.max(p.in_progress).max(p.completed))
        .max()
        .unwrap_or(0);
    let scale_top = max_raw.max(2) as f64;
    let y_max = scale_top;
    let y_of = |v: f64| -> f64 { pad_t + (1.0 - (v / y_max).clamp(0.0, 1.0)) * plot_h };
    let n = effective_pts.len();
    let x_of = |i: usize| -> f64 {
        if n <= 1 {
            pad_l + plot_w * 0.5
        } else {
            pad_l + (i as f64 / (n - 1) as f64) * plot_w
        }
    };

    let y_top = y_of(scale_top);
    let y_mid = y_of(scale_top * 0.5);
    let y_zero = y_of(0.0);

    let grid_svg = ImageSrc::svg_markup(&format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><line x1="{pad_l:.1}" y1="{y_top:.1}" x2="{x_end:.1}" y2="{y_top:.1}" stroke="currentColor" stroke-width="1" stroke-opacity="0.55"/><line x1="{pad_l:.1}" y1="{y_mid:.1}" x2="{x_end:.1}" y2="{y_mid:.1}" stroke="currentColor" stroke-width="1" stroke-opacity="0.45"/><line x1="{pad_l:.1}" y1="{y_zero:.1}" x2="{x_end:.1}" y2="{y_zero:.1}" stroke="currentColor" stroke-width="1.1" stroke-opacity="0.85"/></svg>"#,
        x_end = wf - pad_r
    ));

    let mut chart_box = view()
        .test_id("issues-cycle-burnup-svg")
        .relative()
        .flex_1()
        .min_w(px(0.0))
        .h(px(height_pt))
        .child(
            view()
                .absolute()
                .inset_0()
                .text_color(P::line_strong())
                .child(svg(grid_svg).w_full().h_full()),
        );

    if n >= 2 {
        let mut scope_pts = String::new();
        let mut active_pts = String::new();
        let mut done_pts = String::new();
        let mut done_dots = String::new();
        let mut active_dots = String::new();
        for (i, pt) in effective_pts.iter().enumerate() {
            let x = x_of(i);
            let ys = y_of(pt.scope as f64);
            let cum_active = pt.in_progress.max(pt.completed) as f64;
            let ya = y_of(cum_active);
            let yd = y_of(pt.completed as f64);
            if i > 0 {
                scope_pts.push(' ');
                active_pts.push(' ');
                done_pts.push(' ');
            }
            scope_pts.push_str(&format!("{x:.1},{ys:.1}"));
            active_pts.push_str(&format!("{x:.1},{ya:.1}"));
            done_pts.push_str(&format!("{x:.1},{yd:.1}"));
            active_dots.push_str(&format!(
                r#"<circle cx="{x:.1}" cy="{ya:.1}" r="2.6" fill="currentColor"/>"#
            ));
            done_dots.push_str(&format!(
                r#"<circle cx="{x:.1}" cy="{yd:.1}" r="2.8" fill="currentColor"/>"#
            ));
        }

        let x0 = x_of(0);
        let xn = x_of(n - 1);
        let last_scope_y = y_of(effective_pts.last().map_or(scale_top, |p| p.scope as f64));
        let ideal_svg = ImageSrc::svg_markup(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><line x1="{x0:.1}" y1="{y_zero:.1}" x2="{xn:.1}" y2="{last_scope_y:.1}" stroke="currentColor" stroke-width="1.3" stroke-dasharray="2.5 3.5" stroke-opacity="0.72"/></svg>"#
        ));
        let scope_svg = ImageSrc::svg_markup(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><polyline fill="none" stroke="currentColor" stroke-width="1.6" stroke-dasharray="5 3.5" stroke-linecap="round" stroke-linejoin="round" stroke-opacity="0.88" points="{scope_pts}"/></svg>"#
        ));
        let active_area = format!("{x0:.1},{y_zero:.1} {active_pts} {xn:.1},{y_zero:.1}");
        let active_svg = ImageSrc::svg_markup(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><polygon fill="currentColor" fill-opacity="0.10" points="{active_area}"/><polyline fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" points="{active_pts}"/>{active_dots}</svg>"#
        ));
        let done_area = format!("{x0:.1},{y_zero:.1} {done_pts} {xn:.1},{y_zero:.1}");
        let done_svg = ImageSrc::svg_markup(&format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {wf:.1} {hf:.1}" preserveAspectRatio="none"><polygon fill="currentColor" fill-opacity="0.16" points="{done_area}"/><polyline fill="none" stroke="currentColor" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round" points="{done_pts}"/>{done_dots}</svg>"#
        ));

        chart_box = chart_box
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .text_color(P::ink4())
                    .child(svg(ideal_svg).w_full().h_full()),
            )
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .text_color(P::ink3())
                    .child(svg(scope_svg).w_full().h_full()),
            )
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .text_color(P::accent())
                    .child(svg(active_svg).w_full().h_full()),
            )
            .child(
                view()
                    .absolute()
                    .inset_0()
                    .text_color(P::green())
                    .child(svg(done_svg).w_full().h_full()),
            );
    }

    let top_lbl = (scale_top as u32).to_string();
    let mid_lbl = ((scale_top * 0.5).round() as u32).to_string();
    let y_axis = ui_col(0.0)
        .flex_shrink_0()
        .w(px(22.0))
        .h(px(height_pt))
        .py(px(2.0))
        .items_end()
        .justify_between()
        .child(
            text(top_lbl)
                .font_family(F::MONO)
                .text_size(px(9.5))
                .text_color(P::ink4()),
        )
        .child(
            text(mid_lbl)
                .font_family(F::MONO)
                .text_size(px(9.5))
                .text_color(P::ink4()),
        )
        .child(
            text("0")
                .font_family(F::MONO)
                .text_size(px(9.5))
                .text_color(P::ink4()),
        );

    let step = if effective_pts.len() > 8 {
        (effective_pts.len() / 6).max(2)
    } else {
        1
    };
    let mut x_axis = ui_row(4.0)
        .w_full()
        .pl(px(26.0))
        .items_center()
        .justify_between();
    for (idx, pt) in effective_pts.iter().enumerate() {
        if idx == 0 || idx + 1 == effective_pts.len() || idx % step == 0 {
            x_axis = x_axis.child(
                text(pt.label.clone())
                    .font_family(F::MONO)
                    .text_size(px(10.0))
                    .text_color(P::ink4()),
            );
        }
    }

    ui_col(4.0)
        .w_full()
        .child(
            ui_row(4.0)
                .w_full()
                .items_center()
                .child(y_axis)
                .child(chart_box),
        )
        .child(x_axis)
}

pub fn filter_issues_for_desktop(store: ClientStore) -> Vec<IssueDto> {
    let st = store.issues;
    let nav = st.active_nav.get();
    let q = st.search_query.get().trim().to_ascii_lowercase();
    let prio = st.filter_priority.get();
    let mine_only = st.filter_mine_only.get();
    let label_filter = st
        .filter_label
        .get()
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty());
    let show_done = st.show_completed.get();
    let me_id = store.current_user_id.get();
    let active_cycle = resolved_active_cycle(store).map(|c| c.id);
    let triage_src = if nav == IssuesNavSection::Triage {
        st.triage_source_filter.get()
    } else {
        TriageSourceFilter::All
    };
    let triage_unassigned = if nav == IssuesNavSection::Triage {
        st.triage_unassigned_only.get()
    } else {
        false
    };
    let triage_sort = if nav == IssuesNavSection::Triage {
        Some(st.triage_sort.get())
    } else {
        None
    };
    let triage_show_snoozed = if nav == IssuesNavSection::Triage {
        st.triage_show_snoozed.get()
    } else {
        false
    };
    let now = Utc::now();

    let mut out: Vec<IssueDto> = st.issues.with(|list| {
        list.iter()
            .filter(|iss| {
                let nav_ok = match nav {
                    IssuesNavSection::Triage => {
                        if triage_show_snoozed {
                            is_issue_snoozed_triage(iss, now)
                        } else {
                            is_issue_active_triage(iss, now)
                        }
                    }
                    IssuesNavSection::MyIssues => {
                        iss.status != ISSUE_STATUS_TRIAGE
                            && me_id.is_some()
                            && iss.assignee_id == me_id
                    }
                    IssuesNavSection::AllIssues => iss.status != ISSUE_STATUS_TRIAGE,
                    IssuesNavSection::ActiveCycle => {
                        iss.status != ISSUE_STATUS_TRIAGE
                            && active_cycle.is_some()
                            && iss.cycle_id == active_cycle
                    }
                    IssuesNavSection::Projects => iss.status != ISSUE_STATUS_TRIAGE,
                    IssuesNavSection::Channel(cid) => {
                        iss.status != ISSUE_STATUS_TRIAGE && iss.channel_id == Some(cid)
                    }
                    IssuesNavSection::Project(pid) => {
                        iss.status != ISSUE_STATUS_TRIAGE && iss.project_id == Some(pid)
                    }
                };
                if !nav_ok {
                    return false;
                }
                if nav == IssuesNavSection::Triage {
                    if !triage_source_matches(iss, triage_src) {
                        return false;
                    }
                    if triage_unassigned && iss.assignee_id.is_some() {
                        return false;
                    }
                }
                if !show_done
                    && matches!(
                        nav,
                        IssuesNavSection::AllIssues
                            | IssuesNavSection::MyIssues
                            | IssuesNavSection::Channel(_)
                            | IssuesNavSection::Project(_)
                    )
                    && matches!(
                        iss.status.as_str(),
                        ISSUE_STATUS_DONE | ISSUE_STATUS_CANCELED
                    )
                {
                    return false;
                }
                if nav == IssuesNavSection::Triage {
                    // Triage only exposes "Urgent only" priority filtering; non-triage workspace
                    // filters (`filter_label`, `filter_mine_only`, `priority = high`) MUST NEVER
                    // silently hide Triage items behind invisible phantom filters.
                    if prio.as_deref() == Some(ISSUE_PRIORITY_URGENT)
                        && iss.priority != ISSUE_PRIORITY_URGENT
                    {
                        return false;
                    }
                } else {
                    if let Some(ref p) = prio
                        && &iss.priority != p
                    {
                        return false;
                    }
                    if mine_only && me_id.is_some() && iss.assignee_id != me_id {
                        return false;
                    }
                    if let Some(ref lb_q) = label_filter
                        && !iss
                            .labels
                            .iter()
                            .any(|lb| lb.trim().to_ascii_lowercase() == *lb_q)
                    {
                        return false;
                    }
                }
                if !q.is_empty() {
                    let hay = format!(
                        "{} {} {} {} {} {} {}",
                        iss.key,
                        iss.title,
                        iss.channel_name.as_deref().unwrap_or(""),
                        iss.assignee_name.as_deref().unwrap_or(""),
                        iss.source_label.as_deref().unwrap_or(""),
                        iss.source_quote.as_deref().unwrap_or(""),
                        iss.labels.join(" ")
                    )
                    .to_ascii_lowercase();
                    if !hay.contains(&q) {
                        return false;
                    }
                }
                true
            })
            .cloned()
            .collect()
    });
    if let Some(sort) = triage_sort {
        sort_triage_vec(&mut out, sort);
    }
    out
}

/// Primary Workspace App entry point (automatically adapts Desktop Floating Islands vs Mobile Hub).
pub fn issues_pane_view(store: ClientStore) -> View {
    issues_api::hydrate_issues(store, false);
    view()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(dynamic(move || {
            let vf = store.viewport_flags_memo.get();
            if vf.is_compact_shell {
                view()
                    .test_id("issues-pane-root")
                    .size_full()
                    .child(mobile::issues_mobile_list_screen(store))
            } else {
                desktop::issues_desktop_workspace(store)
            }
        }))
}

// ---------------------------------------------------------------------------
// Live-Synced Channel Issue Card Renderer (Chat Stream & Threads)
// ---------------------------------------------------------------------------

pub(crate) fn render_issue_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> AnyElement {
    let has_card = computed(move || {
        store.has_any_issue_cards_memo.get()
            && store.issue_cards.with(|m| m.contains_key(&stable_key))
    });
    dynamic(move || {
        if !has_card.get() {
            return view();
        }
        let card = store.issue_cards.with(|m| m.get(&stable_key).cloned());
        match card {
            Some(c) => render_issue_card_view(store, &c, touch),
            None => view(),
        }
    })
}

pub(crate) fn render_issue_card_view(store: ClientStore, card: &IssueCardDto, touch: bool) -> View {
    let is_guest = store.is_workspace_guest();
    if card.redacted || (is_guest && card.is_restricted_for_guest()) {
        return ui_card(12.0, R::MD)
            .test_id("issue-card-redacted")
            .w_full()
            .max_w(px(420.0))
            .mt(px(6.0))
            .bg(P::subtle())
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tide_icon(I::Lock, 15.0, P::ink3()))
                    .child(ui_txt(
                        store.tr("issuesCardRedactedTitle"),
                        T::SUBHEAD,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    )),
            )
            .child(ui_txt(
                store.tr("issuesCardRedactedSub"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
    }

    let issue_id = card.issue_id;
    let key_str = card.issue_key.clone();
    let (st_icon, st_col) = status_icon_and_color(&card.status);

    let header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(
            ui_row(6.0)
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .child(tide_icon(st_icon, 14.0, st_col))
                .child(
                    ui_txt(key_str.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink3())
                        .flex_shrink_0(),
                )
                .child(status_pill(store, &card.status)),
        )
        .child(priority_pill(store, &card.priority));

    let title_row = ui_txt(
        card.title.clone(),
        if touch { T::BODY_MOBILE } else { T::SUBHEAD },
        FontWeight::SEMIBOLD,
        P::ink(),
    );

    let mut meta = ui_row(8.0).w_full().flex_wrap().items_center();
    if let Some(ref assignee) = card.assignee_name {
        meta = meta.child(
            ui_row(4.0)
                .items_center()
                .child(tide_icon(I::User, 11.0, P::ink3()))
                .child(ui_txt(
                    assignee.clone(),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )),
        );
    }
    if let Some(ref cyc) = card.cycle_name {
        meta = meta.child(
            ui_row(4.0)
                .items_center()
                .child(tide_icon(I::RefreshCw, 11.0, P::ink3()))
                .child(ui_txt(cyc.clone(), T::MICRO, FontWeight::MEDIUM, P::ink3())),
        );
    }
    if card.subtask_total > 0 {
        meta = meta.child(
            ui_row(4.0)
                .items_center()
                .child(tide_icon(I::ListChecks, 11.0, P::ink3()))
                .child(ui_txt(
                    format!("{}/{}", card.subtask_done, card.subtask_total),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        );
    }
    if let Some(ref pr) = card.pr_ref {
        meta = meta.child(
            ui_row(4.0)
                .items_center()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(R::FULL))
                .bg(P::purple_soft())
                .child(tide_icon(I::BrandGithub, 10.0, P::purple()))
                .child(ui_txt(
                    pr.clone(),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::purple(),
                )),
        );
    }

    let footer = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .pt(px(6.0))
        .border_t_1()
        .border_color(P::line())
        .child(
            ui_row(5.0)
                .items_center()
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::green_dot()),
                )
                .child(ui_txt(
                    store.tr("issuesCardLiveSync"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        )
        .child(
            ui_pressable("issue-card-open-detail", move || {
                open_issue_detail_from_anywhere(store, issue_id);
            })
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .px(px(8.0))
            .py(px(3.0))
            .rounded(px(R::SM))
            .bg(P::accent_soft())
            .child(ui_txt(
                store.tr("issuesCardOpenDetail"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::accent(),
            ))
            .child(tide_icon(I::ArrowUpRight, 11.0, P::accent())),
        );

    ui_card(12.0, R::MD)
        .test_id(&format!("issue-card-{}", key_str.to_ascii_lowercase()))
        .w_full()
        .max_w(px(440.0))
        .mt(px(6.0))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            ui_col(8.0)
                .w_full()
                .child(header)
                .child(title_row)
                .child(meta)
                .child(footer),
        )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_protocol::{BatchUpdateIssuesRequest, ISSUE_PRIORITY_URGENT};

    #[component]
    fn IssuesLifecycleAndRbacFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        let ws_id = store.active_workspace_id.get_untracked();
        let ch_id = store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id))
            .expect("fixture has channel");

        // 1. Hydrate Issues via WorkspaceAppId::Issues
        store.open_workspace_app(WorkspaceAppId::Issues);
        assert_eq!(store.rail_view.get_untracked(), RailView::Apps);
        assert_eq!(
            store.active_workspace_app.get_untracked(),
            Some(WorkspaceAppId::Issues)
        );
        let initial_len = store.issues.issues.with_untracked(Vec::len);
        assert!(initial_len >= 6, "fixture should seed issues");
        let triage_before = store.issues.triage_count();
        assert!(triage_before >= 1, "fixture should seed triage items");

        // 2. Accept first triage item into active cycle
        let triage_id = store
            .issues
            .issues
            .with_untracked(|l| {
                l.iter()
                    .find(|i| i.status == ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
            })
            .expect("triage issue");
        issues_api::triage_decide(store, triage_id, "accept_cycle");
        assert_eq!(store.issues.triage_count(), triage_before - 1);
        let accepted = store
            .issues
            .issues
            .with_untracked(|l| l.iter().find(|i| i.id == triage_id).cloned())
            .expect("accepted issue");
        assert_eq!(accepted.status, ISSUE_STATUS_TODO);
        assert!(accepted.cycle_id.is_some());

        // 3. Create new issue without selecting an assignee -> must stay unassigned (never default to self),
        //    clearing project in a Project nav view must stay None, draft_create_more must reset,
        //    non-ActiveCycle nav must not force active_cycle, and CreateProject must not leak draft_channel_id.
        let sample_proj_id = store
            .issues
            .projects
            .with_untracked(|ps| ps.first().map(|p| p.id))
            .expect("demo project seeded");
        store
            .issues
            .active_nav
            .set(IssuesNavSection::Project(sample_proj_id));
        store.issues.draft_assignee_id.set(Some(Uuid::new_v4()));
        store.issues.draft_create_more.set(true);
        store.issues.prepare_create_draft(
            "Verify WAL checkpoint latency".into(),
            "Keep p99 under 4ms".into(),
            ISSUE_STATUS_TODO,
            ISSUE_PRIORITY_URGENT,
            Some(ch_id),
            Some("chat".into()),
            Some("#engineering".into()),
            Some("Original quote".into()),
            None,
            true,
        );
        assert_eq!(
            store.issues.draft_assignee_id.get_untracked(),
            None,
            "prepare_create_draft must reset draft_assignee_id to None"
        );
        assert!(
            !store.issues.draft_create_more.get_untracked(),
            "prepare_create_draft must reset draft_create_more to false"
        );
        assert_eq!(
            store.issues.draft_cycle_id.get_untracked(),
            None,
            "prepare_create_draft outside ActiveCycle nav must not force active_cycle"
        );
        assert_eq!(
            store.issues.draft_project_id.get_untracked(),
            Some(sample_proj_id),
            "prepare_create_draft inside Project nav pre-populates project_id"
        );
        // User explicitly clears project back to None before submitting -> must NOT snap back to sample_proj_id!
        store.issues.draft_project_id.set(None);
        issues_api::submit_create_issue(store);
        assert_eq!(
            store.issues.issues.with_untracked(Vec::len),
            initial_len + 1
        );
        let created_id = store
            .issues
            .selected_issue_id
            .get_untracked()
            .expect("created issue selected");
        let created_issue = store
            .issues
            .issues
            .with_untracked(|l| l.iter().find(|i| i.id == created_id).cloned())
            .expect("created issue exists");
        assert_eq!(
            created_issue.assignee_id, None,
            "Creating an issue without choosing an assignee must remain unassigned"
        );
        assert_eq!(
            created_issue.assignee_name, None,
            "Unassigned created issue must not default assignee_name to current user"
        );
        assert_eq!(
            created_issue.project_id, None,
            "Explicitly cleared project_id must stay None on submit even while browsing a Project nav view"
        );
        assert_eq!(
            created_issue.cycle_id, None,
            "Cycle must stay None when not explicitly selected outside ActiveCycle view"
        );

        // CreateProject must never silently inherit stale draft_channel_id from CreateIssue!
        store.issues.draft_channel_id.set(Some(ch_id));
        store
            .issues
            .draft_project_name
            .set("Standalone Project".into());
        store.issues.draft_project_desc.set(String::new());
        issues_api::submit_create_project(store);
        let created_proj = store
            .issues
            .projects
            .with_untracked(|ps| ps.first().cloned())
            .expect("created project exists");
        assert_eq!(created_proj.name, "Standalone Project");
        assert_eq!(
            created_proj.channel_id, None,
            "CreateProject must not leak stale draft_channel_id from CreateIssue"
        );
        store.issues.active_nav.set(IssuesNavSection::AllIssues);
        issues_api::add_subtask(store, created_id, "Measure cold boot".into());
        let sub_id = store
            .issues
            .issues
            .with_untracked(|l| {
                l.iter()
                    .find(|i| i.id == created_id)
                    .and_then(|i| i.subtasks.first().map(|s| s.id))
            })
            .expect("subtask created");
        issues_api::toggle_subtask(store, created_id, sub_id);
        issues_api::add_comment(store, created_id, "Benchmark looks clean".into());
        let after = store
            .issues
            .issues
            .with_untracked(|l| l.iter().find(|i| i.id == created_id).cloned())
            .expect("created issue");
        assert!(after.subtasks[0].done);
        assert_eq!(
            after.activities.last().map(|a| a.kind.as_str()),
            Some("comment")
        );
        assert_eq!(
            after.activities.last().map(|a| a.body.as_str()),
            Some("Benchmark looks clean")
        );

        // 3b. Delete subtask & verify Zero-Peek DM guard blocks DM conversion and /issue in DM
        issues_api::delete_subtask(store, created_id, sub_id);
        assert!(
            store.issues.issues.with_untracked(|l| l
                .iter()
                .find(|i| i.id == created_id)
                .unwrap()
                .subtasks
                .is_empty()),
            "delete_subtask must remove subtask cleanly"
        );
        if let Some(dm_id) = store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| c.is_direct()).map(|c| c.id))
        {
            let before_dm = store.issues.issues.with_untracked(Vec::len);
            issues_api::create_issue_from_slash_command(store, dm_id, "Secret DM text");
            assert_eq!(
                store.issues.issues.with_untracked(Vec::len),
                before_dm,
                "Zero-Peek: /issue in a DM must NEVER create a workspace issue"
            );
            issues_api::open_convert_message_to_issue(
                store,
                dm_id,
                Uuid::new_v4(),
                "Peer",
                "Private DM secret",
            );
            assert_eq!(
                store.issues.modal.get_untracked(),
                crate::issues_state::IssuesModal::None,
                "Zero-Peek: converting a DM message must be blocked"
            );
        }

        // 4. Batch status update
        issues_api::batch_update_issues(
            store,
            BatchUpdateIssuesRequest {
                issue_ids: vec![created_id, triage_id],
                status: Some(ISSUE_STATUS_DONE.into()),
                ..Default::default()
            },
        );
        assert!(
            store
                .issues
                .checked_ids
                .with_untracked(std::collections::HashSet::is_empty)
        );
        assert_eq!(
            store.issues.issues.with_untracked(|l| l
                .iter()
                .find(|i| i.id == created_id)
                .unwrap()
                .status
                .clone()),
            ISSUE_STATUS_DONE
        );

        // 4b. Inline OAR-xxx key extraction, /issue slash command, Project & Cycle creation, Beacon/Support escalation
        assert_eq!(
            extract_issue_keys_from_text(
                "Check OAR-142 and oar-155 (skip FOAR-99 & OAR-142)",
                "OAR"
            ),
            vec!["OAR-142".to_string(), "OAR-155".to_string()]
        );
        let before_slash = store.issues.issues.with_untracked(Vec::len);
        issues_api::create_issue_from_slash_command(store, ch_id, "Slash command issue");
        assert_eq!(
            store.issues.issues.with_untracked(Vec::len),
            before_slash + 1
        );

        let before_proj = store.issues.projects.with_untracked(Vec::len);
        store.issues.draft_project_name.set("Mobile v2".into());
        issues_api::submit_create_project(store);
        assert_eq!(
            store.issues.projects.with_untracked(Vec::len),
            before_proj + 1
        );
        let new_proj_id = store
            .issues
            .projects
            .with_untracked(|ps| ps.first().map(|p| p.id))
            .expect("created project id");
        issues_api::update_issue_fields(
            store,
            created_id,
            oarchat_protocol::UpdateIssueRequest {
                project_id: Some(Some(new_proj_id)),
                ..Default::default()
            },
            false,
        );
        assert_eq!(
            store.issues.issues.with_untracked(|l| l
                .iter()
                .find(|i| i.id == created_id)
                .and_then(|i| i.project_id)),
            Some(new_proj_id),
            "project_id optimistic update must persist"
        );

        let before_cyc = store.issues.cycles.with_untracked(Vec::len);
        store.issues.draft_cycle_name.set("Cycle 13".into());
        issues_api::submit_create_cycle(store);
        assert_eq!(store.issues.cycles.with_untracked(Vec::len), before_cyc + 1);
        // Accepting another triage issue should resolve the active cycle name ("Cycle 13"), not a hardcoded string.
        if let Some(next_tr) = store.issues.issues.with_untracked(|l| {
            l.iter()
                .find(|i| i.status == ISSUE_STATUS_TRIAGE)
                .map(|i| i.id)
        }) {
            issues_api::triage_decide(store, next_tr, "accept_cycle");
            assert_eq!(
                store.issues.issues.with_untracked(|l| l
                    .iter()
                    .find(|i| i.id == next_tr)
                    .and_then(|i| i.cycle_name.clone())),
                Some("Cycle 13".to_string())
            );
        }

        // Git Auto-State Webhooks create & revoke flow
        store
            .issues
            .git_webhook_name_draft
            .set("GitHub Main Repo".into());
        issues_api::create_git_webhook(store);
        assert!(
            store
                .issues
                .last_created_webhook_url
                .get_untracked()
                .as_deref()
                .is_some_and(|u| u.contains("/v1/issues/git-webhook/oarchat_git_")),
            "git webhook creation must produce copyable webhook URL"
        );
        let wh_id = store
            .issues
            .git_webhooks
            .with_untracked(|ws| ws.first().map(|w| w.id))
            .expect("created git webhook");
        issues_api::revoke_git_webhook(store, wh_id);
        assert!(store.issues.git_webhooks.with_untracked(Vec::is_empty));

        issues_api::open_escalate_from_beacon(
            store,
            "node-eu-1".into(),
            "prod-eu-01".into(),
            "High WAL latency".into(),
            "P99 > 850ms".into(),
        );
        assert_eq!(
            store.issues.draft_source_type.get_untracked().as_deref(),
            Some("beacon")
        );
        store.issues.close_modal();

        issues_api::open_escalate_from_support(
            store,
            Uuid::new_v4(),
            "Nordic Labs".into(),
            "Safari SSO blank".into(),
        );
        assert_eq!(
            store.issues.draft_source_type.get_untracked().as_deref(),
            Some("support")
        );
        store.issues.close_modal();

        // 5. Guest downgrade RBAC scrub redacts Beacon/Triage cards while keeping regular channel card
        let msg_beacon = Uuid::new_v4();
        let msg_channel = Uuid::new_v4();
        store.issue_cards.update(|m| {
            m.insert(
                msg_beacon,
                IssueCardDto {
                    redacted: false,
                    issue_id: Uuid::new_v4(),
                    issue_key: "OAR-991".into(),
                    title: "Prod DB CPU 95%".into(),
                    status: ISSUE_STATUS_TRIAGE.into(),
                    priority: ISSUE_PRIORITY_URGENT.into(),
                    assignee_id: None,
                    assignee_name: None,
                    channel_id: Some(ch_id),
                    channel_name: Some("ops".into()),
                    cycle_name: None,
                    pr_ref: None,
                    source_type: Some("beacon".into()),
                    subtask_done: 0,
                    subtask_total: 0,
                    updated_at: None,
                },
            );
            m.insert(
                msg_channel,
                IssueCardDto {
                    redacted: false,
                    issue_id: created_id,
                    issue_key: after.key.clone(),
                    title: after.title.clone(),
                    status: ISSUE_STATUS_DONE.into(),
                    priority: ISSUE_PRIORITY_URGENT.into(),
                    assignee_id: None,
                    assignee_name: None,
                    channel_id: Some(ch_id),
                    channel_name: Some("engineering".into()),
                    cycle_name: None,
                    pr_ref: None,
                    source_type: Some("chat".into()),
                    subtask_done: 1,
                    subtask_total: 1,
                    updated_at: None,
                },
            );
        });
        store.scrub_restricted_cards_for_guest_downgrade(ws_id);
        store.issue_cards.with_untracked(|m| {
            assert!(
                m.get(&msg_beacon).unwrap().redacted,
                "Beacon/triage issue card must be redacted on guest downgrade"
            );
            assert!(
                !m.get(&msg_channel).unwrap().redacted,
                "Regular channel issue card must remain visible to invited channel guest"
            );
        });
        assert!(
            store.issues.projects.with_untracked(Vec::is_empty),
            "Global projects must be cleared on guest downgrade"
        );
        assert!(
            store
                .issues
                .issues
                .with_untracked(|l| l.iter().all(|i| i.status != ISSUE_STATUS_TRIAGE
                    && i.source_type.as_deref() != Some("beacon"))),
            "Triage and Beacon issues must be stripped on guest downgrade"
        );

        view()
            .relative()
            .size_full()
            .child(issues_pane_view(store))
            .child(render_issues_overlays(store))
            .child(
                view()
                    .absolute()
                    .top_0()
                    .left_0()
                    .child(text("issues-lifecycle-rbac-ok")),
            )
    }

    #[test]
    fn issues_lifecycle_triage_batch_subtask_and_guest_rbac() {
        let mut cfg = EngineConfig::new(windowed_root::<IssuesLifecycleAndRbacFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start IssuesLifecycleAndRbacFixture");
        app.wait_for("issues-lifecycle-rbac-ok")
            .expect("issues lifecycle & guest RBAC assertions passed");
        app.wait_for("OAR-155")
            .expect("newly created issue rendered on Desktop list");
        app.wait_for("OAR-156")
            .expect("/issue slash command created issue rendered in Desktop list & inspector");
        app.wait_for("Rust")
            .expect("label chips rendered on Desktop rows");
    }

    #[component]
    fn IssuesMobileAndChannelPanelFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.viewport.set(oarchat_ui::ViewportProfile {
            width: 390.0,
            is_touch: true,
            reduce_motion: true,
            ..oarchat_ui::ViewportProfile::default()
        });
        let ch_id = store
            .channels
            .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id))
            .expect("channel");
        store.open_workspace_app(WorkspaceAppId::Issues);
        let first_id = store
            .issues
            .issues
            .with_untracked(|l| l.first().map(|i| i.id))
            .expect("first issue");
        store.issues.select_issue(first_id, false);
        view()
            .relative()
            .size_full()
            .child(issues_mobile_list_screen(store))
            .child(
                view()
                    .absolute()
                    .top_0()
                    .left_0()
                    .child(text("issues-mobile-render-ok")),
            )
            .child(
                view()
                    .w(px(390.0))
                    .h(px(200.0))
                    .child(issues_mobile_detail_screen(store)),
            )
            .child(
                view()
                    .w(px(390.0))
                    .h(px(200.0))
                    .child(issues_mobile_channel_screen(store, ch_id)),
            )
            .child(
                view()
                    .w(px(364.0))
                    .h(px(200.0))
                    .child(channel_issues_panel(store)),
            )
    }

    #[test]
    fn issues_mobile_and_channel_panel_render_cleanly() {
        let mut cfg = EngineConfig::new(windowed_root::<IssuesMobileAndChannelPanelFixture>());
        cfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut app = Headless::start(cfg).expect("start IssuesMobileAndChannelPanelFixture");
        app.wait_for("issues-mobile-render-ok")
            .expect("mobile & channel panel render verified");
        app.wait_for("OAR-151")
            .expect("triage item rendered on Mobile Issues list");
    }

    #[component]
    fn IssuesAnchoredMenusFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("chat_light"));
        store.open_workspace_app(WorkspaceAppId::Issues);
        view()
            .relative()
            .size_full()
            .child(issues_pane_view(store))
            .child(render_issues_overlays(store))
    }

    #[test]
    fn issues_create_dialog_and_header_anchored_menus_stay_zero_flash() {
        let mut cfg = EngineConfig::new(windowed_root::<IssuesAnchoredMenusFixture>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start IssuesAnchoredMenusFixture");
        app.wait_for("id:issues-new-btn")
            .expect("header new issue button rendered");

        // 1. Open Create Issue rich dialog and click Status pill -> anchored context menu opens
        //    with ZERO trigger shrink / sibling shift (regression for phantom flex-gap jitter).
        app.press("id:issues-new-btn").expect("open create modal");
        app.wait_for("id:issues-create-dialog")
            .expect("create rich dialog mounted");
        let trigger_before = app
            .screen()
            .layout("id:issues-draft-status")
            .expect("query status trigger")
            .expect("status trigger laid out")
            .bounds;
        let sibling_before = app
            .screen()
            .layout("id:issues-draft-priority")
            .expect("query priority sibling")
            .expect("priority sibling laid out")
            .bounds;

        app.press("id:issues-draft-status")
            .expect("open anchored status menu");
        app.wait_for("id:issues-status-menu")
            .expect("official oarchat_context_menu_card mounted");
        let trigger_after = app
            .screen()
            .layout("id:issues-draft-status")
            .expect("query status trigger after open")
            .expect("status trigger still laid out")
            .bounds;
        let sibling_after = app
            .screen()
            .layout("id:issues-draft-priority")
            .expect("query priority sibling after open")
            .expect("priority sibling still laid out")
            .bounds;
        assert!(
            (trigger_after.size.width.0 - trigger_before.size.width.0).abs() < 0.01
                && (trigger_after.size.height.0 - trigger_before.size.height.0).abs() < 0.01
                && (trigger_after.origin.x.0 - trigger_before.origin.x.0).abs() < 0.01,
            "opening anchored menu MUST NOT shrink or shift trigger pill (before={trigger_before:?}, after={trigger_after:?})"
        );
        assert!(
            (sibling_after.origin.x.0 - sibling_before.origin.x.0).abs() < 0.01,
            "opening anchored menu MUST NOT shift neighbor pill (before={}, after={})",
            sibling_before.origin.x.0,
            sibling_after.origin.x.0
        );
        let menu_box = app
            .screen()
            .layout("id:issues-status-menu")
            .expect("query status menu")
            .expect("status menu laid out")
            .bounds;
        assert!(
            (menu_box.origin.x.0 - trigger_before.origin.x.0).abs() < 32.0,
            "status menu must anchor horizontally to trigger pill (menu_x={}, trigger_x={})",
            menu_box.origin.x.0,
            trigger_before.origin.x.0
        );
        assert!(
            menu_box.origin.y.0 >= trigger_before.origin.y.0,
            "status menu must anchor below trigger pill (menu_y={}, trigger_y={})",
            menu_box.origin.y.0,
            trigger_before.origin.y.0
        );

        // Selecting an item closes the menu while keeping the create dialog mounted
        app.press("id:issues-pop-st-in_progress")
            .expect("select in_progress status");
        app.wait_for("id:issues-create-dialog")
            .expect("create dialog remains mounted without dismissal");
        assert!(
            app.screen()
                .layout("id:issues-status-menu")
                .expect("query closed status menu")
                .is_none(),
            "status menu must close after selection"
        );

        // 2. Close modal, open Header Display anchored menu, verify Display button width never shrinks
        app.press("id:issues-create-cancel")
            .expect("close create modal");
        let disp_before = app
            .screen()
            .layout("id:issues-display-btn")
            .expect("query display btn")
            .expect("display btn laid out")
            .bounds;
        app.press("id:issues-display-btn")
            .expect("open display anchored menu");
        app.wait_for("id:issues-display-menu")
            .expect("display context menu mounted");
        let disp_after = app
            .screen()
            .layout("id:issues-display-btn")
            .expect("query display btn after open")
            .expect("display btn still laid out")
            .bounds;
        assert!(
            (disp_after.size.width.0 - disp_before.size.width.0).abs() < 0.01,
            "header Display button MUST NOT shrink when menu opens (before={}, after={})",
            disp_before.size.width.0,
            disp_after.size.width.0
        );
    }

    #[test]
    fn issues_kanban_mobile_strips_and_landscape_ws_sheet_stay_within_viewport_bounds() {
        // 1. Desktop Kanban horizontal scroll container stays strictly bounded inside viewport width
        #[component]
        fn DesktopKanbanScrollProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1120.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(700.0);
            store.issues.active_nav.set(IssuesNavSection::ActiveCycle);
            store
                .issues
                .view_mode
                .set(crate::issues_state::IssuesViewMode::Board);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopKanbanScrollProbe>());
        dcfg.viewport = Size::new(Points(1120.0), Points(700.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopKanbanScrollProbe");
        dapp.wait_for("id:issues-kanban-scroll")
            .expect("kanban horizontal scroll container mounted");
        dapp.wait_for("id:issues-cycle-summary-toggle")
            .expect("active cycle burn-up toggle mounted in unified ribbon");
        let kbounds_collapsed = dapp
            .screen()
            .layout("id:issues-kanban-scroll")
            .expect("query kanban scroll layout in default collapsed state")
            .expect("kanban scroll laid out")
            .bounds;
        assert!(
            kbounds_collapsed.size.width.0 <= 1120.5
                && kbounds_collapsed.size.width.0 >= 400.0
                && kbounds_collapsed.size.height.0 >= 540.0,
            "default collapsed Active Cycle Kanban must maximize vertical height (got {:?})",
            kbounds_collapsed
        );
        // Expanding the unified Burn-up Insights panel mounts the SVG curve cleanly; collapsing reclaims >100px
        dapp.press("id:issues-cycle-summary-toggle")
            .expect("expand unified active cycle burn-up panel");
        dapp.wait_for("id:issues-cycle-insights")
            .expect("unified cycle insights card mounted");
        dapp.wait_for("id:issues-cycle-burnup-svg")
            .expect("vector SVG burn-up chart mounted");
        let kbounds_expanded = dapp
            .screen()
            .layout("id:issues-kanban-scroll")
            .expect("query kanban scroll layout while expanded")
            .expect("kanban scroll laid out while expanded")
            .bounds;
        assert!(
            kbounds_collapsed.size.height.0 > kbounds_expanded.size.height.0 + 100.0,
            "collapsing Active Cycle burn-up panel must reclaim >100pt vertical height (collapsed={}, expanded={})",
            kbounds_collapsed.size.height.0,
            kbounds_expanded.size.height.0
        );
        dapp.press("id:issues-cycle-summary-toggle")
            .expect("collapse burn-up panel back to full-height Kanban");

        // Expand empty Backlog rail (`36px` -> `264px`) then verify REAL horizontal scrolling moves `done` left
        let backlog_rail_b = dapp
            .screen()
            .layout("id:issues-board-col-backlog")
            .expect("query collapsed backlog rail")
            .expect("backlog rail laid out")
            .bounds;
        if backlog_rail_b.size.width.0 <= 44.0 {
            dapp.press("id:issues-board-col-backlog")
                .expect("expand empty backlog rail");
        }
        let done_x_before = dapp
            .screen()
            .layout("id:issues-board-col-done")
            .expect("query done column before horizontal scroll")
            .expect("done column laid out")
            .bounds
            .origin
            .x
            .0;
        dapp.scroll("id:issues-kanban-scroll", Points(320.0))
            .expect("dispatch horizontal scroll on kanban board");
        let done_x_after = dapp
            .screen()
            .layout("id:issues-board-col-done")
            .expect("query done column after horizontal scroll")
            .expect("done column still laid out")
            .bounds
            .origin
            .x
            .0;
        assert!(
            done_x_after < done_x_before - 150.0,
            "Kanban horizontal scroll must actually move column 5 left into viewport (before={done_x_before}, after={done_x_after})"
        );

        // 2. Mobile Issues horizontal tabs & detail property pills actually scroll horizontally on 320px narrow phone
        #[component]
        fn MobileScrollProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(640.0);
            if let Some(first_id) = store
                .issues
                .issues
                .with_untracked(|l| l.first().map(|i| i.id))
            {
                store.issues.select_issue(first_id, false);
            }
            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(issues_mobile_list_screen(store)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(issues_mobile_detail_screen(store)),
                )
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileScrollProbe>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileScrollProbe");
        mapp.wait_for("id:issues-m-tabs-scroll")
            .expect("mobile issues tab strip scroll mounted");
        mapp.wait_for("id:issues-m-props-card")
            .expect("mobile issues detail zero-clipping property card mounted");
        let props_card_b = mapp
            .screen()
            .layout("id:issues-m-props-card")
            .expect("query mobile props card")
            .expect("mobile props card laid out")
            .bounds;
        assert!(
            props_card_b.origin.x.0 + props_card_b.size.width.0 <= 320.5,
            "mobile detail property card must fit strictly inside 320px viewport (got {:?})",
            props_card_b
        );
        let proj_tab_b = mapp
            .screen()
            .layout("id:issues-m-tab-projects")
            .expect("query mobile projects tab")
            .expect("mobile projects tab laid out")
            .bounds;
        if proj_tab_b.origin.x.0 + proj_tab_b.size.width.0 > 320.5 {
            mapp.scroll("id:issues-m-tabs-scroll", Points(140.0))
                .expect("dispatch horizontal scroll on mobile issues tabs");
            let proj_tab_x_after = mapp
                .screen()
                .layout("id:issues-m-tab-projects")
                .expect("query mobile projects tab after horizontal scroll")
                .expect("mobile projects tab still laid out")
                .bounds
                .origin
                .x
                .0;
            assert!(
                proj_tab_x_after < proj_tab_b.origin.x.0 - 10.0,
                "overflowing mobile 5-tab strip must scroll horizontally on 320px viewport (before={}, after={proj_tab_x_after})",
                proj_tab_b.origin.x.0
            );
        } else {
            assert!(
                proj_tab_b.origin.x.0 >= 0.0
                    && proj_tab_b.origin.x.0 + proj_tab_b.size.width.0 <= 320.5,
                "compact mobile 5-tab strip fits all 5 tabs inside 320px without clipping (bounds={:?})",
                proj_tab_b
            );
        }

        // 3. Mobile Workspace Switcher Sheet fits cleanly on 667x375 phone landscape
        #[component]
        fn LandscapeWsSheetProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 667.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(375.0);
            store.workspace_menu_open.set(true);
            view().relative().size_full().child(
                crate::workspace_chrome::mobile_workspace_switcher_sheet(store),
            )
        }

        let mut lcfg = EngineConfig::new(windowed_root::<LandscapeWsSheetProbe>());
        lcfg.viewport = Size::new(Points(667.0), Points(375.0));
        let mut lapp = Headless::start(lcfg).expect("start LandscapeWsSheetProbe");
        lapp.wait_for("id:mobile-ws-switcher-sheet")
            .expect("landscape mobile workspace switcher sheet mounted");
        let sbounds = lapp
            .screen()
            .layout("id:mobile-ws-switcher-sheet")
            .expect("query landscape ws sheet layout")
            .expect("landscape ws sheet laid out")
            .bounds;
        assert!(
            sbounds.size.height.0 <= 375.0 * 0.89 && sbounds.size.height.0 > 120.0,
            "mobile workspace sheet must stay bounded inside 667x375 landscape viewport (got {:?})",
            sbounds
        );
    }

    #[test]
    fn triage_five_tier_adaptive_layout_and_compact_source_badge() {
        // Tier 1: 1440px Desktop -> Strictly 3-Column (Sidebar + Queue + Spacious Detail with Inline Properties Bar),
        // ZERO 4th docked column, ZERO Git branch card prior to acceptance, single-line Decision Bar, compact source_badge.
        #[component]
        fn TriageTier1Probe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1440.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut cfg1 = EngineConfig::new(windowed_root::<TriageTier1Probe>());
        cfg1.viewport = Size::new(Points(1152.0), Points(860.0));
        let mut app1 = Headless::start(cfg1).expect("start TriageTier1Probe");
        app1.wait_for("id:issues-triage-props-flow")
            .expect("Tier 1 desktop must mount always-visible Inline Triage Properties Bar");
        app1.wait_for("id:issues-triage-submitted-meta")
            .expect("Tier 1 desktop must show deduplicated submitter + arrived time in header");
        app1.wait_for("id:issues-triage-dup-banner")
            .expect("OAR-151 must detect OAR-142 duplicate similarity banner");
        assert!(
            app1.screen()
                .layout("id:issues-triage-props-docked")
                .expect("query docked props column")
                .is_none(),
            "Tier 1 wide desktop must NEVER mount a cramped 4th docked property column"
        );
        assert!(
            app1.screen()
                .layout("id:issues-triage-props-toggle")
                .expect("query obsolete props sheet toggle")
                .is_none(),
            "Decision Bar must NOT render obsolete Properties sheet toggle"
        );
        assert!(
            app1.screen()
                .layout("id:issues-git-branch-card")
                .expect("query git branch card in triage")
                .is_none(),
            "Unaccepted Triage detail must NOT mount premature Git Branch card"
        );
        let detail_b1 = app1
            .screen()
            .layout("id:issues-triage-detail-pane")
            .expect("query detail pane")
            .expect("detail pane laid out")
            .bounds;
        assert!(
            detail_b1.size.width.0 >= 840.0,
            "Removing the 4th column must give Tier 1 detail pane spacious width >= 840pt (got {})",
            detail_b1.size.width.0
        );
        let flow_b1 = app1
            .screen()
            .layout("id:issues-triage-props-flow")
            .expect("query inline props flow")
            .expect("inline props flow laid out")
            .bounds;
        let flow_left_gap = flow_b1.origin.x.0 - detail_b1.origin.x.0;
        let flow_right_gap = (detail_b1.origin.x.0 + detail_b1.size.width.0)
            - (flow_b1.origin.x.0 + flow_b1.size.width.0);
        assert!(
            flow_b1.size.width.0 <= 720.5
                && flow_left_gap >= 40.0
                && (flow_left_gap - flow_right_gap).abs() <= 2.0,
            "Tier 1 720pt editorial canvas must center horizontally inside 868pt detail pane (flow={flow_b1:?}, detail={detail_b1:?}, left={flow_left_gap}, right={flow_right_gap})"
        );
        // Verify ALL 6 inline property chips open anchored popovers inside viewport AND toggle closed on second click
        for (chip_id, menu_id) in [
            ("id:issues-triage-inline-prio", "id:issues-pop-pr-urgent"),
            ("id:issues-triage-inline-assign", "id:issues-assignee-menu"),
            ("id:issues-triage-inline-cycle", "id:issues-cycle-menu"),
            ("id:issues-triage-inline-project", "id:issues-project-menu"),
            ("id:issues-triage-inline-channel", "id:issues-channel-menu"),
            ("id:issues-triage-inline-labels", "id:issues-labels-menu"),
        ] {
            let chip_b = app1
                .screen()
                .layout(chip_id)
                .expect("query inline chip")
                .expect("inline chip laid out")
                .bounds;
            app1.press(chip_id).expect("open inline popover");
            app1.wait_for(menu_id).expect("inline popover mounted");
            let menu_b = app1
                .screen()
                .layout(menu_id)
                .expect("query inline menu")
                .expect("inline menu laid out")
                .bounds;
            assert!(
                menu_b.origin.y.0 >= chip_b.origin.y.0
                    && menu_b.origin.x.0 >= 0.0
                    && menu_b.origin.x.0 + menu_b.size.width.0 <= 1152.5,
                "popover {menu_id} must anchor cleanly below {chip_id} inside 1152px island (menu={menu_b:?}, chip={chip_b:?})"
            );
            app1.press(chip_id)
                .expect("toggle inline popover closed on second click");
            assert!(
                app1.screen()
                    .layout(menu_id)
                    .expect("query toggled-closed menu")
                    .is_none(),
                "clicking active inline chip {chip_id} a second time must toggle {menu_id} closed"
            );
        }
        app1.wait_for("id:issues-triage-source-seg")
            .expect("Tier 1 mounts full-fit 4-cell segmented source rail");
        app1.press("id:issues-triage-filter-btn")
            .expect("open independent desktop triage filter popover");
        app1.wait_for("id:issues-triage-filters-menu")
            .expect("triage filters popover mounted");
        app1.press("id:issues-triage-filter-btn")
            .expect("close triage filters popover");
        let accept_b = app1
            .screen()
            .layout("id:issues-triage-accept")
            .expect("query accept")
            .expect("accept laid out")
            .bounds;
        let decline_b = app1
            .screen()
            .layout("id:issues-triage-decline")
            .expect("query decline")
            .expect("decline laid out")
            .bounds;
        assert!(
            (decline_b.origin.y.0 - accept_b.origin.y.0).abs() < 12.0,
            "Tier 1 Decision Bar buttons must stay on one crisp horizontal row (accept_y={}, decline_y={})",
            accept_b.origin.y.0,
            decline_b.origin.y.0
        );
        let badge_b = app1
            .screen()
            .layout("id:issues-triage-detail-source-badge")
            .expect("query source badge")
            .expect("source badge laid out")
            .bounds;
        assert!(
            badge_b.size.width.0 <= 225.0 && badge_b.size.width.0 >= 40.0,
            "source_badge must stay compact inline pill and NEVER stretch 100% width (got width={})",
            badge_b.size.width.0
        );

        // Tier 2 (1120px Compact Laptop Desktop): Keeps persistent 3-column layout (208pt Sidebar +
        // 248pt Queue + 600pt Editorial Detail with Inline Properties Bar + full expanded Decision Bar).
        // Below 1080pt (e.g. 1020px narrow window), auto-tucks low-frequency Nav Sidebar into drawer.
        #[component]
        fn TriageTier2MediumProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1020.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(840.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            assert!(
                store.issues_triage_sidebar_uses_drawer_untracked(),
                "1020px narrow Triage (< 1080pt) must auto-tuck nav sidebar into slide-over drawer"
            );
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1120.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            assert!(
                !store.issues_triage_sidebar_uses_drawer_untracked(),
                "1120px desktop Triage (>= 1080pt) must keep nav sidebar docked by default"
            );
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut cfg2m = EngineConfig::new(windowed_root::<TriageTier2MediumProbe>());
        cfg2m.viewport = Size::new(Points(848.0), Points(840.0));
        let mut app2m = Headless::start(cfg2m).expect("start TriageTier2MediumProbe");
        app2m
            .wait_for("id:issues-triage-props-flow")
            .expect("Tier 2 1120px mounts Inline Triage Properties Bar in 3-column desktop mode");
        app2m
            .wait_for("id:issues-triage-decline")
            .expect("Tier 2 1120px keeps full expanded Decision Bar actions");
        assert!(
            app2m
                .screen()
                .layout("id:issues-triage-props-docked")
                .expect("query tier 2 docked props")
                .is_none(),
            "Tier 2 1120px must NEVER mount a 4th docked property column"
        );

        // Tier 3: 840px Half-Screen / Pad Portrait -> 2-pane + Inline Properties Bar + Condensed More Menu
        #[component]
        fn TriageTier3Probe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 840.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(1180.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut cfg3 = EngineConfig::new(windowed_root::<TriageTier3Probe>());
        cfg3.viewport = Size::new(Points(776.0), Points(1180.0));
        let mut app3 = Headless::start(cfg3).expect("start TriageTier3Probe");
        app3.wait_for("id:issues-triage-queue-pane")
            .expect("Tier 3 keeps queue visible");
        app3.wait_for("id:issues-triage-detail-pane")
            .expect("Tier 3 keeps detail visible beside queue");
        app3.wait_for("id:issues-triage-props-flow")
            .expect("Tier 3 mounts inline property flow inside detail canvas");
        app3.wait_for("id:issues-triage-more-actions")
            .expect("Tier 3 condenses secondary actions into More menu");
        assert!(
            app3.screen()
                .layout("id:issues-triage-props-docked")
                .expect("query docked props")
                .is_none(),
            "Tier 3 840px must NOT squeeze detail with docked column"
        );
        assert!(
            app3.screen()
                .layout("id:issues-triage-props-toggle")
                .expect("query removed props toggle")
                .is_none(),
            "Tier 3 840px must NOT show redundant Properties toggle button"
        );
        // Verify `More` -> `Merge Duplicate` stays anchored under `issues-triage-more-actions`
        let more_b = app3
            .screen()
            .layout("id:issues-triage-more-actions")
            .expect("query more actions btn")
            .expect("more actions laid out")
            .bounds;
        app3.press("id:issues-triage-more-actions")
            .expect("open More triage actions menu on Tier 3");
        app3.wait_for("id:issues-triage-more-merge")
            .expect("More menu shows Merge Duplicate");
        app3.press("id:issues-triage-more-merge")
            .expect("open anchored Merge popover from More menu");
        app3.wait_for("id:issues-triage-merge-menu")
            .expect("Merge search popover mounted");
        let merge_b = app3
            .screen()
            .layout("id:issues-triage-merge-menu")
            .expect("query merge menu")
            .expect("merge menu laid out")
            .bounds;
        assert!(
            merge_b.origin.y.0 >= more_b.origin.y.0,
            "Merge popover opened via More must anchor below More button (merge_y={}, more_y={})",
            merge_b.origin.y.0,
            more_b.origin.y.0
        );

        // Tier 4: 620px Ultra-narrow Desktop / Split View -> Single-pane Queue <-> Full-width Detail
        #[component]
        fn TriageTier4Probe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 620.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(840.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut cfg4 = EngineConfig::new(windowed_root::<TriageTier4Probe>());
        cfg4.viewport = Size::new(Points(556.0), Points(840.0));
        let mut app4 = Headless::start(cfg4).expect("start TriageTier4Probe");
        app4.wait_for("id:issues-triage-queue-pane")
            .expect("Tier 4 opens in full-width Queue mode");
        app4.wait_for("id:issues-filter-toolbar")
            .expect("Tier 4 Queue mode shows filter toolbar");
        assert!(
            app4.screen()
                .layout("id:issues-triage-detail-pane")
                .expect("query tier 4 detail")
                .is_none(),
            "Tier 4 Queue mode must NOT squeeze detail beside queue"
        );
        app4.press("id:issues-triage-item-OAR-151")
            .expect("tap triage item in Tier 4 narrow queue");
        app4.wait_for("id:issues-triage-detail-pane")
            .expect("Tier 4 switches to full-width Detail pane on item click");
        app4.wait_for("id:issues-triage-back-queue")
            .expect("Tier 4 Detail shows Back to Queue button");
        assert!(
            app4.screen()
                .layout("id:issues-filter-toolbar")
                .expect("query hidden filter toolbar")
                .is_none(),
            "Tier 4 Detail mode must auto-hide filter toolbar for maximum reading space"
        );
        app4.press("id:issues-triage-back-queue")
            .expect("return to full-width Queue in Tier 4");
        app4.wait_for("id:issues-triage-queue-pane")
            .expect("Tier 4 returns to Queue pane");
        app4.wait_for("id:issues-filter-toolbar")
            .expect("Tier 4 restores filter toolbar in Queue mode");

        // Tier 4 Extreme Minimum: 520px desktop window in English (island = 456px) -> single-line Decision Bar & zero overflow
        #[component]
        fn TriageMin520EnglishProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 520.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(740.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            store.issues.triage_narrow_detail_open.set(true);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut cfg520 = EngineConfig::new(windowed_root::<TriageMin520EnglishProbe>());
        cfg520.viewport = Size::new(Points(456.0), Points(740.0));
        let mut app520 = Headless::start(cfg520).expect("start TriageMin520EnglishProbe");
        app520
            .wait_for("id:issues-triage-decision-bar")
            .expect("520px English detail mounts decision bar");
        let acc520 = app520
            .screen()
            .layout("id:issues-triage-accept")
            .expect("query 520 accept")
            .expect("520 accept laid out")
            .bounds;
        let step520 = app520
            .screen()
            .layout("id:issues-triage-stepper")
            .expect("query 520 stepper")
            .expect("520 stepper laid out")
            .bounds;
        let more520 = app520
            .screen()
            .layout("id:issues-triage-more-actions")
            .expect("query 520 more")
            .expect("520 more laid out")
            .bounds;
        assert!(
            (step520.origin.y.0 - acc520.origin.y.0).abs() < 12.0
                && more520.origin.x.0 + more520.size.width.0 <= step520.origin.x.0 + 0.5
                && step520.origin.x.0 + step520.size.width.0 <= 456.5,
            "520px English Decision Bar must stay strictly single-line without button collision within 456px island (accept={:?}, more={:?}, stepper={:?})",
            acc520,
            more520,
            step520
        );
    }

    #[test]
    fn triage_decisions_merge_snooze_archive_and_undo_flow() {
        #[component]
        fn TriageFlowProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.issues.active_nav.set(IssuesNavSection::Triage);
            issues_api::hydrate_issues(store, false);

            let initial_active = store.issues.triage_count();
            assert!(
                initial_active >= 3,
                "fixture must seed Beacon, Support, and Chat triage items (got {initial_active})"
            );

            // Source filter check
            store
                .issues
                .triage_source_filter
                .set(TriageSourceFilter::Beacon);
            let beacon_only = filter_issues_for_desktop(store);
            assert_eq!(beacon_only.len(), 1);
            assert_eq!(beacon_only[0].key, "OAR-151");
            store
                .issues
                .triage_source_filter
                .set(TriageSourceFilter::All);

            let first_id = beacon_only[0].id;

            // 1. Snooze excludes from active triage count & increments snoozed count; Undo restores it
            let until = Utc::now() + chrono::Duration::hours(2);
            issues_api::triage_decide_ext(store, first_id, "snooze", None, None, Some(until), None);
            assert_eq!(store.issues.triage_count(), initial_active - 1);
            assert_eq!(store.issues.snoozed_triage_count(), 1);
            issues_api::undo_last_triage(store);
            assert_eq!(store.issues.triage_count(), initial_active);
            assert_eq!(store.issues.snoozed_triage_count(), 0);

            // 2. Duplicate similarity detection & 1-click Merge + Undo
            let iss151 = store
                .issues
                .issues
                .with_untracked(|l| l.iter().find(|i| i.id == first_id).cloned())
                .expect("OAR-151 present");
            let (dup_id, dup_key, _) =
                find_similar_issue_for_triage(store, &iss151).expect("OAR-151 must match OAR-142");
            assert_eq!(dup_key, "OAR-142");
            issues_api::triage_decide_ext(
                store,
                first_id,
                "merge_duplicate",
                None,
                Some((dup_id, dup_key)),
                None,
                None,
            );
            assert_eq!(store.issues.triage_count(), initial_active - 1);
            assert_eq!(store.issues.triage_stats.get_untracked().merged, 1);
            let merged_target_has_note = store.issues.issues.with_untracked(|l| {
                l.iter()
                    .find(|i| i.id == dup_id)
                    .is_some_and(|t| t.activities.iter().any(|a| a.body.contains("OAR-151")))
            });
            assert!(
                merged_target_has_note,
                "merging duplicate must record source key activity on target issue"
            );
            issues_api::undo_last_triage(store);
            assert_eq!(store.issues.triage_count(), initial_active);
            assert_eq!(store.issues.triage_stats.get_untracked().merged, 0);

            // 3. Decline & Archive preserves issue as canceled (non-destructive) and Undo restores
            issues_api::triage_decide(store, first_id, "cancel");
            assert_eq!(store.issues.triage_count(), initial_active - 1);
            let archived_status = store.issues.issues.with_untracked(|l| {
                l.iter()
                    .find(|i| i.id == first_id)
                    .map(|i| i.status.clone())
            });
            assert_eq!(archived_status.as_deref(), Some(ISSUE_STATUS_CANCELED));
            issues_api::undo_last_triage(store);
            assert_eq!(store.issues.triage_count(), initial_active);

            // 4. Accept into In Progress assigns active cycle and sets in_progress
            issues_api::triage_decide(store, first_id, "accept_progress");
            let after_prog = store
                .issues
                .issues
                .with_untracked(|l| l.iter().find(|i| i.id == first_id).cloned())
                .expect("issue still present");
            assert_eq!(after_prog.status, ISSUE_STATUS_IN_PROGRESS);
            assert!(after_prog.cycle_id.is_some());

            // 5. Transient overlay dismissal cleans inline edit state
            store.issues.triage_editing_title.set(true);
            store.issues.triage_editing_desc.set(true);
            store.dismiss_workspace_app_transient_overlays(false);
            assert!(!store.issues.triage_editing_title.get_untracked());
            assert!(!store.issues.triage_editing_desc.get_untracked());

            // 6. Snoozed items remain reachable via triage_show_snoozed and wake_snoozed_triage even after undo stack cleared
            issues_api::undo_last_triage(store); // back to triage
            let until2 = Utc::now() + chrono::Duration::hours(4);
            issues_api::triage_decide_ext(
                store,
                first_id,
                "snooze",
                None,
                None,
                Some(until2),
                None,
            );
            store.issues.triage_undo_stack.set(Vec::new());
            store.issues.triage_show_snoozed.set(true);
            let snoozed_list = filter_issues_for_desktop(store);
            assert_eq!(snoozed_list.len(), 1);
            assert_eq!(snoozed_list[0].id, first_id);
            issues_api::wake_snoozed_triage(store, first_id);
            assert!(!store.issues.triage_show_snoozed.get_untracked());
            assert_eq!(store.issues.snoozed_triage_count(), 0);
            assert_eq!(store.issues.triage_count(), initial_active);

            // 7. Switching triage item clears in-progress triage note draft
            store.issues.triage_comment_draft.set("draft note".into());
            store.issues.select_triage_issue(first_id, false);
            assert!(store.issues.triage_comment_draft.get_untracked().is_empty());

            // 8. Re-accept so floating Undo bar mounts for interactive Headless Undo verification
            issues_api::triage_decide(store, first_id, "accept_progress");

            view()
                .test_id("triage-flow-ok")
                .size_full()
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<TriageFlowProbe>());
        cfg.viewport = Size::new(Points(1152.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start TriageFlowProbe");
        app.wait_for("id:triage-flow-ok")
            .expect("all triage decision/undo assertions succeeded");
        // Verify floating Undo pill mounted after `accept_progress` and clicking Undo restores OAR-151
        app.wait_for("id:issues-triage-undo-btn")
            .expect("floating undo button mounted after triage decision");
        app.press("id:issues-triage-undo-btn")
            .expect("press floating undo button");
        app.wait_for("id:issues-triage-item-OAR-151")
            .expect("OAR-151 restored back into active triage queue via Undo");
    }

    #[test]
    fn mobile_triage_source_filters_and_thumb_decision_dock() {
        #[component]
        fn MobileTriageProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);
            store
                .issues
                .mobile_tab
                .set(crate::issues_state::MobileIssuesTab::Triage);
            if let Some(first_triage) = store.issues.issues.with_untracked(|l| {
                l.iter()
                    .find(|i| i.status == ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
            }) {
                store.issues.select_issue(first_triage, false);
            }
            view()
                .size_full()
                .flex_col()
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(issues_mobile_list_screen(store)),
                )
                .child(
                    view()
                        .flex_1()
                        .min_h(px(0.0))
                        .child(issues_mobile_detail_screen(store)),
                )
                .child(dialogs::render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileTriageProbe>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileTriageProbe");
        mapp.wait_for("id:issues-m-triage-filter-strip")
            .expect("mobile triage 4-cell segmented source strip mounted");
        let strip_b = mapp
            .screen()
            .layout("id:issues-m-triage-filter-strip")
            .expect("query mobile source strip")
            .expect("mobile source strip laid out")
            .bounds;
        let chat_tab_b = mapp
            .screen()
            .layout("id:issues-m-triage-src-chat")
            .expect("query rightmost mobile source tab")
            .expect("rightmost mobile source tab laid out")
            .bounds;
        assert!(
            chat_tab_b.origin.x.0 + chat_tab_b.size.width.0
                <= strip_b.origin.x.0 + strip_b.size.width.0 + 0.5,
            "rightmost mobile source tab must stay strictly inside segmented track (tab={:?}, strip={:?})",
            chat_tab_b,
            strip_b
        );
        mapp.wait_for("id:issues-m-triage-filter-btn")
            .expect("mobile triage filter button mounted");
        mapp.wait_for("id:issues-m-triage-focus-btn")
            .expect("mobile triage Quick Review focus CTA mounted");
        mapp.wait_for("id:issues-m-props-card")
            .expect("mobile triage detail compact wrapping chip strip mounted");
        mapp.wait_for("id:issues-m-source-card")
            .expect("mobile triage detail source card mounted");
        let m_props_b = mapp
            .screen()
            .layout("id:issues-m-props-card")
            .expect("query mobile compact props card")
            .expect("mobile compact props card laid out")
            .bounds;
        let m_src_b = mapp
            .screen()
            .layout("id:issues-m-source-card")
            .expect("query mobile source card")
            .expect("mobile source card laid out")
            .bounds;
        assert!(
            m_props_b.origin.y.0 <= m_src_b.origin.y.0,
            "mobile triage compact inline chips must sit above source card so source stays above the fold (props={:?}, source={:?})",
            m_props_b,
            m_src_b
        );
        assert!(
            mapp.screen()
                .layout("id:issues-git-branch-card")
                .expect("query git branch card in mobile triage")
                .is_none(),
            "Mobile Triage detail must NOT mount premature Git Branch card before acceptance"
        );
        mapp.wait_for("id:issues-m-triage-stepper")
            .expect("mobile triage detail 1/N stepper mounted");
        mapp.wait_for("id:issues-m-triage-dup-banner")
            .expect("mobile triage detail duplicate similarity banner mounted");
        mapp.wait_for("id:issues-m-triage-dock")
            .expect("mobile triage thumb-zone Bottom Decision Dock mounted");

        // Open Mobile Triage Filter Bottom Sheet
        mapp.press("id:issues-m-triage-filter-btn")
            .expect("open mobile triage filters bottom sheet");
        mapp.wait_for("id:issues-mobile-triage-filters-sheet")
            .expect("mobile triage filters bottom sheet mounted");
        mapp.press("id:issues-sheet-triage-filters-close")
            .expect("close mobile triage filters bottom sheet");

        let dock_b = mapp
            .screen()
            .layout("id:issues-m-triage-dock")
            .expect("query mobile triage dock")
            .expect("mobile triage dock laid out")
            .bounds;
        assert!(
            dock_b.size.width.0 <= 390.5 && dock_b.size.height.0 >= 44.0,
            "mobile triage Bottom Decision Dock must fit 390px viewport with >=44pt touch height (got {:?})",
            dock_b
        );

        // Open Mobile Triage Actions Bottom Sheet from the dock's `...` button
        mapp.press("id:issues-m-dock-more")
            .expect("open mobile triage actions bottom sheet");
        mapp.wait_for("id:issues-mobile-triage-actions-sheet")
            .expect("mobile triage actions bottom sheet mounted");

        // 320px iPhone SE in English: Bottom Decision Dock stays single-line with zero horizontal clipping
        #[component]
        fn MobileTriage320EnProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(568.0);
            issues_api::hydrate_issues(store, false);
            if let Some(first_triage) = store.issues.issues.with_untracked(|l| {
                l.iter()
                    .find(|i| i.status == ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
            }) {
                store.issues.select_issue(first_triage, false);
            }
            view()
                .size_full()
                .flex_col()
                .child(issues_mobile_detail_screen(store))
        }

        let mut se_cfg = EngineConfig::new(windowed_root::<MobileTriage320EnProbe>());
        se_cfg.viewport = Size::new(Points(320.0), Points(568.0));
        let mut se_app = Headless::start(se_cfg).expect("start MobileTriage320EnProbe");
        se_app
            .wait_for("id:issues-m-triage-dock")
            .expect("320px English mobile triage dock mounted");
        se_app
            .wait_for("id:issues-m-props-card")
            .expect("320px English mobile detail zero-clipping property card mounted");
        let acc_se = se_app
            .screen()
            .layout("id:issues-m-dock-accept")
            .expect("query 320 accept")
            .expect("320 accept laid out")
            .bounds;
        let more_se = se_app
            .screen()
            .layout("id:issues-m-dock-more")
            .expect("query 320 more")
            .expect("320 more laid out")
            .bounds;
        let card_se = se_app
            .screen()
            .layout("id:issues-m-props-card")
            .expect("query 320 props card")
            .expect("320 props card laid out")
            .bounds;
        let lbl_se = se_app
            .screen()
            .layout("id:issues-m-pill-labels")
            .expect("query 320 edit labels")
            .expect("320 edit labels laid out")
            .bounds;
        assert!(
            (more_se.origin.y.0 - acc_se.origin.y.0).abs() < 12.0
                && more_se.origin.x.0 + more_se.size.width.0 <= 320.5
                && acc_se.size.width.0 >= 90.0
                && card_se.origin.x.0 + card_se.size.width.0 <= 320.5
                && lbl_se.origin.x.0 + lbl_se.size.width.0 <= 320.5,
            "320px English mobile triage dock & property card must fit cleanly without clipping (accept={:?}, more={:?}, card={:?}, labels={:?})",
            acc_se,
            more_se,
            card_se,
            lbl_se
        );
    }

    #[test]
    fn triage_v2_aligned_headers_truncation_dup_precision_and_i18n() {
        // 1. Desktop 1440px: Left Queue 48pt header & Right 48pt Decision Bar align pixel-perfectly;
        //    Long project name truncates strictly inside Docked 240pt Property Column;
        //    Empty search preserves Queue header & search input (zero focus loss!).
        #[component]
        fn TriageV2DesktopProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1440.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            issues_api::hydrate_issues(store, false);

            // Assign an extra-long project name to the first triage item to prove strict truncation
            if let Some(pid) = store
                .issues
                .projects
                .with_untracked(|ps| ps.first().map(|p| p.id))
            {
                store.issues.projects.update(|ps| {
                    if let Some(p) = ps.iter_mut().find(|p| p.id == pid) {
                        p.name =
                            "OarChat Enterprise Collaboration and Engineering Roadmap v5".into();
                    }
                });
                store.issues.issues.update(|list| {
                    if let Some(iss) = list.iter_mut().find(|i| i.status == ISSUE_STATUS_TRIAGE) {
                        iss.project_id = Some(pid);
                    }
                });
            }

            // 2. Duplicate precision guard: generic Chinese stopwords (`\u{652f}\u{6301}`, `\u{8bae}\u{9898}`, `\u{9891}\u{9053}`) must NOT false-positive!
            let base = store
                .issues
                .issues
                .with_untracked(|l| l.first().cloned())
                .expect("fixture issue");
            let mut unrelated_triage = base.clone();
            unrelated_triage.id = Uuid::new_v4();
            unrelated_triage.key = "OAR-904".into();
            unrelated_triage.status = ISSUE_STATUS_TRIAGE.into();
            // "Support J/K shortcut batch selection in issues list" in Chinese Unicode escapes
            unrelated_triage.title =
                "\u{652f}\u{6301}\u{5728}\u{8bae}\u{9898}\u{5217}\u{8868}\u{4e2d}\u{6309}\u{5feb}\u{6377}\u{952e} J/K \u{5207}\u{6362}\u{6279}\u{91cf}\u{9009}\u{4e2d}".into();
            let mut unrelated_existing = base;
            unrelated_existing.id = Uuid::new_v4();
            unrelated_existing.key = "OAR-910".into();
            unrelated_existing.status = ISSUE_STATUS_TODO.into();
            // "Support right-click convert message to issue in channel" in Chinese Unicode escapes
            unrelated_existing.title =
                "\u{652f}\u{6301}\u{5728}\u{9891}\u{9053}\u{6d88}\u{606f}\u{53f3}\u{952e}\u{83dc}\u{5355}\u{4e00}\u{952e}\u{8f6c}\u{4e3a}\u{8bae}\u{9898}".into();
            store.issues.issues.update(|list| {
                list.push(unrelated_existing);
            });
            assert!(
                find_similar_issue_for_triage(store, &unrelated_triage).is_none(),
                "unrelated Chinese issues sharing only generic stopwords must NEVER trigger duplicate banner"
            );

            // 3. System activity localization translates English backend logs into active UI locale
            //    while leaving user-authored comments untouched.
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            let zh_act =
                localize_issue_activity_body(store, "system", "Created OAR-4 from chat message");
            assert!(
                !zh_act.contains("Created OAR-4"),
                "system activity must localize under ZhCn (got {zh_act})"
            );
            let raw_comment =
                localize_issue_activity_body(store, "comment", "Created OAR-4 from chat message");
            assert_eq!(
                raw_comment, "Created OAR-4 from chat message",
                "user comments must NEVER be altered by system activity localizer"
            );
            store.locale.set(oarchat_i18n::Locale::En);
            let en_act =
                localize_issue_activity_body(store, "system", "Created OAR-4 from chat message");
            assert_eq!(
                en_act, "Created from channel message",
                "system activity must localize cleanly under En"
            );

            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<TriageV2DesktopProbe>());
        cfg.viewport = Size::new(Points(1152.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start TriageV2DesktopProbe");
        app.wait_for("id:issues-triage-queue-hdr")
            .expect("Left Queue 48pt header mounted");
        app.wait_for("id:issues-triage-decision-bar")
            .expect("Right 48pt Decision Bar mounted");

        let qhdr = app
            .screen()
            .layout("id:issues-triage-queue-hdr")
            .expect("query queue hdr")
            .expect("queue hdr laid out")
            .bounds;
        let dbar = app
            .screen()
            .layout("id:issues-triage-decision-bar")
            .expect("query decision bar")
            .expect("decision bar laid out")
            .bounds;
        assert!(
            (qhdr.origin.y.0 - dbar.origin.y.0).abs() < 1.0
                && (qhdr.size.height.0 - dbar.size.height.0).abs() < 1.0
                && (qhdr.size.height.0 - 48.0).abs() < 1.0,
            "Left Queue header and Right Decision Bar must form a single pixel-aligned 48pt hairline (queue={:?}, decision={:?})",
            qhdr,
            dbar
        );

        assert!(
            app.screen()
                .layout("id:issues-triage-props-docked")
                .expect("query removed 4th column")
                .is_none(),
            "Desktop Triage must stay strictly 3-column with zero docked 4th column"
        );
        assert!(
            app.screen()
                .layout("id:issues-git-branch-card")
                .expect("query git branch card")
                .is_none(),
            "Desktop Triage must NOT render premature Git Branch card"
        );
        let detail_pane_b = app
            .screen()
            .layout("id:issues-triage-detail-pane")
            .expect("query detail pane")
            .expect("detail pane laid out")
            .bounds;
        let proj_val = app
            .screen()
            .layout("id:issues-triage-prop-project-val")
            .expect("query project val")
            .expect("project val laid out")
            .bounds;
        assert!(
            proj_val.origin.x.0 + proj_val.size.width.0
                <= detail_pane_b.origin.x.0 + detail_pane_b.size.width.0 + 0.5,
            "long project name must truncate strictly inside Inline Triage Properties Bar (proj={:?}, detail={:?})",
            proj_val,
            detail_pane_b
        );

        // Typing an empty-match search query keeps queue header & search input stably mounted (zero focus loss)
        app.type_text("id:issues-search-input", "zzzz-no-match-xyz")
            .expect("type non-matching search query");
        app.wait_for("id:issues-triage-filter-empty")
            .expect("empty filter state renders inside right detail pane");
        assert!(
            app.screen()
                .layout("id:issues-search-input")
                .expect("query search input after empty search")
                .is_some(),
            "search input inside Left Queue must remain stably mounted on 0 search results"
        );

        // 4. Pad Touch (1024px): Left Queue 52pt header & Right 52pt Decision Bar also align 1:1
        #[component]
        fn TriageV2PadTouchProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1024.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(768.0);
            store.issues.active_nav.set(IssuesNavSection::Triage);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut pcfg = EngineConfig::new(windowed_root::<TriageV2PadTouchProbe>());
        pcfg.viewport = Size::new(Points(736.0), Points(768.0));
        let mut papp = Headless::start(pcfg).expect("start TriageV2PadTouchProbe");
        papp.wait_for("id:issues-triage-queue-hdr")
            .expect("Pad touch queue 52pt header mounted");
        papp.wait_for("id:issues-triage-decision-bar")
            .expect("Pad touch decision 52pt bar mounted");
        let pq = papp
            .screen()
            .layout("id:issues-triage-queue-hdr")
            .expect("query pad queue hdr")
            .expect("pad queue hdr laid out")
            .bounds;
        let pd = papp
            .screen()
            .layout("id:issues-triage-decision-bar")
            .expect("query pad decision bar")
            .expect("pad decision bar laid out")
            .bounds;
        assert!(
            (pq.origin.y.0 - pd.origin.y.0).abs() < 1.0
                && (pq.size.height.0 - pd.size.height.0).abs() < 1.0
                && (pq.size.height.0 - 52.0).abs() < 1.0,
            "Pad Touch Left Queue header and Right Decision Bar must align 1:1 at 52pt (queue={:?}, decision={:?})",
            pq,
            pd
        );
    }

    #[test]
    fn projects_roadmap_crud_and_desktop_mobile_views() {
        use crate::issues_state::{
            IssuesProjectsViewMode, MobileIssuesTab, MobileProjectsViewMode,
        };
        use nsh_testing::Headless;
        use oarchat_protocol::{
            ISSUE_PROJECT_STATUS_IN_PROGRESS, ISSUE_PROJECT_STATUS_NEAR_LAUNCH,
            ISSUE_PROJECT_STATUS_PLANNED,
        };

        // 1 & 2. CRUD + Date validation + Default Unassigned Lead + Non-destructive unlink + Desktop Headless UI
        #[component]
        fn ProjectsDesktopProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);

            let st = store.issues;
            st.prepare_create_project_draft();
            assert_eq!(
                st.draft_project_lead_id.get_untracked(),
                None,
                "Create Project lead MUST default to None (unassigned), never self"
            );
            assert_eq!(
                st.draft_project_status.get_untracked(),
                ISSUE_PROJECT_STATUS_PLANNED
            );

            // Reject invalid date format & inverted range
            let before = st.projects.with_untracked(Vec::len);
            st.draft_project_name.set("Roadmap Q1 Launch".into());
            st.draft_project_start_date.set("2027-99-01".into());
            issues_api::submit_create_project(store);
            assert_eq!(st.projects.with_untracked(Vec::len), before);
            assert!(st.draft_project_date_error.get_untracked().is_some());

            st.draft_project_start_date.set("2027-03-01".into());
            st.draft_project_target_date.set("2027-02-01".into());
            issues_api::submit_create_project(store);
            assert_eq!(st.projects.with_untracked(Vec::len), before);
            assert!(st.draft_project_date_error.get_untracked().is_some());

            // Valid create with unassigned lead
            st.draft_project_start_date.set("2027-01-10".into());
            st.draft_project_target_date.set("2027-02-28".into());
            st.draft_project_status
                .set(ISSUE_PROJECT_STATUS_IN_PROGRESS.into());
            issues_api::submit_create_project(store);
            assert_eq!(st.projects.with_untracked(Vec::len), before + 1);
            let created = st.projects.with_untracked(|ps| ps[0].clone());
            assert_eq!(created.name, "Roadmap Q1 Launch");
            assert_eq!(created.lead_id, None, "Lead must remain unassigned");
            assert_eq!(created.start_date.as_deref(), Some("2027-01-10"));
            assert_eq!(created.target_date.as_deref(), Some("2027-02-28"));

            // Edit project schedule & status
            st.prepare_edit_project_draft(&created);
            st.draft_project_name.set("Roadmap Q1 GA".into());
            st.draft_project_status
                .set(ISSUE_PROJECT_STATUS_NEAR_LAUNCH.into());
            st.draft_project_target_date.set("2027-03-15".into());
            issues_api::submit_update_project(store, created.id);
            let updated = st
                .projects
                .with_untracked(|ps| ps.iter().find(|p| p.id == created.id).cloned())
                .expect("updated project");
            assert_eq!(updated.name, "Roadmap Q1 GA");
            assert_eq!(updated.status, ISSUE_PROJECT_STATUS_NEAR_LAUNCH);
            assert_eq!(updated.target_date.as_deref(), Some("2027-03-15"));

            // Link an issue & mark it Done -> live project issue_count & done_count stay in sync!
            let iss_id = st.issues.with_untracked(|list| list[0].id);
            issues_api::update_issue_fields(
                store,
                iss_id,
                oarchat_protocol::UpdateIssueRequest {
                    project_id: Some(Some(created.id)),
                    status: Some(ISSUE_STATUS_DONE.into()),
                    ..Default::default()
                },
                false,
            );
            let live_proj = st
                .projects
                .with_untracked(|ps| ps.iter().find(|p| p.id == created.id).cloned())
                .expect("live synced project");
            assert_eq!(live_proj.issue_count, 1, "issue_count must sync live");
            assert_eq!(live_proj.done_count, 1, "done_count must sync live");

            // Delete project -> issue stays intact with project_id = None
            let total_issues_before = st.issues.with_untracked(Vec::len);
            issues_api::delete_project(store, created.id, updated.name.clone());
            assert!(
                !st.projects
                    .with_untracked(|ps| ps.iter().any(|p| p.id == created.id))
            );
            assert_eq!(st.issues.with_untracked(Vec::len), total_issues_before);
            assert_eq!(
                st.issues.with_untracked(|list| list
                    .iter()
                    .find(|i| i.id == iss_id)
                    .and_then(|i| i.project_id)),
                None,
                "Deleting project must unlink issues without deleting them"
            );

            // Hardware / swipe back from mobile project drill-down must step back to Projects, NOT exit Issues
            store.open_workspace_app(WorkspaceAppId::Issues);
            let sample_pid = st.projects.with_untracked(|ps| ps[0].id);
            st.mobile_project_id.set(Some(sample_pid));
            assert!(store.step_back_workspace_app());
            assert_eq!(st.mobile_project_id.get_untracked(), None);
            assert_eq!(
                store.active_workspace_app.get_untracked(),
                Some(WorkspaceAppId::Issues),
                "step_back_workspace_app must exit mobile project drill-down before leaving Issues"
            );

            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(820.0);
            store.issues.active_nav.set(IssuesNavSection::Projects);
            store
                .issues
                .projects_view_mode
                .set(IssuesProjectsViewMode::Timeline);
            view()
                .size_full()
                .relative()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(render_issues_overlays(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<ProjectsDesktopProbe>());
        dcfg.viewport = Size::new(Points(1020.0), Points(820.0));
        let mut dapp = Headless::start(dcfg).expect("start ProjectsDesktopProbe");
        dapp.wait_for("id:issues-projects-workspace")
            .expect("desktop projects workspace mounted");
        dapp.wait_for("id:issues-roadmap-timeline")
            .expect("desktop roadmap timeline mounted");
        dapp.wait_for("id:issues-roadmap-window-nav")
            .expect("desktop roadmap < Today > nav mounted");
        dapp.press("id:issues-rm-next-btn")
            .expect("pan desktop roadmap forward 1 month");
        dapp.press("id:issues-rm-today-btn")
            .expect("snap desktop roadmap back to current month");
        dapp.wait_for("id:issues-new-project-btn")
            .expect("desktop sole primary + New Project CTA mounted");
        // Click a scheduled Roadmap Gantt bar -> opens EditProject dialog with popovers & centered delete confirm
        let first_bar_id = format!(
            "id:issues-rm-bar-{}",
            Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101)
        );
        dapp.press(&first_bar_id)
            .expect("click roadmap Gantt bar to edit project");
        dapp.wait_for("id:issues-create-project-dialog")
            .expect("desktop Edit Project dialog mounted");
        dapp.press("id:issues-proj-form-status")
            .expect("open project status anchored menu");
        dapp.wait_for("id:issues-proj-status-menu")
            .expect("project status anchored menu mounted");
        dapp.press("id:issues-proj-pop-st-near_launch")
            .expect("select near_launch status");
        dapp.press("id:issues-create-proj-start")
            .expect("open Desktop start date calendar popover");
        dapp.wait_for("id:issues-proj-calendar-popover")
            .expect("Desktop interactive calendar popover mounted");
        dapp.press("id:issues-cal-next")
            .expect("advance calendar month");
        dapp.press("id:issues-cal-prev")
            .expect("step calendar month back");
        dapp.wait_for("id:issues-proj-calendar-popover")
            .expect("calendar popover remains mounted during month navigation");
        dapp.press("id:issues-cal-pick-today")
            .expect("pick Today from Desktop calendar popover");
        dapp.press("id:issues-proj-qdate-eom")
            .expect("click quick end-of-month schedule preset");
        dapp.press("id:issues-edit-proj-delete")
            .expect("click Delete Project inside Edit modal");
        dapp.wait_for("id:issues-confirm-delete-project")
            .expect("centered destructive confirm dialog mounted");
        dapp.press("id:issues-confirm-delete-project-cancel")
            .expect("cancel destructive delete confirm");
        dapp.press("id:issues-proj-mode-list")
            .expect("switch desktop projects to List view");
        dapp.wait_for("id:issues-projects-list")
            .expect("desktop projects list mounted");
        dapp.press("id:issues-new-project-btn")
            .expect("open desktop Create Project dialog");
        dapp.wait_for("id:issues-create-project-dialog")
            .expect("desktop Create Project dialog mounted");

        // 3. Mobile 320px · 130% Compact Headless UI: Monthly Roadmap + Bottom Sheet + Drill-down Back + Create Form
        #[component]
        fn ProjectsMobileCompactProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(700.0);
            store.issues.mobile_tab.set(MobileIssuesTab::Projects);
            store
                .issues
                .mobile_projects_mode
                .set(MobileProjectsViewMode::Roadmap);
            view()
                .size_full()
                .relative()
                .flex_col()
                .child(issues_mobile_list_screen(store))
                .child(render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<ProjectsMobileCompactProbe>());
        mcfg.viewport = Size::new(Points(320.0), Points(700.0));
        let mut mapp = Headless::start(mcfg).expect("start ProjectsMobileCompactProbe");
        mapp.wait_for("id:issues-m-projects-body")
            .expect("mobile monthly roadmap mounted");
        mapp.wait_for("id:issues-mobile-new-project-btn")
            .expect("mobile sole primary + New Project CTA mounted");
        // Tap a project card -> drills into project issues -> '<' Back returns to projects roadmap (NOT app exit)
        let first_proj_id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101);
        mapp.press(&format!("id:issues-m-proj-{first_proj_id}"))
            .expect("drill down into mobile project issues");
        mapp.wait_for("id:issues-mobile-proj-detail-more")
            .expect("mobile project detail more actions button mounted");
        mapp.press("id:issues-mobile-back")
            .expect("back button exits project drill-down back to projects roadmap");
        mapp.wait_for("id:issues-m-projects-body")
            .expect("returned cleanly to mobile monthly roadmap");
        // Tap '...' -> opens Quiet Precision Bottom Sheet -> Edit Project -> Mobile Project Form
        mapp.press(&format!("id:issues-m-proj-more-{first_proj_id}"))
            .expect("open mobile project actions Bottom Sheet");
        mapp.wait_for("id:issues-mobile-project-actions-sheet")
            .expect("mobile project actions Bottom Sheet mounted");
        mapp.press("id:issues-m-sheet-proj-edit")
            .expect("open Edit Project from Bottom Sheet");
        mapp.wait_for("id:issues-mobile-project-form")
            .expect("mobile Edit Project form mounted cleanly at 320px");
        mapp.press("id:issues-m-proj-target")
            .expect("open Mobile inline calendar picker");
        mapp.wait_for("id:issues-proj-calendar-inline")
            .expect("Mobile inline interactive calendar mounted at 320px");
        mapp.press("id:issues-cal-pick-today")
            .expect("pick Today from Mobile inline calendar");
        let form_bounds = mapp
            .screen()
            .layout("id:issues-mobile-project-form")
            .expect("query mobile form")
            .expect("mobile form laid out")
            .bounds;
        assert!(
            form_bounds.size.width.0 <= 320.5,
            "mobile project form must fit strictly inside 320px viewport (bounds={:?})",
            form_bounds
        );
        mapp.press("id:issues-m-proj-form-back")
            .expect("close mobile project form");
        // Verify top view-switcher pill + primary CTA never overlap or clip at 320px·130%
        let sw_b = mapp
            .screen()
            .layout("id:issues-mobile-view-switcher")
            .expect("query mobile view switcher")
            .expect("mobile view switcher laid out")
            .bounds;
        let cta_b = mapp
            .screen()
            .layout("id:issues-mobile-new-project-btn")
            .expect("query mobile primary CTA")
            .expect("mobile primary CTA laid out")
            .bounds;
        assert!(
            sw_b.origin.x.0 + sw_b.size.width.0 <= cta_b.origin.x.0 + 0.5
                && cta_b.origin.x.0 + cta_b.size.width.0 <= 320.5,
            "mobile switcher and primary CTA must fit cleanly inside 320px without overlap (sw={:?}, cta={:?})",
            sw_b,
            cta_b
        );
        // Tap top view-switcher pill -> opens 4-group Quiet Precision Navigation Bottom Sheet
        mapp.press("id:issues-mobile-view-switcher")
            .expect("open mobile 4-group navigation Bottom Sheet");
        mapp.wait_for("id:issues-mobile-nav-sheet")
            .expect("mobile navigation Bottom Sheet mounted cleanly at 320px");
        let nav_sheet_bounds = mapp
            .screen()
            .layout("id:issues-mobile-nav-sheet")
            .expect("query mobile nav sheet")
            .expect("mobile nav sheet laid out")
            .bounds;
        assert!(
            nav_sheet_bounds.size.width.0 <= 320.5,
            "mobile nav Bottom Sheet must fit strictly inside 320px viewport (bounds={:?})",
            nav_sheet_bounds
        );
        // Switch directly to a project from the Bottom Sheet -> sheet closes & enters project issues
        mapp.press(&format!("id:issues-m-nav-proj-{first_proj_id}"))
            .expect("select project from mobile navigation Bottom Sheet");
        mapp.wait_for("id:issues-mobile-proj-detail-more")
            .expect("entered selected project from navigation sheet");
        mapp.press("id:issues-mobile-back")
            .expect("step back from project to roadmap");
        mapp.wait_for("id:issues-m-projects-body")
            .expect("back to mobile projects roadmap");

        // 4. Desktop Redesigned Sidebar: 4-group collapsible nav + active-first project sort + 16px alignment
        #[component]
        fn SidebarRedesignProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1280.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(820.0);
            view()
                .size_full()
                .flex_row()
                .child(desktop::issues_desktop_canvas_sidebar(
                    store,
                    desktop::IssuesSidebarMount::DockedCanvas(0.0),
                ))
                .child(desktop::issues_desktop_island_body(store))
        }

        let mut scfg = EngineConfig::new(windowed_root::<SidebarRedesignProbe>());
        scfg.viewport = Size::new(Points(1224.0), Points(820.0));
        let mut sapp = Headless::start(scfg).expect("start SidebarRedesignProbe");
        sapp.wait_for("id:issues-nav-triage")
            .expect("personal triage mounted");
        sapp.wait_for("id:issues-sb-sec-workspace")
            .expect("collapsible workspace section mounted");
        sapp.wait_for("id:issues-sb-sec-projects")
            .expect("collapsible projects section mounted");
        sapp.wait_for("id:issues-sb-sec-channels")
            .expect("collapsible channels section mounted");
        // Verify all sidebar nav items share identical horizontal bounds (zero 7.5px drift!)
        let triage_b = sapp
            .screen()
            .layout("id:issues-nav-triage")
            .expect("query triage")
            .expect("triage bounds")
            .bounds;
        let proj_row_id = format!(
            "id:issues-sb-proj-row-{}",
            Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101)
        );
        let proj_b = sapp
            .screen()
            .layout(&proj_row_id)
            .expect("query project sidebar row")
            .expect("project sidebar row bounds")
            .bounds;
        assert!(
            (triage_b.origin.x.0 - proj_b.origin.x.0).abs() < 0.5
                && (triage_b.size.width.0 - proj_b.size.width.0).abs() < 0.5,
            "Project sidebar rows must match nav rows 1:1 horizontally (triage={:?}, proj={:?})",
            triage_b,
            proj_b
        );
        // Collapsible category headers must match Home channel category headers (full-width row hit target, not tiny text-only pill)
        let ws_sec_b = sapp
            .screen()
            .layout("id:issues-sb-sec-workspace")
            .expect("query workspace section toggle")
            .expect("workspace section toggle bounds")
            .bounds;
        assert!(
            ws_sec_b.size.width.0 >= triage_b.size.width.0 - 16.0,
            "Sidebar category header must span full row width like Home channel categories (sec={:?}, nav={:?})",
            ws_sec_b,
            triage_b
        );
        // Collapse & re-expand Projects section
        sapp.press("id:issues-sb-sec-projects")
            .expect("collapse projects section");
        assert!(
            sapp.screen()
                .layout(&proj_row_id)
                .expect("query collapsed project row")
                .is_none(),
            "collapsing Projects section must hide project rows"
        );
        sapp.press("id:issues-sb-sec-projects")
            .expect("expand projects section");
        sapp.wait_for(&proj_row_id)
            .expect("re-expanding Projects section restores project rows");
    }

    #[test]
    fn active_cycle_redesign_burnup_empty_rail_mobile_and_triage_create_defaults() {
        // 1. Desktop 1440px Active Cycle Kanban: Cycle Switcher + Date Pill + 36px Backlog Rail + All 4 Active Cols Fit!
        #[component]
        fn Desktop1440CycleProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1440.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            issues_api::hydrate_issues(store, false);
            store.issues.issues.update(|list| {
                for iss in list.iter_mut() {
                    if iss.status == ISSUE_STATUS_BACKLOG {
                        iss.status = ISSUE_STATUS_TODO.to_string();
                    }
                }
            });
            store.issues.active_nav.set(IssuesNavSection::ActiveCycle);
            store
                .issues
                .view_mode
                .set(crate::issues_state::IssuesViewMode::Board);
            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<Desktop1440CycleProbe>());
        cfg.viewport = Size::new(Points(1152.0), Points(860.0));
        let mut app = Headless::start(cfg).expect("start Desktop1440CycleProbe");
        app.wait_for("id:issues-cycle-switcher-btn")
            .expect("Active Cycle header mounts Cycle Switcher button");
        app.wait_for("id:issues-cycle-date-pill")
            .expect("Active Cycle header mounts date & countdown pill");
        app.wait_for("id:issues-cycle-telemetry-ribbon")
            .expect("unified ribbon mounts inline Cycle telemetry");
        assert!(
            app.screen()
                .layout("id:issues-cycle-insights")
                .expect("query default collapsed insights")
                .is_none(),
            "Active Cycle Burn-up insights must start collapsed so Kanban maximizes vertical workspace"
        );
        let rail_b = app
            .screen()
            .layout("id:issues-board-col-backlog")
            .expect("query collapsed backlog rail")
            .expect("backlog rail laid out")
            .bounds;
        let done_b = app
            .screen()
            .layout("id:issues-board-col-done")
            .expect("query rightmost done column")
            .expect("done column laid out")
            .bounds;
        assert!(
            rail_b.size.width.0 <= 38.0 && done_b.origin.x.0 + done_b.size.width.0 <= 1152.5,
            "1440px Active Cycle must collapse empty Backlog to 36px rail so all 4 active cols fit inside 1152px island (rail={rail_b:?}, done={done_b:?})"
        );
        app.press("id:issues-cycle-switcher-btn")
            .expect("open Cycle Switcher popover");
        app.wait_for("id:issues-cycle-switcher-menu")
            .expect("Cycle Switcher popover mounted");
        app.wait_for("id:issues-new-cycle-btn")
            .expect("New Cycle action reachable inside Cycle Switcher popover");
        // Switch to Cycle 13 (upcoming, empty burnup_points) and verify SVG fallback renders cleanly
        let cycle13_opt = format!(
            "id:issues-cycle-opt-{}",
            Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0013)
        );
        app.press(&cycle13_opt)
            .expect("switch active cycle to Cycle 13");
        app.wait_for("Cycle 13")
            .expect("Cycle header must update to selected Cycle 13");
        app.press("id:issues-cycle-summary-toggle")
            .expect("expand burn-up panel on empty Cycle 13");
        app.wait_for("id:issues-cycle-burnup-svg")
            .expect("empty cycle must still render clean baseline SVG burn-up chart");

        // 2. Mobile 390px Active Cycle: Compact card + status filter pills + Burn-up toggle + Cycle Switcher sheet
        #[component]
        fn MobileCycleProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);
            store
                .issues
                .mobile_tab
                .set(crate::issues_state::MobileIssuesTab::ActiveCycle);
            view()
                .size_full()
                .flex_col()
                .child(issues_mobile_list_screen(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileCycleProbe>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileCycleProbe");
        mapp.wait_for("id:issues-m-cycle-card")
            .expect("Mobile Active Cycle compact progress card mounted");
        mapp.wait_for("id:issues-m-cycle-status-strip")
            .expect("Mobile Active Cycle status filter pills mounted");
        mapp.press("id:issues-m-cycle-chart-toggle")
            .expect("expand mobile burn-up chart");
        mapp.wait_for("id:issues-m-cycle-burnup-box")
            .expect("mobile burn-up container mounted");
        mapp.wait_for("id:issues-cycle-burnup-svg")
            .expect("mobile vector SVG burn-up chart mounted");
        mapp.press("id:issues-m-cycle-switcher-btn")
            .expect("open mobile Cycle Switcher bottom sheet");
        mapp.wait_for("id:issues-mobile-cycle-switcher-sheet")
            .expect("mobile Cycle Switcher bottom sheet mounted");
        mapp.wait_for("id:issues-m-sheet-new-cycle")
            .expect("mobile Cycle Switcher includes New Cycle action");

        // 3. Triage Creation Defaults: Desktop Triage `+`, Mobile Triage `+ New`, and Chat Message Convert!
        #[component]
        fn TriageCreateDefaultsProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1440.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            issues_api::hydrate_issues(store, false);
            store.issues.active_nav.set(IssuesNavSection::Triage);

            // Convert regular channel message -> defaults to ISSUE_STATUS_TRIAGE for non-guests
            if let Some(ch_id) = store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id))
            {
                issues_api::open_convert_message_to_issue(
                    store,
                    ch_id,
                    Uuid::new_v4(),
                    "Su Mian",
                    "Please triage this channel request",
                );
                assert_eq!(
                    store.issues.draft_status.get_untracked(),
                    ISSUE_STATUS_TRIAGE,
                    "converting a regular channel message must default to Triage for non-guests"
                );
                store.issues.close_modal();
            }

            // Submitting a triage issue selects it directly in selected_triage_id
            store.issues.prepare_create_draft(
                "Fresh Triage Item".into(),
                String::new(),
                ISSUE_STATUS_TRIAGE,
                ISSUE_PRIORITY_HIGH,
                None,
                None,
                None,
                None,
                None,
                false,
            );
            issues_api::submit_create_issue(store);
            let sel_tid = store
                .issues
                .selected_triage_id
                .get_untracked()
                .expect("creating a triage issue must auto-select selected_triage_id");
            let created_is_triage = store.issues.issues.with_untracked(|list| {
                list.iter().find(|i| i.id == sel_tid).is_some_and(|i| {
                    i.status == ISSUE_STATUS_TRIAGE && i.title == "Fresh Triage Item"
                })
            });
            assert!(
                created_is_triage,
                "newly created triage item must be stored with triage status and focused in Triage"
            );

            view()
                .size_full()
                .flex_col()
                .child(desktop::issues_desktop_island_body(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut tcfg = EngineConfig::new(windowed_root::<TriageCreateDefaultsProbe>());
        tcfg.viewport = Size::new(Points(1152.0), Points(860.0));
        let mut tapp = Headless::start(tcfg).expect("start TriageCreateDefaultsProbe");
        tapp.wait_for("id:issues-new-btn")
            .expect("Triage Queue + button mounted");
        tapp.press("id:issues-new-btn")
            .expect("open Create Issue dialog from Triage Queue header");
        tapp.wait_for("id:issues-create-dialog")
            .expect("Create Issue dialog mounted");
        tapp.wait_for("id:issues-draft-status")
            .expect("Create Issue status pill mounted");
        let status_label_en = oarchat_i18n::t(oarchat_i18n::Locale::En, "issuesStatusTriage");
        tapp.wait_for(status_label_en)
            .expect("Create Issue dialog opened from Triage must default status pill to Triage");

        // 4. Mobile Triage `+ New` defaults to Triage, Guest message convert stays Todo (4-Role RBAC),
        //    and submit_create_cycle auto-selects the newly created cycle!
        #[component]
        fn MobileTriageAndGuestConvertProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);

            // submit_create_cycle auto-switches selected_cycle_id to newly created cycle
            store.issues.draft_cycle_name.set("Cycle 14".into());
            issues_api::submit_create_cycle(store);
            let created_cyc = resolved_active_cycle(store).expect("newly created cycle active");
            assert_eq!(
                created_cyc.name, "Cycle 14",
                "creating a new cycle must immediately switch active selection to the new cycle"
            );

            // 4-Role RBAC: Guest converting a channel message MUST stay Todo (never Triage)
            if let (Some(me_id), Some(ch_id)) = (
                store.current_user_id.get_untracked(),
                store
                    .channels
                    .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id)),
            ) {
                let prev_role = store
                    .members
                    .with_untracked(|ms| ms.iter().find(|m| m.id == me_id).map(|m| m.role.clone()));
                store.members.update(|ms| {
                    if let Some(m) = ms.iter_mut().find(|m| m.id == me_id) {
                        m.role = "guest".into();
                    }
                });
                issues_api::open_convert_message_to_issue(
                    store,
                    ch_id,
                    Uuid::new_v4(),
                    "Guest",
                    "Guest channel follow-up task",
                );
                assert_eq!(
                    store.issues.draft_status.get_untracked(),
                    ISSUE_STATUS_TODO,
                    "Guest converting a channel message must keep Todo status and never target Triage"
                );
                store.issues.close_modal();
                if let Some(orig) = prev_role {
                    store.members.update(|ms| {
                        if let Some(m) = ms.iter_mut().find(|m| m.id == me_id) {
                            m.role = orig;
                        }
                    });
                }
            }

            // Mobile Triage tab active -> pressing top-right `+ New` defaults to Triage
            store
                .issues
                .mobile_tab
                .set(crate::issues_state::MobileIssuesTab::Triage);
            view()
                .size_full()
                .flex_col()
                .child(issues_mobile_list_screen(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut mtcfg = EngineConfig::new(windowed_root::<MobileTriageAndGuestConvertProbe>());
        mtcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mtapp = Headless::start(mtcfg).expect("start MobileTriageAndGuestConvertProbe");
        mtapp
            .wait_for("id:issues-mobile-new-btn")
            .expect("Mobile Triage + New CTA mounted");
        mtapp
            .press("id:issues-mobile-new-btn")
            .expect("open Mobile Quick Create from Triage tab");
        mtapp
            .wait_for("id:issues-create-dialog")
            .expect("Mobile Quick Create sheet mounted");
        mtapp
            .wait_for("id:issues-draft-status")
            .expect("Mobile Quick Create status pill mounted");
        mtapp
            .wait_for(status_label_en)
            .expect("Mobile Quick Create from Triage tab must default status to Triage");
    }

    #[test]
    fn long_cjk_titles_never_overlap_counts_edit_or_headers() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        let long_proj_id = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101);

        #[component]
        fn LongTitleOverlapProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);
            let long_pid = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101);
            // Stress-test with the exact ultra-long CJK project names that previously overlapped counts & hover edit
            store.issues.projects.update(|ps| {
                if let Some(p) = ps.iter_mut().find(|p| p.id == long_pid) {
                    p.name = "OarChat 2.0 桌面端与多端协作体验全面优化专项".to_string();
                    p.issue_count = 4;
                    p.done_count = 1;
                }
            });
            store
                .issues
                .active_nav
                .set(IssuesNavSection::Project(long_pid));
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 980.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(780.0);
            view()
                .size_full()
                .relative()
                .flex_row()
                .child(desktop::issues_desktop_canvas_sidebar(
                    store,
                    desktop::IssuesSidebarMount::DockedCanvas(0.0),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .child(desktop::issues_desktop_island_body(store)),
                )
                .child(render_issues_overlays(store))
        }

        let mut cfg = EngineConfig::new(windowed_root::<LongTitleOverlapProbe>());
        cfg.viewport = Size::new(Points(980.0), Points(780.0));
        cfg.environment.os = nsh_core::platform::Os::Linux;
        cfg.environment.idiom = nsh_core::platform::Idiom::Desktop;
        let mut app = Headless::start(cfg).expect("start LongTitleOverlapProbe");
        app.wait_for(&format!("id:issues-sb-proj-row-{long_proj_id}"))
            .expect("sidebar project row mounted");
        app.wait_for("id:issues-header-title")
            .expect("desktop header title mounted");
        app.wait_for("id:issues-new-btn")
            .expect("desktop primary CTA mounted");

        let row_b = app
            .screen()
            .layout(&format!("id:issues-sb-proj-row-{long_proj_id}"))
            .expect("query sidebar project row")
            .expect("sidebar project row bounds")
            .bounds;
        let label_b = app
            .screen()
            .layout(&format!("id:issues-sb-proj-label-{long_proj_id}"))
            .expect("query sidebar project text label")
            .expect("sidebar project text label bounds")
            .bounds;
        let left_b = app
            .screen()
            .layout(&format!("id:issues-sb-proj-{long_proj_id}"))
            .expect("query sidebar project left zone")
            .expect("sidebar project left zone bounds")
            .bounds;
        let right_b = app
            .screen()
            .layout(&format!("id:issues-sb-proj-right-{long_proj_id}"))
            .expect("query sidebar project right slot")
            .expect("sidebar project right slot bounds")
            .bounds;

        let label_end = label_b.origin.x.0 + label_b.size.width.0;
        let left_end = left_b.origin.x.0 + left_b.size.width.0;
        let right_start = right_b.origin.x.0;
        let right_end = right_b.origin.x.0 + right_b.size.width.0;
        let row_end = row_b.origin.x.0 + row_b.size.width.0;
        assert!(
            label_end <= right_start + 0.5
                && left_end <= right_start + 0.5
                && right_end <= row_end + 0.5,
            "Desktop sidebar long CJK Text node must truncate strictly left of count/edit slot and inside row bounds (row={:?}, left={:?}, label={:?}, right={:?})",
            row_b,
            left_b,
            label_b,
            right_b
        );

        // Verify zero-flash static mount & clean border invariants BEFORE hover:
        // - Edit button is statically mounted at opacity 0.0 (no dynamic mount/unmount churn)
        // - Inactive nav row carries no redundant border_1()
        let edit_btn_id = format!("id:issues-sb-proj-edit-{long_proj_id}");
        let edit_rest_style = app
            .screen()
            .view_style(&edit_btn_id)
            .expect("query resting edit button style")
            .expect("edit button must be statically mounted at rest");
        assert!(
            edit_rest_style.opacity < 0.01,
            "resting sidebar project edit button must start hidden via opacity 0.0 (got {})",
            edit_rest_style.opacity
        );
        let mine_rest_style = app
            .screen()
            .view_style("id:issues-nav-mine")
            .expect("query inactive nav row style")
            .expect("inactive nav row style");
        assert!(
            mine_rest_style.border_widths.iter().all(|w| w.0 == 0.0),
            "inactive sidebar nav row must not carry redundant border_1() (border_widths={:?})",
            mine_rest_style.border_widths
        );
        // Hover inactive nav row and verify border widths stay 0.0 (never flashes a black border)
        app.hover("id:issues-nav-mine")
            .expect("hover inactive nav row");
        let mine_hov_style = app
            .screen()
            .view_style("id:issues-nav-mine")
            .expect("query hovered inactive nav row style")
            .expect("hovered inactive nav row style");
        assert!(
            mine_hov_style.border_widths.iter().all(|w| w.0 == 0.0),
            "hovered inactive sidebar nav row must keep 0px border width (border_widths={:?})",
            mine_hov_style.border_widths
        );

        // Hover the sidebar project row -> statically mounted 24x24 edit button flips to opacity 1.0 with ZERO text overlap, and opens Edit Project modal
        app.hover(&format!("id:issues-sb-proj-row-{long_proj_id}"))
            .expect("hover sidebar project row");
        let edit_hov_style = app
            .screen()
            .view_style(&edit_btn_id)
            .expect("query hovered edit button style")
            .expect("hovered edit button style");
        assert!(
            edit_hov_style.opacity > 0.99,
            "hovering sidebar project row must reveal edit button at opacity 1.0 (got {})",
            edit_hov_style.opacity
        );
        assert!(
            edit_hov_style
                .border_colors
                .iter()
                .all(|&c| c != nsh_core::Color::BLACK.0),
            "hovered edit button border must use semantic line_strong, never Color::BLACK (border_colors={:?})",
            edit_hov_style.border_colors
        );
        let edit_b = app
            .screen()
            .layout(&edit_btn_id)
            .expect("query hover edit button")
            .expect("hover edit button bounds")
            .bounds;
        let hovered_label_b = app
            .screen()
            .layout(&format!("id:issues-sb-proj-label-{long_proj_id}"))
            .expect("query hovered sidebar text label")
            .expect("hovered sidebar text label bounds")
            .bounds;
        assert!(
            hovered_label_b.origin.x.0 + hovered_label_b.size.width.0 <= edit_b.origin.x.0 + 0.5
                && edit_b.origin.x.0 + edit_b.size.width.0 <= row_end + 0.5,
            "Hovered sidebar project text must stay strictly left of the 24x24 edit button (label={:?}, edit={:?}, row={:?})",
            hovered_label_b,
            edit_b,
            row_b
        );
        app.press(&edit_btn_id)
            .expect("click hover edit button to open Edit Project modal");
        app.wait_for("id:issues-create-project-dialog")
            .expect("Edit Project modal opened cleanly from sidebar hover edit button");
        app.press("id:issues-create-proj-cancel")
            .expect("close Edit Project modal");

        // Open Create Issue modal with long project pre-selected -> verify draft pill stays strictly bounded <= 230px
        app.press("id:issues-new-btn")
            .expect("open Create Issue modal from project view");
        app.wait_for("id:issues-draft-project")
            .expect("Create Issue modal project pill mounted");
        let draft_proj_b = app
            .screen()
            .layout("id:issues-draft-project")
            .expect("query Create Issue project pill")
            .expect("Create Issue project pill bounds")
            .bounds;
        assert!(
            draft_proj_b.size.width.0 <= 230.5,
            "Create Issue modal project pill must clamp long project names <= 230px (bounds={:?})",
            draft_proj_b
        );

        // Verify Main Island header long title stays strictly left of primary CTA at compact 980px desktop width
        let hdr_title_b = app
            .screen()
            .layout("id:issues-header-title")
            .expect("query desktop header title")
            .expect("desktop header title bounds")
            .bounds;
        let cta_b = app
            .screen()
            .layout("id:issues-new-btn")
            .expect("query desktop primary CTA")
            .expect("desktop primary CTA bounds")
            .bounds;
        assert!(
            hdr_title_b.origin.x.0 + hdr_title_b.size.width.0 <= cta_b.origin.x.0 + 0.5,
            "Desktop header long project title must never overlap primary CTA (title={:?}, cta={:?})",
            hdr_title_b,
            cta_b
        );

        // Mobile 320px · 130% Dynamic Type: 4-group Bottom Sheet long project title never overlaps 1/4 ✓
        #[component]
        fn MobileSheetLongTitleProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            issues_api::hydrate_issues(store, false);
            let long_pid = Uuid::from_u128(0x1550_0000_0000_4000_8000_0000_0000_0101);
            store.issues.projects.update(|ps| {
                if let Some(p) = ps.iter_mut().find(|p| p.id == long_pid) {
                    p.name = "OarChat 2.0 桌面端与多端协作体验全面优化专项".to_string();
                    p.issue_count = 4;
                    p.done_count = 1;
                }
            });
            store.issues.mobile_project_id.set(Some(long_pid));
            store
                .issues
                .modal
                .set(crate::issues_state::IssuesModal::MobileSheetNavSwitcher);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 320.0,
                is_touch: true,
                text_scale: 1.3,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(640.0);
            view()
                .size_full()
                .relative()
                .child(issues_mobile_list_screen(store))
                .child(render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileSheetLongTitleProbe>());
        mcfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileSheetLongTitleProbe");
        let m_row_id = format!("id:issues-m-nav-proj-{long_proj_id}");
        mapp.wait_for(&m_row_id)
            .expect("mobile nav sheet project row mounted");
        let m_row_b = mapp
            .screen()
            .layout(&m_row_id)
            .expect("query mobile nav sheet row")
            .expect("mobile nav sheet row bounds")
            .bounds;
        let m_lbl_b = mapp
            .screen()
            .layout(&format!("{m_row_id}-label"))
            .expect("query mobile nav sheet text label")
            .expect("mobile nav sheet text label bounds")
            .bounds;
        let m_tr_b = mapp
            .screen()
            .layout(&format!("{m_row_id}-trailing"))
            .expect("query mobile nav sheet trailing slot")
            .expect("mobile nav sheet trailing slot bounds")
            .bounds;
        assert!(
            m_lbl_b.origin.x.0 + m_lbl_b.size.width.0 <= m_tr_b.origin.x.0 + 0.5
                && m_tr_b.origin.x.0 + m_tr_b.size.width.0
                    <= m_row_b.origin.x.0 + m_row_b.size.width.0 + 0.5
                && m_row_b.origin.x.0 + m_row_b.size.width.0 <= 320.5,
            "Mobile 320px·130% Bottom Sheet long CJK Text node must truncate strictly left of 1/4 ✓ trailing slot (row={:?}, lbl={:?}, trailing={:?})",
            m_row_b,
            m_lbl_b,
            m_tr_b
        );
    }

    #[test]
    fn workspace_labels_combobox_create_filter_batch_manager_and_mobile() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        // 1. Desktop: legacy non-preset label removal (case-insensitive), inline create with tone,
        //    8/8 cap enforcement, label filter, batch labeling, Create Issue + fix/ branch linkage,
        //    and Workspace Labels Manager CRUD (rename cascade + centered delete confirm).
        #[component]
        fn DesktopLabelsFlowProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("workspace_desktop_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 1360.0,
                is_touch: false,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(860.0);
            issues_api::hydrate_issues(store, false);

            // Inject a legacy non-preset lowercase label (`legacy-tag`) onto the first active issue
            // and verify case-insensitive removal works seamlessly.
            let first_id = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.status != ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
                    .expect("active issue exists")
            });
            let second_id = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .filter(|i| i.status != ISSUE_STATUS_TRIAGE && i.id != first_id)
                    .map(|i| i.id)
                    .next()
                    .expect("second active issue exists")
            });
            store.issues.issues.update(|list| {
                if let Some(i) = list.iter_mut().find(|i| i.id == first_id) {
                    i.labels = vec!["legacy-tag".into(), "security".into()];
                }
            });
            issues_api::sync_workspace_label_counts(store);
            assert!(
                store
                    .issues
                    .workspace_labels
                    .with_untracked(|lbs| lbs.iter().any(|l| l.name == "legacy-tag")),
                "legacy non-preset label must be surfaced into workspace_labels"
            );

            // Case-insensitive toggle removes `legacy-tag` and `security` even with different casing
            issues_api::toggle_issue_label(store, first_id, "LEGACY-TAG");
            issues_api::toggle_issue_label(store, first_id, "Security");
            let after_rm = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == first_id)
                    .map(|i| i.labels.clone())
                    .unwrap()
            });
            assert!(
                after_rm.is_empty(),
                "case-insensitive toggle must cleanly remove legacy/lowercase labels (got {after_rm:?})"
            );

            // 8/8 cap enforcement: attaching 9 labels caps strictly at 8
            for idx in 1..=9 {
                issues_api::toggle_issue_label(store, first_id, &format!("cap-{idx}"));
            }
            let capped_len = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.id == first_id)
                    .map_or(0, |i| i.labels.len())
            });
            assert_eq!(
                capped_len,
                oarchat_protocol::MAX_LABELS_PER_ISSUE,
                "single issue must strictly enforce 8-label cap"
            );
            // Reset labels on first_id before creating custom label
            issues_api::update_issue_fields(
                store,
                first_id,
                oarchat_protocol::UpdateIssueRequest {
                    labels: Some(vec!["Rust".into()]),
                    ..Default::default()
                },
                false,
            );

            // Inline create custom label `"iOS"` with `"purple"` tone and attach to first_id
            issues_api::create_workspace_label(
                store,
                "iOS".into(),
                "purple".into(),
                "Apple mobile client".into(),
                Some(first_id),
                false,
                Vec::new(),
            );
            let ios_id = store
                .issues
                .workspace_labels
                .with_untracked(|lbs| lbs.iter().find(|l| l.name == "iOS").map(|l| l.id))
                .expect("custom label iOS persisted in catalog");
            assert_eq!(resolved_label_tone(store, "iOS"), "purple");

            // Label filter restricts desktop list strictly to issues tagged `iOS`
            store.issues.active_nav.set(IssuesNavSection::AllIssues);
            store.issues.filter_label.set(Some("iOS".into()));
            let filtered = filter_issues_for_desktop(store);
            assert_eq!(filtered.len(), 1);
            assert_eq!(filtered[0].id, first_id);

            // Workspace Labels Manager rename (`iOS` -> `iOS-App`) atomically cascades to issues & filter!
            issues_api::update_workspace_label(
                store,
                ios_id,
                Some("iOS-App".into()),
                Some("green".into()),
                None,
            );
            assert_eq!(
                store.issues.filter_label.get_untracked().as_deref(),
                Some("iOS-App"),
                "renaming active filtered label must cascade to filter_label"
            );
            assert_eq!(resolved_label_tone(store, "iOS-App"), "green");
            assert!(
                store.issues.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == first_id)
                        .is_some_and(|i| i.labels.iter().any(|l| l == "iOS-App"))
                }),
                "renaming workspace label must cascade to all linked issues"
            );

            // Batch label toggle adds `Perf` across both first_id & second_id, then removes cleanly
            issues_api::toggle_batch_label(store, vec![first_id, second_id], "Perf");
            let both_have_perf = store.issues.issues.with_untracked(|list| {
                [first_id, second_id].iter().all(|tid| {
                    list.iter()
                        .find(|i| i.id == *tid)
                        .is_some_and(|i| i.labels.iter().any(|l| l.eq_ignore_ascii_case("perf")))
                })
            });
            assert!(
                both_have_perf,
                "batch label toggle must add label across all selected issues"
            );

            // Delete workspace label cascades cleanly from catalog, issues & active filter
            issues_api::delete_workspace_label(store, ios_id);
            assert!(
                store.issues.filter_label.get_untracked().is_none(),
                "deleting active filtered label must clear filter_label"
            );
            assert!(
                store.issues.issues.with_untracked(|list| {
                    list.iter()
                        .find(|i| i.id == first_id)
                        .is_some_and(|i| !i.labels.iter().any(|l| l == "iOS-App"))
                }),
                "deleting workspace label must strip it from linked issues"
            );

            // Create Issue with `bug` draft label -> generates `fix/` Git branch & persists label!
            store.issues.prepare_create_draft(
                "Fix reconnect label sync".into(),
                String::new(),
                ISSUE_STATUS_TODO,
                ISSUE_PRIORITY_HIGH,
                None,
                None,
                None,
                None,
                None,
                false,
            );
            issues_api::toggle_draft_label(store, "bug");
            issues_api::submit_create_issue(store);
            let created_ok = store.issues.issues.with_untracked(|list| {
                list.iter().any(|i| {
                    i.title == "Fix reconnect label sync"
                        && i.labels.iter().any(|l| l == "bug")
                        && i.git_branch.starts_with("fix/")
                })
            });
            assert!(
                created_ok,
                "creating issue with `bug` label must persist label and generate `fix/` Git branch"
            );

            // Non-triage workspace filters (`filter_label`, `filter_mine_only`, `priority = high`)
            // MUST NEVER silently hide Triage items when switching to Triage (zero phantom filters!).
            let triage_total = store.issues.triage_count() as usize;
            assert!(triage_total > 0, "fixture has active triage items");
            batch(|| {
                store.issues.active_nav.set(IssuesNavSection::Triage);
                store
                    .issues
                    .filter_label
                    .set(Some("nonexistent-tag".into()));
                store.issues.filter_mine_only.set(true);
                store
                    .issues
                    .filter_priority
                    .set(Some(ISSUE_PRIORITY_HIGH.into()));
            });
            assert_eq!(
                filter_issues_for_desktop(store).len(),
                triage_total,
                "Desktop Triage must ignore non-triage workspace filters (label/mine/high) so items never vanish"
            );
            assert_eq!(
                filter_triage_issues_for_mobile(store).len(),
                triage_total,
                "Mobile Triage must ignore non-triage workspace priority=high filter"
            );
            batch(|| {
                store.issues.active_nav.set(IssuesNavSection::AllIssues);
                store.issues.filter_label.set(None);
                store.issues.filter_mine_only.set(false);
                store.issues.filter_priority.set(None);
            });

            // Mount real Desktop sidebar + main island + overlays for UI interaction tests
            store.issues.select_issue(first_id, true);
            store.issues.close_modal();
            view()
                .size_full()
                .relative()
                .flex_row()
                .child(desktop::issues_desktop_canvas_sidebar(
                    store,
                    desktop::IssuesSidebarMount::DockedCanvas(0.0),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .child(desktop::issues_desktop_island_body(store)),
                )
                .child(dialogs::render_issues_overlays(store))
        }

        let mut dcfg = EngineConfig::new(windowed_root::<DesktopLabelsFlowProbe>());
        dcfg.viewport = Size::new(Points(1360.0), Points(860.0));
        let mut dapp = Headless::start(dcfg).expect("start DesktopLabelsFlowProbe");
        dapp.wait_for("id:issues-filter-label")
            .expect("Desktop filter bar mounts Label filter chip");
        dapp.wait_for("id:issues-labels-manager-btn")
            .expect("Desktop sidebar footer mounts Workspace Labels entry");
        dapp.press("id:issues-filter-label")
            .expect("open Label filter popover");
        dapp.wait_for("id:issues-filter-label-menu")
            .expect("Label filter dropdown mounted");
        dapp.press("id:issues-filter-lbl-all")
            .expect("close Label filter dropdown");

        // Clicking standalone `×` on a Right Inspector label chip removes it WITHOUT opening the popover!
        dapp.wait_for("id:issues-insp-rm-lbl-Perf")
            .expect("Right Inspector mounts removable Perf label chip");
        dapp.press("id:issues-insp-rm-lbl-Perf")
            .expect("click standalone x on Inspector Perf label chip");
        assert!(
            dapp.screen()
                .layout("id:issues-labels-menu")
                .expect("query labels menu after chip x")
                .is_none(),
            "clicking x on an Inspector label chip must remove ONLY that label without opening popover"
        );
        assert!(
            dapp.screen()
                .layout("id:issues-insp-rm-lbl-Perf")
                .expect("query removed Perf chip")
                .is_none(),
            "clicking x on Perf label chip must remove it immediately"
        );

        // Open Inspector Labels Combobox -> search -> inline create card appears
        dapp.press("id:issues-prop-labels")
            .expect("open Inspector Labels Combobox");
        dapp.wait_for("id:issues-labels-menu")
            .expect("Labels Combobox mounted");
        dapp.wait_for("id:issues-labels-cap")
            .expect("Labels 8/8 cap pill mounted");
        dapp.press("id:issues-labels-open-manager")
            .expect("open Workspace Labels Manager from combobox footer");
        dapp.wait_for("id:issues-labels-manager-dialog")
            .expect("Workspace Labels Manager dialog mounted");
        dapp.press("id:issues-labels-mgr-close")
            .expect("close Workspace Labels Manager");

        // Open Create Issue dialog -> verify Labels chip + live Git branch preview mount cleanly
        dapp.press("id:issues-new-btn")
            .expect("open Create Issue dialog");
        dapp.wait_for("id:issues-draft-labels")
            .expect("Create Issue dialog mounts Labels selector pill");
        dapp.wait_for("id:issues-create-branch-preview")
            .expect("Create Issue dialog mounts Auto Git Branch Preview");

        // 2. Mobile (390x844): Label Filter Bottom Sheet + Searchable Multi-Select Labels Sheet
        #[component]
        fn MobileLabelsFlowProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);
            store
                .issues
                .mobile_tab
                .set(crate::issues_state::MobileIssuesTab::AllIssues);
            let first_id = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.status != ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
                    .expect("mobile active issue exists")
            });
            store.issues.selected_issue_id.set(Some(first_id));
            view()
                .size_full()
                .relative()
                .flex_col()
                .child(issues_mobile_list_screen(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut mcfg = EngineConfig::new(windowed_root::<MobileLabelsFlowProbe>());
        mcfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut mapp = Headless::start(mcfg).expect("start MobileLabelsFlowProbe");
        mapp.wait_for("id:issues-m-filter-label")
            .expect("Mobile AllIssues mounts Label filter pill");
        mapp.press("id:issues-m-filter-label")
            .expect("open Mobile Label Filter Bottom Sheet");
        mapp.wait_for("id:issues-mobile-label-filter-sheet")
            .expect("Mobile Label Filter Bottom Sheet mounted");
        mapp.press("id:issues-m-filter-lbl-all")
            .expect("select All Labels and close sheet");

        // 3. Mobile Detail Labels Bottom Sheet: open, search + inline create custom label,
        //    and verify Guest RBAC blocks workspace label creation!
        #[component]
        fn MobileLabelsSheetAndGuestProbe() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("mobile_hub_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            store.viewport.set(oarchat_ui::ViewportProfile {
                width: 390.0,
                is_touch: true,
                text_scale: 1.0,
                reduce_motion: true,
                chrome: oarchat_ui::WindowChromeInsets::default(),
            });
            store.viewport_height.set(844.0);
            issues_api::hydrate_issues(store, false);

            // Guest RBAC: guest cannot create workspace labels
            if let Some(me_id) = store.current_user_id.get_untracked() {
                let prev = store
                    .members
                    .with_untracked(|ms| ms.iter().find(|m| m.id == me_id).map(|m| m.role.clone()));
                store.members.update(|ms| {
                    if let Some(m) = ms.iter_mut().find(|m| m.id == me_id) {
                        m.role = "guest".into();
                    }
                });
                issues_api::create_workspace_label(
                    store,
                    "ForbiddenGuestTag".into(),
                    "red".into(),
                    String::new(),
                    None,
                    false,
                    Vec::new(),
                );
                assert!(
                    store.issues.workspace_labels.with_untracked(|lbs| {
                        !lbs.iter().any(|l| l.name == "ForbiddenGuestTag")
                    }),
                    "Guest must be blocked from creating workspace labels"
                );
                if let Some(orig) = prev {
                    store.members.update(|ms| {
                        if let Some(m) = ms.iter_mut().find(|m| m.id == me_id) {
                            m.role = orig;
                        }
                    });
                }
            }

            let first_id = store.issues.issues.with_untracked(|list| {
                list.iter()
                    .find(|i| i.status != ISSUE_STATUS_TRIAGE)
                    .map(|i| i.id)
                    .expect("mobile detail issue exists")
            });
            store.issues.selected_issue_id.set(Some(first_id));
            store.issues.mobile_detail_open.set(true);
            store.issues.label_picker_query.set("MobileUX".into());
            view()
                .size_full()
                .relative()
                .flex_col()
                .child(issues_mobile_detail_screen(store))
                .child(dialogs::render_issues_overlays(store))
        }

        let mut mscfg = EngineConfig::new(windowed_root::<MobileLabelsSheetAndGuestProbe>());
        mscfg.viewport = Size::new(Points(390.0), Points(844.0));
        let mut msapp = Headless::start(mscfg).expect("start MobileLabelsSheetAndGuestProbe");
        msapp
            .wait_for("id:issues-m-pill-labels")
            .expect("Mobile Detail Labels trigger mounted");
        msapp
            .press("id:issues-m-pill-labels")
            .expect("open Mobile Labels Bottom Sheet");
        msapp
            .wait_for("id:issues-mobile-labels-sheet")
            .expect("Mobile Labels Bottom Sheet mounted");
        msapp
            .wait_for("id:issues-m-labels-search")
            .expect("Mobile Labels search input mounted");
        msapp
            .type_text("id:issues-m-labels-search", "MobileUX")
            .expect("type custom label query on mobile");
        msapp
            .wait_for("id:issues-m-labels-inline-create")
            .expect("Mobile inline create label card mounted");
        msapp
            .press("id:issues-m-labels-create-submit")
            .expect("create and attach custom label on mobile");
        msapp
            .wait_for("id:issues-sheet-lbl-MobileUX")
            .expect("newly created MobileUX label immediately pinned in Selected group");
        let sheet_b = msapp
            .screen()
            .layout("id:issues-mobile-labels-sheet")
            .expect("query mobile labels sheet")
            .expect("mobile labels sheet laid out")
            .bounds;
        assert!(
            sheet_b.origin.x.0 >= -0.5 && sheet_b.origin.x.0 + sheet_b.size.width.0 <= 390.5,
            "Mobile Labels Bottom Sheet must stay strictly within 390px viewport (got {sheet_b:?})"
        );
        // Open Workspace Labels Manager from Mobile Bottom Sheet -> verify 2-row compact layout fits <= 390px!
        msapp
            .press("id:issues-m-sheet-manage-labels")
            .expect("open Workspace Labels Manager on 390px mobile");
        msapp
            .wait_for("id:issues-labels-manager-dialog")
            .expect("Workspace Labels Manager dialog mounted on mobile");
        msapp
            .wait_for("id:issues-mgr-row-MobileUX")
            .expect("MobileUX row rendered inside mobile Workspace Labels Manager");
        let mgr_row_b = msapp
            .screen()
            .layout("id:issues-mgr-row-MobileUX")
            .expect("query mobile mgr row")
            .expect("mobile mgr row laid out")
            .bounds;
        assert!(
            mgr_row_b.origin.x.0 >= -0.5 && mgr_row_b.origin.x.0 + mgr_row_b.size.width.0 <= 390.5,
            "Mobile Workspace Labels Manager row must fit strictly inside 390px viewport (got {mgr_row_b:?})"
        );
    }

    #[test]
    fn issues_regression_subtask_modal_guest_isolation_and_draft_sync() {
        #[component]
        fn IssuesRegressionProbe() -> impl IntoElement {
            use crate::{IssuesModal, RightPanel};
            use oarchat_ui::ViewportProfile;

            let store = ClientStore::init_with_fixture(Some("chat_en"));
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                reduce_motion: true,
                ..Default::default()
            });
            let ws_id = store.active_workspace_id.get_untracked();
            let ch_id = store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| !c.is_direct()).map(|c| c.id))
                .expect("fixture channel");
            issues_api::hydrate_issues(store, true);

            // 1. Delete subtask closes ConfirmDeleteSubtask modal.
            let target_issue_id = store
                .issues
                .issues
                .with_untracked(|l| l.iter().find(|i| i.channel_id == Some(ch_id)).map(|i| i.id))
                .expect("channel issue");
            issues_api::add_subtask(store, target_issue_id, "Temp subtask".into());
            let sub_id = store
                .issues
                .issues
                .with_untracked(|l| {
                    l.iter()
                        .find(|i| i.id == target_issue_id)
                        .and_then(|i| i.subtasks.last().map(|s| s.id))
                })
                .expect("added subtask");
            store.issues.modal.set(IssuesModal::ConfirmDeleteSubtask {
                issue_id: target_issue_id,
                subtask_id: sub_id,
                title: "Temp subtask".into(),
            });
            issues_api::delete_subtask(store, target_issue_id, sub_id);
            assert_eq!(
                store.issues.modal.get_untracked(),
                IssuesModal::None,
                "delete_subtask must close ConfirmDeleteSubtask modal"
            );

            // 2. Cold-start hydrate syncs non-dirty inspector_title_draft for pre-selected issue.
            store.issues.select_issue(target_issue_id, true);
            store.issues.inspector_title_draft.set(String::new());
            issues_api::hydrate_issues(store, true);
            let expected_title = store
                .issues
                .issues
                .with_untracked(|l| {
                    l.iter()
                        .find(|i| i.id == target_issue_id)
                        .map(|i| i.title.clone())
                })
                .unwrap_or_default();
            assert!(
                !expected_title.is_empty()
                    && store.issues.inspector_title_draft.get_untracked() == expected_title,
                "hydrate_issues must populate non-dirty inspector_title_draft"
            );

            // 3. Guest downgrade clears cycles / selected_cycle_id / drafts and exits restricted Apps view.
            store.rail_view.set(RailView::Apps);
            store.active_workspace_app.set(Some(WorkspaceAppId::Issues));
            store.issues.active_nav.set(IssuesNavSection::ActiveCycle);
            store.issues.selected_cycle_id.set(Some(Uuid::new_v4()));
            store.issues.draft_title.set("Secret draft".into());
            store.scrub_restricted_cards_for_guest_downgrade(ws_id);
            assert!(
                store.issues.cycles.with_untracked(Vec::is_empty),
                "guest downgrade must clear workspace cycles"
            );
            assert!(
                store.issues.selected_cycle_id.get_untracked().is_none(),
                "guest downgrade must clear selected_cycle_id"
            );
            assert!(
                store.issues.draft_title.get_untracked().is_empty(),
                "guest downgrade must clear draft_title"
            );
            assert_eq!(
                store.rail_view.get_untracked(),
                RailView::Home,
                "guest downgrade from restricted RailView::Apps must return to RailView::Home"
            );

            // 4. Mobile open_guest_channel_issue clears RightPanel (Thread/Pinned) so detail isn't occluded.
            let me_id = store.current_user_id.get_untracked();
            store.members.update(|ms| {
                for m in ms.iter_mut() {
                    if Some(m.id) == me_id {
                        m.role = "guest".into();
                    }
                }
            });
            store.workspaces.update(|ws| {
                for w in ws.iter_mut() {
                    if w.id == ws_id {
                        w.role = "guest".into();
                    }
                }
            });
            assert!(
                store.is_workspace_guest() && store.is_workspace_guest_untracked(),
                "fixture user must be recognized as workspace guest"
            );
            issues_api::hydrate_issues(store, true);
            assert!(
                store.issues.cycles.with_untracked(Vec::is_empty),
                "offline guest hydrate must not expose workspace cycles"
            );
            store.viewport.set(ViewportProfile {
                width: 390.0,
                is_touch: true,
                reduce_motion: true,
                ..Default::default()
            });
            store.right_panel.set(RightPanel::Thread);
            store.open_guest_channel_issue(ch_id, target_issue_id);
            assert_eq!(
                store.right_panel.get_untracked(),
                RightPanel::None,
                "mobile open_guest_channel_issue must close right_panel so IssuesDetail is visible"
            );

            // 5. Desktop Guest sidebar hides global views + App Switcher, and gates ActiveCycle.
            store.viewport.set(ViewportProfile {
                width: 1280.0,
                is_touch: false,
                reduce_motion: true,
                ..Default::default()
            });
            store.issues.active_nav.set(IssuesNavSection::ActiveCycle);
            view()
                .size_full()
                .flex_row()
                .child(desktop::issues_desktop_canvas_sidebar(
                    store,
                    desktop::IssuesSidebarMount::DockedCanvas(0.0),
                ))
                .child(
                    view()
                        .flex_1()
                        .min_w(px(0.0))
                        .h_full()
                        .child(desktop::issues_desktop_island_body(store)),
                )
        }

        let mut cfg = EngineConfig::new(windowed_root::<IssuesRegressionProbe>());
        cfg.viewport = Size::new(Points(1280.0), Points(820.0));
        let mut app = Headless::start(cfg).expect("start IssuesRegressionProbe");
        app.wait_for("id:issues-guest-rbac-gate")
            .expect("Desktop Guest on ActiveCycle must hit RBAC gate");
        for hidden_id in [
            "id:apps-switcher-btn",
            "id:issues-nav-triage",
            "id:issues-nav-mine",
            "id:issues-nav-all",
            "id:issues-nav-cycle",
            "id:issues-nav-projects",
        ] {
            assert!(
                app.screen()
                    .layout(hidden_id)
                    .expect("query hidden guest nav id")
                    .is_none(),
                "Desktop Guest sidebar must hide {hidden_id}"
            );
        }
    }
}
