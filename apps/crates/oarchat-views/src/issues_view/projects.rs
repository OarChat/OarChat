//! Native Projects & Roadmap Views (Desktop Timeline/List, Mobile Monthly Roadmap,
//! Shared Create/Edit Project Dialog & Mobile Actions Bottom Sheet) for OarChat Issues.
//!
//! Quiet Precision v5.0 & Security Invariants:
//! - Projects ARE roadmap units (zero duplicate tables): adding start/target dates places a
//!   project automatically on Desktop's 4-month Gantt Timeline & Mobile's Monthly Milestones.
//! - Lead defaults strictly to `None` (Unassigned), never auto-assigning the creator.
//! - E2EE Notebook picker strictly lists shared channel notes only (Zero-Peek privacy).
//! - At most one `V::Primary` CTA per viewport/modal; Delete gates behind centered confirm dialog.
//! - Every `scroll()` chains `.bounces(false)`.

use crate::issues_api;
use crate::issues_state::{
    IssuesModal, IssuesNavSection, IssuesPopover, IssuesProjectsViewMode, MobileIssuesTab,
    MobileProjectsViewMode, is_issue_active_triage,
};
use crate::issues_view::dialogs::render_anchored_issues_menu;
use crate::issues_view::jump_to_channel;
use crate::row_hover_wash;
use crate::state::{ClientStore, RailView};
use chrono::{Datelike, Duration, NaiveDate, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{
    ALL_ISSUE_PROJECT_STATUSES, ISSUE_PROJECT_STATUS_COMPLETED, ISSUE_PROJECT_STATUS_IN_PROGRESS,
    ISSUE_PROJECT_STATUS_NEAR_LAUNCH, ISSUE_PROJECT_STATUS_PAUSED, ISSUE_PROJECT_STATUS_PLANNED,
    ISSUE_STATUS_TRIAGE, IssueProjectDto,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, OarChatButtonVariant as V,
    OarChatDialogIconTone, OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, ViewportProfile, oarchat_action_button,
    oarchat_bottom_sheet_overlay, oarchat_button, oarchat_dashed_ring, oarchat_dialog_esc_hint,
    oarchat_dialog_field, oarchat_input, oarchat_progress_ring, oarchat_rich_dialog_reactive,
    oarchat_textarea, tide_icon, ui_card, ui_col, ui_heading, ui_icon_btn, ui_pressable, ui_row,
    ui_txt,
};
use std::collections::BTreeMap;
use uuid::Uuid;

// =========================================================================
// ROADMAP DATE & TIMELINE MATH (Pure & Unit-Tested)
// =========================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoadmapMonth {
    pub year: i32,
    pub month: u32,
    pub key: String,
    pub quarter: String,
    pub is_current: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RoadmapWindow {
    pub start: NaiveDate,
    pub end_exclusive: NaiveDate,
    pub today: NaiveDate,
    pub today_frac: Option<f32>,
    pub months: Vec<RoadmapMonth>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RoadmapTrackItem {
    Bar {
        left_frac: f32,
        width_frac: f32,
        label: String,
    },
    OffWindowBefore {
        label: String,
        target_offset: i32,
    },
    OffWindowAfter {
        label: String,
        target_offset: i32,
    },
    Unscheduled,
}

fn add_months_signed(year: i32, month: u32, delta: i32) -> (i32, u32) {
    let total = (year as i64) * 12 + (month as i64 - 1) + (delta as i64);
    let y = total.div_euclid(12) as i32;
    let m = total.rem_euclid(12) as u32 + 1;
    (y, m)
}

fn month_diff(from: NaiveDate, to: NaiveDate) -> i32 {
    (to.year() - from.year()) * 12 + (to.month() as i32 - from.month() as i32)
}

fn quarter_of_month(month: u32) -> u32 {
    (month - 1) / 3 + 1
}

fn last_day_of_month(year: i32, month: u32) -> NaiveDate {
    let (ny, nm) = add_months_signed(year, month, 1);
    NaiveDate::from_ymd_opt(ny, nm, 1)
        .and_then(|d| d.pred_opt())
        .unwrap_or_else(|| NaiveDate::from_ymd_opt(year, month, 28).unwrap())
}

pub fn quick_end_of_month(today: NaiveDate) -> String {
    last_day_of_month(today.year(), today.month())
        .format("%Y-%m-%d")
        .to_string()
}

pub fn quick_end_of_next_month(today: NaiveDate) -> String {
    let (ny, nm) = add_months_signed(today.year(), today.month(), 1);
    last_day_of_month(ny, nm).format("%Y-%m-%d").to_string()
}

pub fn quick_end_of_quarter(today: NaiveDate) -> String {
    let q_end_month = quarter_of_month(today.month()) * 3;
    last_day_of_month(today.year(), q_end_month)
        .format("%Y-%m-%d")
        .to_string()
}

pub fn build_roadmap_window_with_offset(today: NaiveDate, month_offset: i32) -> RoadmapWindow {
    let (sy, sm) = add_months_signed(today.year(), today.month(), month_offset);
    let start = NaiveDate::from_ymd_opt(sy, sm, 1).unwrap_or(today);
    let (ey, em) = add_months_signed(sy, sm, 4);
    let end_exclusive =
        NaiveDate::from_ymd_opt(ey, em, 1).unwrap_or_else(|| start + Duration::days(120));
    let total_days = (end_exclusive - start).num_days().max(1) as f32;
    let today_frac = if today >= start && today < end_exclusive {
        let today_days = (today - start).num_days().max(0) as f32;
        Some((today_days / total_days).clamp(0.01, 0.99))
    } else {
        None
    };

    let mut months = Vec::with_capacity(4);
    for idx in 0..4i32 {
        let (y, m) = add_months_signed(sy, sm, idx);
        months.push(RoadmapMonth {
            year: y,
            month: m,
            key: format!("{y:04}-{m:02}"),
            quarter: format!("Q{}", quarter_of_month(m)),
            is_current: y == today.year() && m == today.month(),
        });
    }
    RoadmapWindow {
        start,
        end_exclusive,
        today,
        today_frac,
        months,
    }
}

pub fn build_roadmap_window(today: NaiveDate) -> RoadmapWindow {
    build_roadmap_window_with_offset(today, 0)
}

fn parse_iso_date(raw: Option<&str>) -> Option<NaiveDate> {
    raw.map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").ok())
}

pub fn format_compact_date_range(start: Option<&str>, target: Option<&str>) -> String {
    match (parse_iso_date(start), parse_iso_date(target)) {
        (Some(s), Some(t)) => {
            if s.year() == t.year() && s.month() == t.month() {
                format!("{}/{}-{}", s.month(), s.day(), t.day())
            } else {
                format!("{}/{}-{}/{}", s.month(), s.day(), t.month(), t.day())
            }
        }
        (Some(s), None) => format!("{}/{}...", s.month(), s.day()),
        (None, Some(t)) => format!("-> {}/{}", t.month(), t.day()),
        (None, None) => String::new(),
    }
}

pub fn format_full_date_range(start: Option<&str>, target: Option<&str>) -> Option<String> {
    match (parse_iso_date(start), parse_iso_date(target)) {
        (Some(s), Some(t)) => Some(format!(
            "{} -> {}",
            s.format("%Y-%m-%d"),
            t.format("%Y-%m-%d")
        )),
        (Some(s), None) => Some(format!("{} ->", s.format("%Y-%m-%d"))),
        (None, Some(t)) => Some(t.format("%Y-%m-%d").to_string()),
        (None, None) => None,
    }
}

/// Classifies how a project should appear inside the visible 4-month `window`:
/// - `Bar` when overlapping the window (clamped cleanly to window bounds)
/// - `OffWindowBefore` / `OffWindowAfter` with exact `target_offset` so clicking jumps to it
/// - `Unscheduled` when neither `start_date` nor `target_date` is set
pub fn classify_project_track_item(
    window: &RoadmapWindow,
    proj: &IssueProjectDto,
) -> RoadmapTrackItem {
    let start_opt = parse_iso_date(proj.start_date.as_deref());
    let target_opt = parse_iso_date(proj.target_date.as_deref());
    let (eff_start, eff_end) = match (start_opt, target_opt) {
        (Some(s), Some(t)) => (s, t.max(s)),
        (None, Some(t)) => (t - Duration::days(21), t),
        (Some(s), None) => (s, s + Duration::days(21)),
        (None, None) => return RoadmapTrackItem::Unscheduled,
    };

    let label = format_compact_date_range(proj.start_date.as_deref(), proj.target_date.as_deref());
    let jump_offset = month_diff(window.today, eff_start);
    if eff_end < window.start {
        return RoadmapTrackItem::OffWindowBefore {
            label,
            target_offset: jump_offset,
        };
    }
    if eff_start >= window.end_exclusive {
        return RoadmapTrackItem::OffWindowAfter {
            label,
            target_offset: jump_offset,
        };
    }

    let total_days = (window.end_exclusive - window.start).num_days().max(1) as f32;
    let raw_left = (eff_start - window.start).num_days() as f32 / total_days;
    let raw_right = ((eff_end - window.start).num_days() + 1) as f32 / total_days;

    let clamped_left = raw_left.clamp(0.005, 0.74);
    let clamped_right = raw_right.clamp(clamped_left + 0.20, 0.992);
    let width = (clamped_right - clamped_left).clamp(0.20, 0.992 - clamped_left);

    RoadmapTrackItem::Bar {
        left_frac: clamped_left,
        width_frac: width,
        label,
    }
}

// =========================================================================
// INTERACTIVE CALENDAR DATE PICKER (Desktop Anchored Popover & Mobile Inline)
// =========================================================================

/// Builds a 42-day (6-week, Monday-first) calendar grid for `(year, month)`.
/// Each entry is `(date, is_in_requested_month)`.
pub fn build_calendar_month_grid(year: i32, month: u32) -> Vec<(NaiveDate, bool)> {
    let first = NaiveDate::from_ymd_opt(year, month, 1).unwrap_or_else(|| Utc::now().date_naive());
    let lead = first.weekday().num_days_from_monday() as i64;
    let grid_start = first - Duration::days(lead);
    (0..42i64)
        .map(|offset| {
            let d = grid_start + Duration::days(offset);
            (d, d.year() == year && d.month() == month)
        })
        .collect()
}

fn sync_calendar_month_for_field(store: ClientStore, is_start: bool) {
    let st = store.issues;
    let primary_raw = if is_start {
        st.draft_project_start_date.get_untracked()
    } else {
        st.draft_project_target_date.get_untracked()
    };
    let partner_raw = if is_start {
        st.draft_project_target_date.get_untracked()
    } else {
        st.draft_project_start_date.get_untracked()
    };
    let focus = parse_iso_date(Some(&primary_raw))
        .or_else(|| parse_iso_date(Some(&partner_raw)))
        .unwrap_or_else(|| Utc::now().date_naive());
    batch(|| {
        st.project_cal_year.set(focus.year());
        st.project_cal_month.set(focus.month());
    });
}

/// Applies a calendar-picked date and automatically keeps `start_date <= target_date` valid.
pub fn apply_picked_project_date(store: ClientStore, is_start: bool, picked: NaiveDate) {
    let st = store.issues;
    let iso = picked.format("%Y-%m-%d").to_string();
    batch(|| {
        if is_start {
            st.draft_project_start_date.set(iso.clone());
            if let Some(existing_target) =
                parse_iso_date(Some(&st.draft_project_target_date.get_untracked()))
                && picked > existing_target
            {
                st.draft_project_target_date.set(iso);
            }
        } else {
            st.draft_project_target_date.set(iso.clone());
            if let Some(existing_start) =
                parse_iso_date(Some(&st.draft_project_start_date.get_untracked()))
                && picked < existing_start
            {
                st.draft_project_start_date.set(iso);
            }
        }
        st.draft_project_date_error.set(None);
    });
}

pub fn render_project_calendar_card(
    store: ClientStore,
    is_start: bool,
    inline_mobile: bool,
    mobile_cal_sig: Option<Signal<Option<bool>>>,
) -> View {
    let st = store.issues;
    let today = Utc::now().date_naive();

    let close_picker = move || {
        if let Some(sig) = mobile_cal_sig {
            sig.set(None);
        } else {
            st.dismiss_popovers();
        }
    };

    let card_body = dynamic(move || {
        let year = st.project_cal_year.get();
        let month = st.project_cal_month.get();
        let start_d = parse_iso_date(Some(&st.draft_project_start_date.get()));
        let target_d = parse_iso_date(Some(&st.draft_project_target_date.get()));
        let selected_d = if is_start { start_d } else { target_d };
        let partner_d = if is_start { target_d } else { start_d };
        let cells = build_calendar_month_grid(year, month);

        let nav_hdr = ui_row(6.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(
                ui_pressable("issues-cal-prev", move || {
                    let (ny, nm) = add_months_signed(
                        st.project_cal_year.get_untracked(),
                        st.project_cal_month.get_untracked(),
                        -1,
                    );
                    batch(|| {
                        st.project_cal_year.set(ny);
                        st.project_cal_month.set(nm);
                    });
                })
                .w(px(if inline_mobile { 34.0 } else { 28.0 }))
                .h(px(if inline_mobile { 34.0 } else { 28.0 }))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_center()
                .child(tide_icon(I::ChevronLeft, 14.0, P::ink2())),
            )
            .child(
                text(format!("{year:04}-{month:02}"))
                    .font_family(F::MONO)
                    .text_size(px(T::CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(P::ink()),
            )
            .child(
                ui_pressable("issues-cal-next", move || {
                    let (ny, nm) = add_months_signed(
                        st.project_cal_year.get_untracked(),
                        st.project_cal_month.get_untracked(),
                        1,
                    );
                    batch(|| {
                        st.project_cal_year.set(ny);
                        st.project_cal_month.set(nm);
                    });
                })
                .w(px(if inline_mobile { 34.0 } else { 28.0 }))
                .h(px(if inline_mobile { 34.0 } else { 28.0 }))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_center()
                .child(tide_icon(I::ChevronRight, 14.0, P::ink2())),
            );

        let wk_keys = [
            "issuesCalMon",
            "issuesCalTue",
            "issuesCalWed",
            "issuesCalThu",
            "issuesCalFri",
            "issuesCalSat",
            "issuesCalSun",
        ];
        let mut wk_row = ui_row(2.0).w_full().items_center();
        for k in wk_keys {
            wk_row = wk_row.child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(22.0))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(store.tr(k), T::MICRO, FontWeight::MEDIUM, P::ink3())),
            );
        }

        let cell_h = if inline_mobile { 34.0 } else { 30.0 };
        let mut grid = ui_col(2.0).w_full();
        for week in cells.chunks(7) {
            let mut row = ui_row(2.0).w_full().items_center();
            for &(day, in_month) in week {
                let is_sel = selected_d == Some(day);
                let is_partner = partner_d == Some(day) && !is_sel;
                let in_range = match (start_d, target_d) {
                    (Some(s), Some(t)) if s <= t => day > s && day < t,
                    _ => false,
                };
                let is_today = day == today;
                let bg = if is_sel {
                    P::brand_surface()
                } else if is_partner || in_range {
                    P::accent_soft()
                } else {
                    P::transparent()
                };
                let border = if is_sel {
                    P::brand_surface()
                } else if is_partner || is_today {
                    P::accent_border()
                } else {
                    P::transparent()
                };
                let fg = if is_sel {
                    P::on_brand()
                } else if is_partner {
                    P::accent()
                } else if in_month {
                    P::ink()
                } else {
                    P::ink4()
                };
                let iso_id = day.format("%Y-%m-%d").to_string();
                row = row.child(
                    ui_pressable(&format!("issues-cal-day-{iso_id}"), move || {
                        apply_picked_project_date(store, is_start, day);
                        close_picker();
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(cell_h))
                    .rounded(px(R::SM))
                    .bg(bg)
                    .border_1()
                    .border_color(border)
                    .hover(move |s| {
                        s.bg(if is_sel {
                            P::brand_surface()
                        } else {
                            P::subtle()
                        })
                    })
                    .items_center()
                    .justify_center()
                    .child(
                        text(day.day().to_string())
                            .font_family(F::MONO)
                            .text_size(px(if inline_mobile { 12.0 } else { 11.5 }))
                            .font_weight(if is_sel || is_partner || is_today {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            })
                            .text_color(fg),
                    ),
                );
            }
            grid = grid.child(row);
        }

        let foot = ui_row(8.0)
            .w_full()
            .pt(px(6.0))
            .border_t_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_pressable("issues-cal-pick-today", move || {
                    apply_picked_project_date(store, is_start, today);
                    close_picker();
                })
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(R::SM))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::transparent())
                .hover(|s| s.border_color(P::accent_border()))
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.tr("issuesProjectToday"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )),
            )
            .child(
                ui_pressable("issues-cal-clear", move || {
                    if is_start {
                        st.draft_project_start_date.set(String::new());
                    } else {
                        st.draft_project_target_date.set(String::new());
                    }
                    st.draft_project_date_error.set(None);
                    close_picker();
                })
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::subtle()))
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.tr("issuesProjectClearDate"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )),
            );

        ui_col(6.0)
            .w_full()
            .child(nav_hdr)
            .child(wk_row)
            .child(grid)
            .child(foot)
    });

    if inline_mobile {
        ui_col(0.0)
            .test_id("issues-proj-calendar-inline")
            .w_full()
            .p(px(10.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line_strong())
            .child(card_body)
    } else {
        ui_col(0.0)
            .test_id("issues-proj-calendar-popover")
            .w(px(276.0))
            .p(px(10.0))
            .rounded(px(R::LG))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .child(card_body)
    }
}

fn render_date_picker_trigger(
    store: ClientStore,
    id: &str,
    el_ref: Option<&ElementRef>,
    date_sig: Signal<String>,
    is_open: impl Fn() -> bool + Copy + 'static,
    touch: bool,
    on_toggle: impl Fn() + 'static,
) -> View {
    let mut btn = ui_pressable(id, on_toggle)
        .w_full()
        .h(px(if touch { 40.0 } else { 36.0 }))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if is_open() {
                P::accent()
            } else {
                P::line_strong()
            }
        })
        .hover(|s| s.border_color(P::accent_border()))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(6.0))
        .child(
            super::flex_min0(ui_row(7.0).items_center())
                .child(
                    view()
                        .flex_shrink_0()
                        .child(tide_icon(I::Calendar, 13.5, move || {
                            if is_open() { P::accent() } else { P::ink3() }
                        })),
                )
                .child(super::flex_min0(view()).child(dynamic(move || {
                    let raw = date_sig.get();
                    if raw.trim().is_empty() {
                        ui_txt(
                            store.tr("issuesProjectSelectDate"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink4(),
                        )
                        .w_full()
                        .min_w(px(0.0))
                        .truncate()
                    } else {
                        text(raw)
                            .font_family(F::MONO)
                            .text_size(px(T::CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(P::ink())
                            .w_full()
                            .min_w(px(0.0))
                            .truncate()
                    }
                }))),
        )
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::ChevronDown, 12.0, P::ink3())),
        );

    if let Some(r) = el_ref {
        btn = btn.element_ref(r);
    }
    btn
}

// =========================================================================
// STATUS VISUAL HELPERS
// =========================================================================

pub fn project_status_label_key(status: &str) -> &'static str {
    match status {
        ISSUE_PROJECT_STATUS_IN_PROGRESS => "issuesProjectStatusInProgress",
        ISSUE_PROJECT_STATUS_NEAR_LAUNCH => "issuesProjectStatusNearLaunch",
        ISSUE_PROJECT_STATUS_COMPLETED => "issuesProjectStatusCompleted",
        ISSUE_PROJECT_STATUS_PAUSED => "issuesProjectStatusPaused",
        _ => "issuesProjectStatusPlanned",
    }
}

/// Active-first sort rank for Desktop Sidebar & Mobile Navigation Sheet:
/// In Progress -> Near Launch -> Planned -> Paused -> Completed.
pub fn project_sidebar_sort_rank(status: &str) -> u8 {
    match status {
        ISSUE_PROJECT_STATUS_IN_PROGRESS => 0,
        ISSUE_PROJECT_STATUS_NEAR_LAUNCH => 1,
        ISSUE_PROJECT_STATUS_PLANNED => 2,
        ISSUE_PROJECT_STATUS_PAUSED => 3,
        ISSUE_PROJECT_STATUS_COMPLETED => 4,
        _ => 2,
    }
}

/// Returns projects sorted active-first (and by issue volume within the same status tier).
pub fn sorted_sidebar_projects(projects: &[IssueProjectDto]) -> Vec<IssueProjectDto> {
    let mut out = projects.to_vec();
    out.sort_by(|a, b| {
        project_sidebar_sort_rank(&a.status)
            .cmp(&project_sidebar_sort_rank(&b.status))
            .then_with(|| b.issue_count.cmp(&a.issue_count))
            .then_with(|| {
                a.name
                    .to_ascii_lowercase()
                    .cmp(&b.name.to_ascii_lowercase())
            })
    });
    out
}

/// Compact 14pt vector status/progress ring centered inside the unified 16px optical icon slot.
pub fn project_micro_ring(proj: &IssueProjectDto) -> View {
    let (_, _, _, ring_color) = project_status_colors(&proj.status);
    let pct: u8 = if proj.status == ISSUE_PROJECT_STATUS_COMPLETED {
        100
    } else if let Some(p) = (proj.done_count * 100).checked_div(proj.issue_count) {
        p.min(100) as u8
    } else if proj.status == ISSUE_PROJECT_STATUS_IN_PROGRESS
        || proj.status == ISSUE_PROJECT_STATUS_NEAR_LAUNCH
    {
        25
    } else {
        0
    };
    let glyph = if proj.status == ISSUE_PROJECT_STATUS_PLANNED && pct == 0 {
        oarchat_dashed_ring(14.0, P::ink4())
    } else {
        oarchat_progress_ring(pct, 14.0, ring_color, P::well())
    };
    view()
        .w(px(16.0))
        .h(px(16.0))
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .child(glyph)
}

/// Returns `(fg, bg, border, solid_dot)` semantic adaptive palette tokens for a project status.
pub fn project_status_colors(
    status: &str,
) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match status {
        ISSUE_PROJECT_STATUS_IN_PROGRESS => (
            P::accent(),
            P::accent_soft(),
            P::accent_border(),
            P::accent(),
        ),
        ISSUE_PROJECT_STATUS_NEAR_LAUNCH => (
            P::amber_text(),
            P::amber_soft(),
            P::amber_border(),
            P::amber(),
        ),
        ISSUE_PROJECT_STATUS_COMPLETED => (
            P::green_text(),
            P::green_soft(),
            P::green_border(),
            P::green(),
        ),
        ISSUE_PROJECT_STATUS_PAUSED => (P::purple(), P::purple_soft(), P::line(), P::purple()),
        _ => (P::ink2(), P::subtle(), P::line(), P::ink3()),
    }
}

pub fn project_status_pill(store: ClientStore, status: &str) -> View {
    let (fg, bg, border, _) = project_status_colors(status);
    view()
        .flex_shrink_0()
        .h(px(22.0))
        .px(px(8.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .border_1()
        .border_color(border)
        .items_center()
        .justify_center()
        .child(ui_txt(
            store.tr(project_status_label_key(status)),
            T::MICRO,
            FontWeight::SEMIBOLD,
            fg,
        ))
}

fn shared_channel_notes(store: ClientStore) -> Vec<(Uuid, String)> {
    // Zero-Peek privacy invariant: NEVER surface private or locked notes into shared workspace projects.
    store.notebook.notes.with_untracked(|notes| {
        notes
            .iter()
            .filter(|n| {
                n.scope == "channel"
                    && n.channel_id.is_some()
                    && !n.is_locked
                    && n.trashed_at.is_none()
            })
            .map(|n| {
                let title = n.payload.title.trim();
                let label = if title.is_empty() {
                    store.tr("notebookUntitled")
                } else {
                    title.to_string()
                };
                (n.id, label)
            })
            .collect()
    })
}

fn lead_initial(lead_name: Option<&str>) -> String {
    lead_name
        .and_then(|s| s.trim().chars().next())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "-".to_string())
}

// =========================================================================
// DESKTOP PROJECTS & ROADMAP WORKSPACE VIEW
// =========================================================================

pub fn render_desktop_projects_view(store: ClientStore) -> View {
    let st = store.issues;

    let filter_bar = dynamic(move || {
        let cur_filter = st.projects_status_filter.get();
        let vp_w = store.viewport.get().width;
        let choices: [(&str, Option<&'static str>, Option<AdaptiveColor>); 5] = [
            ("issuesProjectsFilterAll", None, None),
            (
                "issuesProjectStatusInProgress",
                Some(ISSUE_PROJECT_STATUS_IN_PROGRESS),
                Some(P::accent()),
            ),
            (
                "issuesProjectStatusNearLaunch",
                Some(ISSUE_PROJECT_STATUS_NEAR_LAUNCH),
                Some(P::amber()),
            ),
            (
                "issuesProjectStatusPlanned",
                Some(ISSUE_PROJECT_STATUS_PLANNED),
                Some(P::ink3()),
            ),
            (
                "issuesProjectStatusCompleted",
                Some(ISSUE_PROJECT_STATUS_COMPLETED),
                Some(P::green()),
            ),
        ];

        let mut pills = ui_row(6.0).items_center().flex_wrap();
        for (lbl_key, val_opt, dot_opt) in choices {
            let active = cur_filter.as_deref() == val_opt;
            let slug = val_opt.unwrap_or("all");
            let mut pill = ui_pressable(&format!("issues-proj-filter-{slug}"), move || {
                st.projects_status_filter.set(val_opt.map(str::to_string));
            })
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .h(px(26.0))
            .px(px(10.0))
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
            });
            if let Some(dot_c) = dot_opt {
                pill = pill.child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(dot_c));
            }
            pill = pill.child(ui_txt(
                store.tr(lbl_key),
                T::MICRO,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if active { P::accent() } else { P::ink2() },
            ));
            pills = pills.child(pill);
        }

        let cur_mode = st.projects_view_mode.get();
        let cur_offset = st.roadmap_month_offset.get();
        let mut right_slot = ui_row(8.0).flex_shrink_0().items_center();
        if vp_w >= 1120.0 {
            right_slot = right_slot.child(ui_txt(
                store.tr("issuesProjectHintClickEdit"),
                T::MICRO,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        }
        if cur_mode == IssuesProjectsViewMode::Timeline {
            right_slot = right_slot.child(
                ui_row(2.0)
                    .test_id("issues-roadmap-window-nav")
                    .p(px(2.0))
                    .rounded(px(R::SM))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .child(
                        ui_pressable("issues-rm-prev-btn", move || {
                            st.roadmap_month_offset.update(|o| *o -= 1);
                        })
                        .w(px(24.0))
                        .h(px(22.0))
                        .rounded(px(R::XS))
                        .hover(|s| s.bg(P::subtle()))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::ChevronLeft, 12.0, P::ink2())),
                    )
                    .child(
                        ui_pressable("issues-rm-today-btn", move || {
                            st.roadmap_month_offset.set(0);
                        })
                        .h(px(22.0))
                        .px(px(8.0))
                        .rounded(px(R::XS))
                        .bg(if cur_offset == 0 {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        })
                        .hover(|s| s.bg(P::subtle()))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.tr("issuesProjectToday"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            if cur_offset == 0 {
                                P::accent()
                            } else {
                                P::ink2()
                            },
                        )),
                    )
                    .child(
                        ui_pressable("issues-rm-next-btn", move || {
                            st.roadmap_month_offset.update(|o| *o += 1);
                        })
                        .w(px(24.0))
                        .h(px(22.0))
                        .rounded(px(R::XS))
                        .hover(|s| s.bg(P::subtle()))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(
                            I::ChevronRight,
                            12.0,
                            P::ink2(),
                        )),
                    ),
            );
        }

        ui_row(10.0)
            .flex_shrink_0()
            .w_full()
            .px(px(18.0))
            .py(px(9.0))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(pills)
            .child(right_slot)
    });

    let content = dynamic(move || {
        let mode = st.projects_view_mode.get();
        let filter_status = st.projects_status_filter.get();
        let all_projects = st.projects.get();
        let vp = store.viewport.get();

        if all_projects.is_empty() {
            return view()
                .flex_1()
                .w_full()
                .items_center()
                .justify_center()
                .p(px(28.0))
                .child(
                    ui_card(24.0, R::LG)
                        .max_w(px(400.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_col(10.0)
                                .items_center()
                                .child(
                                    view()
                                        .w(px(40.0))
                                        .h(px(40.0))
                                        .rounded(px(R::MD))
                                        .bg(P::accent_soft())
                                        .border_1()
                                        .border_color(P::accent_border())
                                        .items_center()
                                        .justify_center()
                                        .child(tide_icon(I::Layers, 18.0, P::accent())),
                                )
                                .child(ui_heading(
                                    store.tr("issuesProjectEmptyTitle"),
                                    T::SUBHEAD,
                                    P::ink(),
                                ))
                                .child(ui_txt(
                                    store.tr("issuesProjectEmptyBody"),
                                    T::CAPTION,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                ))
                                .child(oarchat_button(
                                    "issues-projects-empty-create",
                                    store.tr("issuesNewProject"),
                                    V::Secondary,
                                    vp,
                                    move || {
                                        st.prepare_create_project_draft();
                                        st.modal.set(IssuesModal::CreateProject);
                                    },
                                )),
                        ),
                );
        }

        let items: Vec<IssueProjectDto> = all_projects
            .into_iter()
            .filter(|p| {
                filter_status
                    .as_deref()
                    .is_none_or(|wanted| p.status == wanted)
            })
            .collect();

        if items.is_empty() {
            return view()
                .flex_1()
                .w_full()
                .items_center()
                .justify_center()
                .p(px(28.0))
                .child(ui_txt(
                    store.tr("issuesProjectEmptyFiltered"),
                    T::SUBHEAD,
                    FontWeight::NORMAL,
                    P::ink3(),
                ));
        }

        match mode {
            IssuesProjectsViewMode::Timeline => render_desktop_roadmap_timeline(store, items),
            IssuesProjectsViewMode::List => render_desktop_projects_list(store, items, vp),
        }
    });

    ui_col(0.0)
        .test_id("issues-projects-workspace")
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(filter_bar)
        .child(
            view()
                .flex_1()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(0.0))
                .child(content),
        )
}

fn render_desktop_roadmap_timeline(store: ClientStore, items: Vec<IssueProjectDto>) -> View {
    let st = store.issues;
    let offset = st.roadmap_month_offset.get();
    let window = build_roadmap_window_with_offset(Utc::now().date_naive(), offset);
    let left_col_w = 256.0;
    let count_str = items.len().to_string();

    let mut months_grid = view()
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .relative()
        .flex_row();
    for (idx, m) in window.months.iter().enumerate() {
        let mut cell = ui_row(4.0)
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .pt(px(8.0))
            .px(px(10.0))
            .items_start()
            .justify_between()
            .bg(if m.is_current {
                P::accent_soft()
            } else {
                P::surface()
            });
        if idx < 3 {
            cell = cell.border_r_1().border_color(P::line());
        }
        cell = cell
            .child(
                text(m.key.clone())
                    .font_family(F::MONO)
                    .text_size(px(T::MICRO))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if m.is_current { P::accent() } else { P::ink2() }),
            )
            .child(
                text(m.quarter.clone())
                    .font_family(F::MONO)
                    .text_size(px(10.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(P::ink4()),
            );
        months_grid = months_grid.child(cell);
    }

    // Today badge renders only when today falls within the visible 4-month window.
    if let Some(tf) = window.today_frac {
        let today_label = format!(
            "{} {}/{}",
            store.tr("issuesProjectToday"),
            window.today.month(),
            window.today.day()
        );
        let today_pill_left = (tf - 0.04).clamp(0.005, 0.86);
        months_grid = months_grid.child(
            view()
                .absolute()
                .bottom(px(3.0))
                .left(relative(today_pill_left))
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(R::FULL))
                .bg(P::red())
                .child(
                    text(today_label)
                        .font_family(F::MONO)
                        .text_size(px(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(P::on_brand()),
                ),
        );
    }

    let grid_header = ui_row(0.0)
        .flex_shrink_0()
        .w_full()
        .h(px(46.0))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .child(
            ui_row(8.0)
                .w(px(left_col_w))
                .flex_shrink_0()
                .h_full()
                .px(px(16.0))
                .border_r_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(ui_txt(
                    store.tr_args("issuesProjectColProject", &[("count", &count_str)]),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                ))
                .child(ui_txt(
                    store.tr("issuesProjectColProgress"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                )),
        )
        .child(months_grid);

    let mut rows = ui_col(0.0).w_full();
    for proj in items {
        let pid = proj.id;
        let pct = (proj.done_count * 100)
            .checked_div(proj.issue_count)
            .map_or(0, |v| v.min(100));
        let pct_frac = if proj.issue_count > 0 {
            (proj.done_count as f32 / proj.issue_count as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (_, soft_bg, _, dot_color) = project_status_colors(&proj.status);
        let proj_for_left = proj.clone();
        let proj_for_bar = proj.clone();

        let mut meta_row = ui_row(5.0)
            .w_full()
            .min_w(px(0.0))
            .pl(px(14.0))
            .items_center()
            .overflow_hidden()
            .child(
                ui_txt(
                    store.tr(project_status_label_key(&proj.status)),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .flex_shrink_0(),
            )
            .child(ui_txt("·", T::MICRO, FontWeight::NORMAL, P::ink4()).flex_shrink_0())
            .child(
                text(format!("{}/{} ({pct}%)", proj.done_count, proj.issue_count))
                    .font_family(F::MONO)
                    .text_size(px(T::MICRO))
                    .text_color(P::ink3())
                    .flex_shrink_0(),
            );
        if let Some(ref cname) = proj.channel_name {
            meta_row = meta_row
                .child(ui_txt("·", T::MICRO, FontWeight::NORMAL, P::ink4()).flex_shrink_0())
                .child(super::trunc_flex(ui_txt(
                    format!("#{cname}"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )));
        }

        let left_cell = ui_pressable(&format!("issues-rm-row-{pid}"), move || {
            st.prepare_edit_project_draft(&proj_for_left);
            st.modal.set(IssuesModal::EditProject { project_id: pid });
        })
        .w(px(left_col_w))
        .flex_shrink_0()
        .min_h(px(62.0))
        .px(px(16.0))
        .py(px(10.0))
        .border_r_1()
        .border_color(P::line())
        .flex_col()
        .justify_center()
        .gap(px(3.0))
        .overflow_hidden()
        .child(
            ui_row(7.0)
                .w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .items_center()
                .child(
                    view()
                        .w(px(7.0))
                        .h(px(7.0))
                        .flex_shrink_0()
                        .rounded(px(R::FULL))
                        .bg(dot_color),
                )
                .child(super::trunc_flex(ui_txt(
                    proj.name.clone(),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))),
        )
        .child(meta_row);

        let mut track_bg = view().size_full().flex_row();
        for idx in 0..4 {
            let mut col_line = view().flex_1().h_full();
            if idx < 3 {
                col_line = col_line.border_r_1().border_color(P::line());
            }
            track_bg = track_bg.child(col_line);
        }

        let mut track = view()
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(62.0))
            .relative()
            .child(track_bg);
        if let Some(tf) = window.today_frac {
            track = track.child(
                view()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left(relative(tf))
                    .w(px(1.5))
                    .bg(P::red()),
            );
        }

        match classify_project_track_item(&window, &proj) {
            RoadmapTrackItem::Bar {
                left_frac: left_f,
                width_frac: width_f,
                label: range_lbl,
            } => {
                let init = lead_initial(proj.lead_name.as_deref());
                let has_lead = proj.lead_name.is_some();
                let bar = ui_pressable(&format!("issues-rm-bar-{pid}"), move || {
                    st.prepare_edit_project_draft(&proj_for_bar);
                    st.modal.set(IssuesModal::EditProject { project_id: pid });
                })
                .absolute()
                .top(px(14.0))
                .left(relative(left_f))
                .w(relative(width_f))
                .min_w(px(108.0))
                .h(px(34.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::accent()))
                .overflow_hidden()
                .child(
                    view()
                        .absolute()
                        .top_0()
                        .bottom_0()
                        .left_0()
                        .w(relative(pct_frac))
                        .bg(soft_bg),
                )
                .child(
                    ui_row(5.0)
                        .relative()
                        .size_full()
                        .px(px(7.0))
                        .items_center()
                        .justify_between()
                        .child(
                            super::flex_min0(ui_row(5.0).items_center())
                                .child(
                                    view()
                                        .w(px(18.0))
                                        .h(px(18.0))
                                        .flex_shrink_0()
                                        .rounded(px(R::XS))
                                        .bg(if has_lead {
                                            P::accent_soft()
                                        } else {
                                            P::well()
                                        })
                                        .items_center()
                                        .justify_center()
                                        .child(ui_txt(
                                            init,
                                            10.0,
                                            FontWeight::BOLD,
                                            if has_lead { P::accent() } else { P::ink3() },
                                        )),
                                )
                                .child(super::trunc_flex(
                                    text(range_lbl)
                                        .font_family(F::MONO)
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(P::ink()),
                                )),
                        )
                        .child(
                            text(format!("{pct}%"))
                                .font_family(F::MONO)
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::ink2())
                                .flex_shrink_0(),
                        ),
                );
                track = track.child(bar);
            }
            RoadmapTrackItem::OffWindowBefore {
                label,
                target_offset,
            } => {
                let jump = ui_pressable(&format!("issues-rm-jump-{pid}"), move || {
                    st.roadmap_month_offset.set(target_offset);
                })
                .absolute()
                .top(px(16.0))
                .left(px(12.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::accent()))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tide_icon(I::ChevronLeft, 12.0, P::accent()))
                .child(
                    text(label)
                        .font_family(F::MONO)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::accent()),
                );
                track = track.child(jump);
            }
            RoadmapTrackItem::OffWindowAfter {
                label,
                target_offset,
            } => {
                let jump = ui_pressable(&format!("issues-rm-jump-{pid}"), move || {
                    st.roadmap_month_offset.set(target_offset);
                })
                .absolute()
                .top(px(16.0))
                .right(px(12.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::accent()))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    text(label)
                        .font_family(F::MONO)
                        .text_size(px(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(P::accent()),
                )
                .child(tide_icon(I::ChevronRight, 12.0, P::accent()));
                track = track.child(jump);
            }
            RoadmapTrackItem::Unscheduled => {
                let unsched = ui_pressable(&format!("issues-rm-unsched-{pid}"), move || {
                    st.prepare_edit_project_draft(&proj_for_bar);
                    st.modal.set(IssuesModal::EditProject { project_id: pid });
                })
                .absolute()
                .top(px(16.0))
                .left(px(16.0))
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::accent()))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(tide_icon(I::Calendar, 12.0, P::ink3()))
                .child(ui_txt(
                    store.tr("issuesProjectUnscheduledCta"),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink3(),
                ));
                track = track.child(unsched);
            }
        }

        rows = rows.child(
            ui_row(0.0)
                .w_full()
                .min_h(px(62.0))
                .border_b_1()
                .border_color(P::line())
                .hover(|s| s.bg(row_hover_wash()))
                .child(left_cell)
                .child(track),
        );
    }

    ui_col(0.0)
        .test_id("issues-roadmap-timeline")
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(grid_header)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(rows),
        )
}

fn render_desktop_projects_list(
    store: ClientStore,
    items: Vec<IssueProjectDto>,
    vp: ViewportProfile,
) -> View {
    let st = store.issues;
    let mut list = ui_col(10.0).w_full().p(px(18.0));

    for proj in items {
        let pid = proj.id;
        let pname_for_del = proj.name.clone();
        let proj_for_edit = proj.clone();
        let pct = (proj.done_count * 100)
            .checked_div(proj.issue_count)
            .map_or(0, |v| v.min(100));
        let frac = if proj.issue_count > 0 {
            (proj.done_count as f32 / proj.issue_count as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let (_, _, _, bar_color) = project_status_colors(&proj.status);
        let lead_label = proj
            .lead_name
            .clone()
            .unwrap_or_else(|| store.tr("issuesUnassigned"));
        let schedule_label =
            format_full_date_range(proj.start_date.as_deref(), proj.target_date.as_deref())
                .unwrap_or_else(|| store.tr("issuesProjectUnscheduled"));
        let cnt_str = proj.issue_count.to_string();

        let mut chips = ui_row(6.0)
            .flex_wrap()
            .items_center()
            .child(meta_chip_static(I::User, lead_label, false))
            .child(meta_chip_static(I::Calendar, schedule_label, true));
        if let (Some(cid), Some(cname)) = (proj.channel_id, proj.channel_name.as_deref()) {
            chips = chips.child(
                ui_pressable(&format!("issues-proj-ch-{pid}"), move || {
                    jump_to_channel(store, cid);
                })
                .max_w(px(220.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.border_color(P::accent_border()))
                .child(
                    view()
                        .flex_shrink_0()
                        .child(tide_icon(I::Hash, 11.0, P::ink3())),
                )
                .child(super::trunc_shrink(ui_txt(
                    cname.to_string(),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))),
            );
        }
        if let Some(ref nb) = proj.notebook_title {
            chips = chips.child(
                ui_pressable(&format!("issues-proj-nb-{pid}"), move || {
                    store.rail_view.set(RailView::Notebook);
                })
                .max_w(px(220.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .child(
                    view()
                        .flex_shrink_0()
                        .child(tide_icon(I::BookOpen, 11.0, P::accent())),
                )
                .child(super::trunc_shrink(ui_txt(
                    nb.clone(),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::accent(),
                ))),
            );
        }

        let mut card_col = ui_col(9.0).w_full().child(
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .flex_wrap()
                        .child(ui_heading(proj.name.clone(), T::SUBHEAD, P::ink()))
                        .child(project_status_pill(store, &proj.status)),
                )
                .child(
                    ui_row(6.0)
                        .flex_shrink_0()
                        .items_center()
                        .child(oarchat_action_button(
                            &format!("issues-proj-edit-{pid}"),
                            Some(I::Edit),
                            store.tr("issuesProjectEditBtn"),
                            V::Ghost,
                            vp,
                            true,
                            false,
                            false,
                            move || {
                                st.prepare_edit_project_draft(&proj_for_edit);
                                st.modal.set(IssuesModal::EditProject { project_id: pid });
                            },
                        ))
                        .child(oarchat_button(
                            &format!("issues-proj-open-{pid}"),
                            store.tr_args("issuesProjectViewIssuesCount", &[("count", &cnt_str)]),
                            V::Secondary,
                            vp,
                            move || st.active_nav.set(IssuesNavSection::Project(pid)),
                        )),
                ),
        );

        if !proj.description.trim().is_empty() {
            card_col = card_col.child(ui_txt(
                proj.description.clone(),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink2(),
            ));
        }

        card_col = card_col
            .child(
                ui_row(10.0)
                    .w_full()
                    .items_center()
                    .child(
                        view()
                            .flex_1()
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::well())
                            .overflow_hidden()
                            .child(view().h_full().w(relative(frac)).bg(bar_color)),
                    )
                    .child(
                        text(format!("{}/{} ({pct}%)", proj.done_count, proj.issue_count))
                            .font_family(F::MONO)
                            .text_size(px(T::MICRO))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(P::ink2())
                            .flex_shrink_0(),
                    ),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .flex_wrap()
                    .child(chips)
                    .child(
                        ui_pressable(&format!("issues-proj-del-{pid}"), move || {
                            st.modal.set(IssuesModal::ConfirmDeleteProject {
                                project_id: pid,
                                name: pname_for_del.clone(),
                            });
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .h(px(26.0))
                        .px(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::red_soft()))
                        .child(tide_icon(I::Trash, 12.0, P::red_text()))
                        .child(ui_txt(
                            store.tr("issuesBatchDelete"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::red_text(),
                        )),
                    ),
            );

        list = list.child(
            ui_card(14.0, R::MD)
                .w_full()
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::accent_border()))
                .child(card_col),
        );
    }

    view().size_full().min_w(px(0.0)).min_h(px(0.0)).child(
        scroll()
            .test_id("issues-projects-list")
            .size_full()
            .bounces(false)
            .oarchat_vertical_scroll(true)
            .child(list),
    )
}

fn meta_chip_static(icon: I, label: String, mono: bool) -> View {
    let txt_el = if mono {
        text(label)
            .font_family(F::MONO)
            .text_size(px(T::MICRO))
            .font_weight(FontWeight::MEDIUM)
            .text_color(P::ink2())
            .flex_shrink_1()
            .min_w(px(0.0))
            .truncate()
            .into_element()
    } else {
        super::trunc_shrink(ui_txt(label, T::MICRO, FontWeight::MEDIUM, P::ink2())).into_element()
    };
    view()
        .max_w(px(220.0))
        .overflow_hidden()
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .h(px(24.0))
        .px(px(8.0))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(icon, 11.0, P::ink3())),
        )
        .child(txt_el)
}

// =========================================================================
// DESKTOP CREATE / EDIT PROJECT MODAL + ANCHORED PICKER MENUS
// =========================================================================

pub fn build_project_form_popover_menu(
    store: ClientStore,
    pop: &IssuesPopover,
) -> Option<ContextMenuSpec> {
    let st = store.issues;
    match pop {
        IssuesPopover::ProjectFormStatus => {
            let cur = st.draft_project_status.get_untracked();
            let rows: Vec<ContextMenuRow> = ALL_ISSUE_PROJECT_STATUSES
                .iter()
                .map(|&status| {
                    let (fg, _, _, _) = project_status_colors(status);
                    ContextMenuRow::action(
                        format!("issues-proj-pop-st-{status}"),
                        I::Layers,
                        store.tr(project_status_label_key(status)),
                        move || {
                            st.draft_project_status.set(status.to_string());
                            st.dismiss_popovers();
                        },
                    )
                    .with_icon_color(fg)
                    .with_selected(cur == status)
                })
                .collect();
            Some(
                ContextMenuSpec::new("issues-proj-status-menu", 220.0).group(
                    ContextMenuGroup::titled(store.tr("issuesProjectFieldStatus"), rows),
                ),
            )
        }
        IssuesPopover::ProjectFormLead => {
            let cur = st.draft_project_lead_id.get_untracked();
            let mut choices: Vec<(Option<Uuid>, String)> =
                vec![(None, store.tr("issuesUnassigned"))];
            store.members.with_untracked(|ms| {
                for m in ms {
                    choices.push((Some(m.id), m.display_name.clone()));
                }
            });
            let rows: Vec<ContextMenuRow> = choices
                .into_iter()
                .map(|(uid_opt, label)| {
                    ContextMenuRow::action(
                        format!(
                            "issues-proj-pop-lead-{}",
                            uid_opt
                                .map(|u| u.to_string())
                                .unwrap_or_else(|| "none".into())
                        ),
                        I::User,
                        label,
                        move || {
                            st.draft_project_lead_id.set(uid_opt);
                            st.dismiss_popovers();
                        },
                    )
                    .with_selected(cur == uid_opt)
                })
                .collect();
            Some(
                ContextMenuSpec::new("issues-proj-lead-menu", 232.0)
                    .bounded_height()
                    .group(ContextMenuGroup::titled(
                        store.tr("issuesProjectFieldLead"),
                        rows,
                    )),
            )
        }
        IssuesPopover::ProjectFormChannel => {
            let cur = st.draft_project_channel_id.get_untracked();
            let mut rows = vec![
                ContextMenuRow::action(
                    "issues-proj-pop-ch-none",
                    I::Hash,
                    store.tr("issuesProjectNoChannel"),
                    move || {
                        st.draft_project_channel_id.set(None);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur.is_none()),
            ];
            let channels: Vec<(Uuid, String)> = store.channels.with_untracked(|chs| {
                chs.iter()
                    .filter(|c| !c.is_direct())
                    .map(|c| (c.id, c.name.clone()))
                    .collect()
            });
            for (cid, cname) in channels {
                rows.push(
                    ContextMenuRow::action(
                        format!("issues-proj-pop-ch-{cid}"),
                        I::Hash,
                        format!("#{cname}"),
                        move || {
                            st.draft_project_channel_id.set(Some(cid));
                            st.dismiss_popovers();
                        },
                    )
                    .with_selected(cur == Some(cid)),
                );
            }
            Some(
                ContextMenuSpec::new("issues-proj-channel-menu", 236.0)
                    .bounded_height()
                    .group(ContextMenuGroup::titled(
                        store.tr("issuesProjectFieldChannel"),
                        rows,
                    )),
            )
        }
        IssuesPopover::ProjectFormNotebook => {
            let cur_id = st.draft_project_notebook_id.get_untracked();
            let cur_title = st.draft_project_notebook_title.get_untracked();
            let mut rows = vec![
                ContextMenuRow::action(
                    "issues-proj-pop-nb-none",
                    I::BookOpen,
                    store.tr("issuesProjectNoNotebook"),
                    move || {
                        st.draft_project_notebook_id.set(None);
                        st.draft_project_notebook_title.set(None);
                        st.dismiss_popovers();
                    },
                )
                .with_selected(cur_id.is_none() && cur_title.is_none()),
            ];
            let notes = shared_channel_notes(store);
            // Preserve currently linked note even when the E2EE vault is locked so editing never drops it.
            if let Some(ref existing_title) = cur_title
                && !existing_title.trim().is_empty()
                && !notes
                    .iter()
                    .any(|(nid, t)| cur_id == Some(*nid) || t == existing_title)
            {
                let t_keep = existing_title.clone();
                rows.push(
                    ContextMenuRow::action(
                        "issues-proj-pop-nb-current",
                        I::BookOpen,
                        existing_title.clone(),
                        move || {
                            st.draft_project_notebook_id.set(cur_id);
                            st.draft_project_notebook_title.set(Some(t_keep.clone()));
                            st.dismiss_popovers();
                        },
                    )
                    .with_selected(true),
                );
            }
            for (nid, title) in notes {
                let t_click = title.clone();
                rows.push(
                    ContextMenuRow::action(
                        format!("issues-proj-pop-nb-{nid}"),
                        I::BookOpen,
                        title,
                        move || {
                            st.draft_project_notebook_id.set(Some(nid));
                            st.draft_project_notebook_title.set(Some(t_click.clone()));
                            st.dismiss_popovers();
                        },
                    )
                    .with_selected(cur_id == Some(nid)),
                );
            }
            Some(
                ContextMenuSpec::new("issues-proj-notebook-menu", 248.0)
                    .bounded_height()
                    .group(ContextMenuGroup::titled(
                        store.tr("issuesProjectFieldNotebook"),
                        rows,
                    )),
            )
        }
        _ => None,
    }
}

fn project_select_trigger(
    store: ClientStore,
    id: &str,
    el_ref: &ElementRef,
    icon: I,
    label_fn: impl Fn() -> String + 'static,
    pop: IssuesPopover,
) -> View {
    let st = store.issues;
    ui_pressable(id, move || {
        if st.popover.get_untracked() == pop {
            st.dismiss_popovers();
        } else {
            st.popover.set(pop.clone());
        }
    })
    .element_ref(el_ref)
    .w_full()
    .h(px(34.0))
    .px(px(10.0))
    .rounded(px(R::SM))
    .bg(P::subtle())
    .border_1()
    .border_color(P::line_strong())
    .hover(|s| s.border_color(P::accent_border()))
    .overflow_hidden()
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(6.0))
    .child(
        super::flex_min0(ui_row(6.0).items_center())
            .child(
                view()
                    .flex_shrink_0()
                    .child(tide_icon(icon, 13.0, P::ink3())),
            )
            .child(super::flex_min0(view()).child(dynamic(move || {
                ui_txt(label_fn(), T::CAPTION, FontWeight::MEDIUM, P::ink())
                    .w_full()
                    .min_w(px(0.0))
                    .truncate()
            }))),
    )
    .child(
        view()
            .flex_shrink_0()
            .child(tide_icon(I::ChevronDown, 12.0, P::ink3())),
    )
}

pub fn render_desktop_project_modal(
    store: ClientStore,
    editing_id: Option<Uuid>,
    vp: ViewportProfile,
    dismiss: impl Fn() + Copy + 'static,
) -> View {
    let st = store.issues;
    let name_ref = element_ref();
    let desc_ref = element_ref();
    let start_ref = element_ref();
    let target_ref = element_ref();

    let status_ref = element_ref();
    let lead_ref = element_ref();
    let ch_ref = element_ref();
    let nb_ref = element_ref();

    let submit_proj = {
        let nr = name_ref;
        let dr = desc_ref;
        move || {
            nr.commit_composition();
            dr.commit_composition();
            match editing_id {
                Some(pid) => issues_api::submit_update_project(store, pid),
                None => issues_api::submit_create_project(store),
            }
        }
    };

    effect(move || {
        let _ = st.draft_project_start_date.get();
        let _ = st.draft_project_target_date.get();
        if st.draft_project_date_error.get_untracked().is_some() {
            st.draft_project_date_error.set(None);
        }
    });

    let status_trigger = project_select_trigger(
        store,
        "issues-proj-form-status",
        &status_ref,
        I::Layers,
        move || store.tr(project_status_label_key(&st.draft_project_status.get())),
        IssuesPopover::ProjectFormStatus,
    );
    let lead_trigger = project_select_trigger(
        store,
        "issues-proj-form-lead",
        &lead_ref,
        I::User,
        move || {
            st.draft_project_lead_id
                .get()
                .and_then(|uid| {
                    store.members.with(|ms| {
                        ms.iter()
                            .find(|m| m.id == uid)
                            .map(|m| m.display_name.clone())
                    })
                })
                .unwrap_or_else(|| store.tr("issuesUnassigned"))
        },
        IssuesPopover::ProjectFormLead,
    );
    let ch_trigger = project_select_trigger(
        store,
        "issues-proj-form-channel",
        &ch_ref,
        I::Hash,
        move || {
            st.draft_project_channel_id
                .get()
                .and_then(|cid| {
                    store.channels.with(|cs| {
                        cs.iter()
                            .find(|c| c.id == cid)
                            .map(|c| format!("#{}", c.name))
                    })
                })
                .unwrap_or_else(|| store.tr("issuesProjectNoChannel"))
        },
        IssuesPopover::ProjectFormChannel,
    );
    let nb_trigger = project_select_trigger(
        store,
        "issues-proj-form-notebook",
        &nb_ref,
        I::BookOpen,
        move || {
            st.draft_project_notebook_title
                .get()
                .filter(|t| !t.trim().is_empty())
                .unwrap_or_else(|| store.tr("issuesProjectNoNotebook"))
        },
        IssuesPopover::ProjectFormNotebook,
    );

    let quick_dates_row = render_quick_schedule_row(store);

    let submit_enter = submit_proj;
    let body = ui_col(14.0)
        .w_full()
        .child(oarchat_dialog_field(
            store.tr("issuesPropProject"),
            None,
            oarchat_input(
                "issues-create-proj-name",
                st.draft_project_name,
                &store.tr("issuesProjectNamePlaceholder"),
                vp,
                false,
            )
            .element_ref(&name_ref)
            .on_submit(move |_: &str| submit_enter())
            .w_full(),
        ))
        .child(oarchat_dialog_field(
            store.tr("issuesProjectDescLabel"),
            None,
            oarchat_textarea(
                "issues-create-proj-desc",
                st.draft_project_desc,
                &store.tr("issuesProjectDescPlaceholder"),
                vp,
                72.0,
                160.0,
            )
            .element_ref(&desc_ref)
            .w_full(),
        ))
        .child(
            ui_row(10.0)
                .w_full()
                .child(view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                    store.tr("issuesProjectFieldStatus"),
                    None,
                    status_trigger,
                )))
                .child(view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                    store.tr("issuesProjectFieldLead"),
                    None,
                    lead_trigger,
                ))),
        )
        .child(
            ui_col(6.0)
                .w_full()
                .child(
                    ui_row(10.0)
                        .w_full()
                        .child(view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                            store.tr("issuesProjectFieldStartDate"),
                            None,
                            render_date_picker_trigger(
                                store,
                                "issues-create-proj-start",
                                Some(&start_ref),
                                st.draft_project_start_date,
                                move || st.popover.get() == IssuesPopover::ProjectFormStartDate,
                                false,
                                move || {
                                    if st.popover.get_untracked()
                                        == IssuesPopover::ProjectFormStartDate
                                    {
                                        st.dismiss_popovers();
                                    } else {
                                        sync_calendar_month_for_field(store, true);
                                        st.popover.set(IssuesPopover::ProjectFormStartDate);
                                    }
                                },
                            ),
                        )))
                        .child(view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                            store.tr("issuesProjectFieldTargetDate"),
                            None,
                            render_date_picker_trigger(
                                store,
                                "issues-create-proj-target",
                                Some(&target_ref),
                                st.draft_project_target_date,
                                move || st.popover.get() == IssuesPopover::ProjectFormTargetDate,
                                false,
                                move || {
                                    if st.popover.get_untracked()
                                        == IssuesPopover::ProjectFormTargetDate
                                    {
                                        st.dismiss_popovers();
                                    } else {
                                        sync_calendar_month_for_field(store, false);
                                        st.popover.set(IssuesPopover::ProjectFormTargetDate);
                                    }
                                },
                            ),
                        ))),
                )
                .child(quick_dates_row)
                .child(dynamic(move || {
                    if let Some(err) = st.draft_project_date_error.get() {
                        view().child(ui_txt(err, T::MICRO, FontWeight::MEDIUM, P::red_text()))
                    } else {
                        view()
                    }
                })),
        )
        .child(
            ui_row(10.0)
                .w_full()
                .child(view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                    store.tr("issuesProjectFieldChannel"),
                    None,
                    ch_trigger,
                )))
                .child(
                    view().flex_1().min_w(px(0.0)).child(oarchat_dialog_field(
                        store.tr("issuesProjectFieldNotebook"),
                        Some(
                            ui_txt(
                                store.tr("issuesProjectNotebookSharedHint"),
                                T::MICRO,
                                FontWeight::NORMAL,
                                P::ink3(),
                            )
                            .into_element(),
                        ),
                        nb_trigger,
                    )),
                ),
        );

    let menus_host = {
        let s_ref = status_ref;
        let l_ref = lead_ref;
        let c_ref = ch_ref;
        let n_ref = nb_ref;
        let sd_ref = start_ref;
        let td_ref = target_ref;
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .child(when(
                move || {
                    matches!(
                        st.popover.get(),
                        IssuesPopover::ProjectFormStatus
                            | IssuesPopover::ProjectFormLead
                            | IssuesPopover::ProjectFormChannel
                            | IssuesPopover::ProjectFormNotebook
                            | IssuesPopover::ProjectFormStartDate
                            | IssuesPopover::ProjectFormTargetDate
                    )
                },
                move || {
                    let s2 = s_ref;
                    let l2 = l_ref;
                    let c2 = c_ref;
                    let n2 = n_ref;
                    let sd2 = sd_ref;
                    let td2 = td_ref;
                    dynamic(move || {
                        let pop = st.popover.get();
                        let (anchor, align) = match &pop {
                            IssuesPopover::ProjectFormStatus => (&s2, Align::Start),
                            IssuesPopover::ProjectFormLead => (&l2, Align::Start),
                            IssuesPopover::ProjectFormChannel => (&c2, Align::Start),
                            IssuesPopover::ProjectFormNotebook => (&n2, Align::Start),
                            IssuesPopover::ProjectFormStartDate => (&sd2, Align::Start),
                            IssuesPopover::ProjectFormTargetDate => (&td2, Align::End),
                            _ => return view().into_element(),
                        };
                        render_anchored_issues_menu(
                            store,
                            anchor,
                            Placement::Bottom,
                            align,
                            pop,
                            false,
                        )
                        .into_element()
                    })
                },
            ))
    };

    let footer_leading = if let Some(pid) = editing_id {
        let cur_name = st.draft_project_name.get_untracked();
        ui_pressable("issues-edit-proj-delete", move || {
            let n = {
                let live = st.draft_project_name.get_untracked();
                if live.trim().is_empty() {
                    cur_name.clone()
                } else {
                    live
                }
            };
            st.modal.set(IssuesModal::ConfirmDeleteProject {
                project_id: pid,
                name: n,
            });
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(R::SM))
        .hover(|s| s.bg(P::red_soft()))
        .child(tide_icon(I::Trash, 13.0, P::red_text()))
        .child(ui_txt(
            store.tr("issuesProjectDeleteBtn"),
            T::CAPTION,
            FontWeight::MEDIUM,
            P::red_text(),
        ))
        .into_element()
    } else {
        oarchat_dialog_esc_hint(store.tr("issuesProjectNoDefaultSelfHint")).into_element()
    };

    let submit_lbl = store.tr(if editing_id.is_some() {
        "issuesProjectSaveBtn"
    } else {
        "issuesProjectCreateBtn"
    });
    let footer_actions = ui_row(8.0)
        .items_center()
        .child(oarchat_button(
            "issues-create-proj-cancel",
            store.tr("cancel"),
            V::Secondary,
            vp,
            dismiss,
        ))
        .child(dynamic(move || {
            let ok = !st.draft_project_name.get().trim().is_empty() && !st.busy.get();
            let on_click = submit_proj;
            oarchat_action_button(
                "issues-create-proj-submit",
                None,
                submit_lbl.clone(),
                V::Primary,
                vp,
                ok,
                false,
                false,
                on_click,
            )
        }));

    let title = store.tr(if editing_id.is_some() {
        "issuesProjectEditTitle"
    } else {
        "issuesNewProject"
    });
    oarchat_rich_dialog_reactive(
        "issues-create-project-dialog",
        Some((I::Layers, OarChatDialogIconTone::Accent)),
        title,
        Some(
            ui_txt(
                store.tr("issuesProjectCreateSubtitle"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            )
            .into_element(),
        ),
        544.0,
        vp,
        move || !st.busy.get(),
        dismiss,
        body,
        Some(footer_leading),
        footer_actions,
    )
    .child(menus_host)
}

fn quick_date_preset_chip(id: &str, label: String, on_tap: impl Fn() + 'static) -> View {
    ui_pressable(id, on_tap)
        .h(px(24.0))
        .px(px(9.0))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::accent_soft()).border_color(P::accent_border()))
        .items_center()
        .justify_center()
        .child(ui_txt(label, T::MICRO, FontWeight::MEDIUM, P::ink2()))
}

fn render_quick_schedule_row(store: ClientStore) -> View {
    let st = store.issues;
    let today = Utc::now().date_naive();
    let today_iso = today.format("%Y-%m-%d").to_string();
    let eom = quick_end_of_month(today);
    let next_m = quick_end_of_next_month(today);
    let eoq = quick_end_of_quarter(today);

    let t1 = today_iso.clone();
    let t2 = today_iso.clone();
    let t3 = today_iso;

    ui_row(6.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .child(ui_txt(
            store.tr("issuesProjectQuickSchedule"),
            T::MICRO,
            FontWeight::NORMAL,
            P::ink3(),
        ))
        .child(quick_date_preset_chip(
            "issues-proj-qdate-eom",
            store.tr("issuesProjectQuickEndMonth"),
            move || {
                if st
                    .draft_project_start_date
                    .get_untracked()
                    .trim()
                    .is_empty()
                {
                    st.draft_project_start_date.set(t1.clone());
                }
                st.draft_project_target_date.set(eom.clone());
                st.draft_project_date_error.set(None);
            },
        ))
        .child(quick_date_preset_chip(
            "issues-proj-qdate-nextm",
            store.tr("issuesProjectQuickNextMonth"),
            move || {
                if st
                    .draft_project_start_date
                    .get_untracked()
                    .trim()
                    .is_empty()
                {
                    st.draft_project_start_date.set(t2.clone());
                }
                st.draft_project_target_date.set(next_m.clone());
                st.draft_project_date_error.set(None);
            },
        ))
        .child(quick_date_preset_chip(
            "issues-proj-qdate-eoq",
            store.tr("issuesProjectQuickEndQuarter"),
            move || {
                if st
                    .draft_project_start_date
                    .get_untracked()
                    .trim()
                    .is_empty()
                {
                    st.draft_project_start_date.set(t3.clone());
                }
                st.draft_project_target_date.set(eoq.clone());
                st.draft_project_date_error.set(None);
            },
        ))
        .child(quick_date_preset_chip(
            "issues-proj-qdate-clear",
            store.tr("issuesProjectQuickClearDates"),
            move || {
                st.draft_project_start_date.set(String::new());
                st.draft_project_target_date.set(String::new());
                st.draft_project_date_error.set(None);
            },
        ))
}

// =========================================================================
// MOBILE PROJECTS TAB (MONTHLY ROADMAP + ALL LIST + BOTTOM SHEET + FORM)
// =========================================================================

pub fn render_mobile_projects_tab(store: ClientStore, bottom_pad: f32) -> View {
    let st = store.issues;
    let mode = st.mobile_projects_mode.get();
    let q = st.mobile_search_query.get().trim().to_ascii_lowercase();
    let all_projects = st.projects.get();
    let items: Vec<IssueProjectDto> = all_projects
        .into_iter()
        .filter(|p| {
            if q.is_empty() {
                return true;
            }
            let hay = format!(
                "{} {} {} {}",
                p.name,
                p.description,
                p.lead_name.as_deref().unwrap_or(""),
                p.channel_name.as_deref().unwrap_or("")
            )
            .to_ascii_lowercase();
            hay.contains(&q)
        })
        .collect();

    let count_str = items.len().to_string();
    let mode_strip = ui_row(4.0)
        .test_id("issues-m-projects-mode-strip")
        .w_full()
        .p(px(3.0))
        .rounded(px(R::MD))
        .bg(P::well())
        .border_1()
        .border_color(P::line())
        .items_center()
        .child(
            ui_pressable("issues-m-proj-mode-roadmap", move || {
                st.mobile_projects_mode.set(MobileProjectsViewMode::Roadmap);
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(34.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .bg(if mode == MobileProjectsViewMode::Roadmap {
                P::surface()
            } else {
                P::transparent()
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .child(view().flex_shrink_0().child(tide_icon(
                I::GanttChart,
                13.0,
                if mode == MobileProjectsViewMode::Roadmap {
                    P::ink()
                } else {
                    P::ink3()
                },
            )))
            .child(super::trunc_shrink(ui_txt(
                store.tr("issuesProjectMobileModeRoadmap"),
                T::CAPTION,
                if mode == MobileProjectsViewMode::Roadmap {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if mode == MobileProjectsViewMode::Roadmap {
                    P::ink()
                } else {
                    P::ink3()
                },
            ))),
        )
        .child(
            ui_pressable("issues-m-proj-mode-all", move || {
                st.mobile_projects_mode.set(MobileProjectsViewMode::All);
            })
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .min_h(px(34.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .bg(if mode == MobileProjectsViewMode::All {
                P::surface()
            } else {
                P::transparent()
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(5.0))
            .child(view().flex_shrink_0().child(tide_icon(
                I::ListBulleted,
                13.0,
                if mode == MobileProjectsViewMode::All {
                    P::ink()
                } else {
                    P::ink3()
                },
            )))
            .child(super::trunc_shrink(ui_txt(
                store.tr_args("issuesProjectMobileModeAll", &[("count", &count_str)]),
                T::CAPTION,
                if mode == MobileProjectsViewMode::All {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if mode == MobileProjectsViewMode::All {
                    P::ink()
                } else {
                    P::ink3()
                },
            ))),
        );

    let mut col = ui_col(12.0)
        .test_id("issues-m-projects-body")
        .w_full()
        .px(px(14.0))
        .pb(px(bottom_pad))
        .child(mode_strip);

    if items.is_empty() {
        return col.child(
            ui_card(20.0, R::MD)
                .w_full()
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_col(8.0)
                        .items_center()
                        .child(tide_icon(I::Layers, 22.0, P::accent()))
                        .child(ui_heading(
                            store.tr("issuesProjectEmptyTitle"),
                            T::SUBHEAD,
                            P::ink(),
                        ))
                        .child(ui_txt(
                            store.tr("issuesProjectEmptyBody"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )),
                ),
        );
    }

    match mode {
        MobileProjectsViewMode::All => {
            for proj in items {
                col = col.child(render_mobile_project_card(store, proj));
            }
        }
        MobileProjectsViewMode::Roadmap => {
            let today = Utc::now().date_naive();
            let this_month_key = format!("{:04}-{:02}", today.year(), today.month());
            let mut by_month: BTreeMap<String, Vec<IssueProjectDto>> = BTreeMap::new();
            let mut unscheduled: Vec<IssueProjectDto> = Vec::new();
            for proj in items {
                if let Some(d) = parse_iso_date(proj.target_date.as_deref())
                    .or_else(|| parse_iso_date(proj.start_date.as_deref()))
                {
                    let key = format!("{:04}-{:02}", d.year(), d.month());
                    by_month.entry(key).or_default().push(proj);
                } else {
                    unscheduled.push(proj);
                }
            }

            for (mkey, list) in by_month {
                let is_now = mkey == this_month_key;
                let badge = if is_now {
                    store.tr("issuesProjectThisMonth")
                } else {
                    let m_num = mkey
                        .split('-')
                        .nth(1)
                        .and_then(|s| s.parse::<u32>().ok())
                        .unwrap_or(1);
                    format!("Q{}", quarter_of_month(m_num))
                };
                let cnt = list.len().to_string();
                let mut grp = ui_col(8.0).w_full().child(
                    ui_row(8.0)
                        .w_full()
                        .px(px(2.0))
                        .items_center()
                        .justify_between()
                        .child(
                            text(mkey)
                                .font_family(F::MONO)
                                .text_size(px(T::CAPTION))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::ink2()),
                        )
                        .child(
                            view()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(R::FULL))
                                .bg(if is_now { P::accent_soft() } else { P::well() })
                                .child(ui_txt(
                                    store.tr_args(
                                        "issuesProjectMonthCount",
                                        &[("badge", &badge), ("count", &cnt)],
                                    ),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    if is_now { P::accent() } else { P::ink3() },
                                )),
                        ),
                );
                for proj in list {
                    grp = grp.child(render_mobile_project_card(store, proj));
                }
                col = col.child(grp);
            }

            if !unscheduled.is_empty() {
                let cnt = unscheduled.len().to_string();
                let badge = store.tr("issuesProjectNoTargetBadge");
                let mut grp = ui_col(8.0).w_full().child(
                    ui_row(8.0)
                        .w_full()
                        .px(px(2.0))
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("issuesProjectUnscheduledGroup"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::ink2(),
                        ))
                        .child(
                            view()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded(px(R::FULL))
                                .bg(P::well())
                                .child(ui_txt(
                                    store.tr_args(
                                        "issuesProjectMonthCount",
                                        &[("badge", &badge), ("count", &cnt)],
                                    ),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::ink3(),
                                )),
                        ),
                );
                for proj in unscheduled {
                    grp = grp.child(render_mobile_project_card(store, proj));
                }
                col = col.child(grp);
            }
        }
    }

    col
}

fn render_mobile_project_card(store: ClientStore, proj: IssueProjectDto) -> View {
    let st = store.issues;
    let pid = proj.id;
    let frac = if proj.issue_count > 0 {
        (proj.done_count as f32 / proj.issue_count as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (_, _, _, bar_color) = project_status_colors(&proj.status);
    let due_text = proj
        .target_date
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|d| store.tr_args("issuesProjectDueLabel", &[("date", d)]))
        .unwrap_or_else(|| store.tr("issuesProjectUnscheduled"));
    let lead_label = proj
        .lead_name
        .clone()
        .unwrap_or_else(|| store.tr("issuesUnassigned"));

    let mut chips = ui_row(6.0)
        .flex_wrap()
        .items_center()
        .child(meta_chip_static(I::User, lead_label, false));
    if let Some(ref cname) = proj.channel_name {
        chips = chips.child(meta_chip_static(I::Hash, cname.clone(), false));
    }
    if let Some(ref nb) = proj.notebook_title {
        chips = chips.child(
            view()
                .max_w(px(220.0))
                .overflow_hidden()
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .h(px(24.0))
                .px(px(8.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .child(
                    view()
                        .flex_shrink_0()
                        .child(tide_icon(I::BookOpen, 11.0, P::accent())),
                )
                .child(super::trunc_shrink(ui_txt(
                    nb.clone(),
                    T::MICRO,
                    FontWeight::MEDIUM,
                    P::accent(),
                ))),
        );
    }

    ui_card(12.0, R::MD)
        .w_full()
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .child(
            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_start()
                        .justify_between()
                        .child(
                            ui_pressable(&format!("issues-m-proj-{pid}"), move || {
                                st.mobile_project_id.set(Some(pid));
                            })
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .flex_col()
                            .gap(px(5.0))
                            .child(ui_heading(proj.name.clone(), T::SUBHEAD, P::ink()))
                            .child(
                                ui_row(6.0)
                                    .flex_wrap()
                                    .items_center()
                                    .child(project_status_pill(store, &proj.status))
                                    .child(
                                        text(due_text)
                                            .font_family(F::MONO)
                                            .text_size(px(T::MICRO))
                                            .text_color(P::ink3()),
                                    ),
                            ),
                        )
                        .child(
                            ui_icon_btn(
                                &format!("issues-m-proj-more-{pid}"),
                                I::MoreHoriz,
                                16.0,
                                36.0,
                                R::SM,
                                P::ink2(),
                                false,
                                move || {
                                    st.modal.set(IssuesModal::MobileSheetProjectActions {
                                        project_id: pid,
                                    });
                                },
                            )
                            .flex_shrink_0(),
                        ),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .child(
                            view()
                                .flex_1()
                                .h(px(6.0))
                                .rounded(px(R::FULL))
                                .bg(P::well())
                                .overflow_hidden()
                                .child(view().h_full().w(relative(frac)).bg(bar_color)),
                        )
                        .child(
                            text(format!("{}/{}", proj.done_count, proj.issue_count))
                                .font_family(F::MONO)
                                .text_size(px(T::MICRO))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::ink2())
                                .flex_shrink_0(),
                        ),
                )
                .child(chips),
        )
}

pub fn render_mobile_project_actions_sheet(
    store: ClientStore,
    project_id: Uuid,
    vp: ViewportProfile,
    dismiss: impl Fn() + Clone + 'static,
) -> View {
    let st = store.issues;
    let Some(proj) = st
        .projects
        .with_untracked(|ps| ps.iter().find(|p| p.id == project_id).cloned())
    else {
        return view();
    };

    let status_lbl = store.tr(project_status_label_key(&proj.status));
    let done_s = proj.done_count.to_string();
    let total_s = proj.issue_count.to_string();
    let subtitle = store.tr_args(
        "issuesProjectMobileProgressSummary",
        &[
            ("status", &status_lbl),
            ("done", &done_s),
            ("total", &total_s),
        ],
    );
    let proj_for_edit = proj.clone();
    let pname_del = proj.name.clone();

    let spec = BottomSheetSpec::new("issues-mobile-project-actions-sheet")
        .header(SheetHeader::with_icon(
            I::Layers,
            SheetBadgeTone::Accent,
            proj.name.clone(),
            Some(subtitle),
            Some("issues-sheet-project-actions-close".into()),
            store.tr("close"),
        ))
        .group(vec![
            SheetRow::action(
                "issues-m-sheet-proj-open-issues",
                I::ListBulleted,
                store.tr_args("issuesProjectViewIssuesCount", &[("count", &total_s)]),
                move || {
                    st.mobile_project_id.set(Some(project_id));
                    st.close_modal();
                },
            ),
            SheetRow::action(
                "issues-m-sheet-proj-edit",
                I::Edit,
                store.tr("issuesProjectEditTitle"),
                move || {
                    st.prepare_edit_project_draft(&proj_for_edit);
                    st.modal.set(IssuesModal::MobileProjectForm {
                        project_id: Some(project_id),
                    });
                },
            ),
        ])
        .group(vec![SheetRow::danger(
            "issues-m-sheet-proj-delete",
            I::Trash,
            store.tr("issuesProjectDeleteBtn"),
            move || {
                st.modal.set(IssuesModal::ConfirmDeleteProject {
                    project_id,
                    name: pname_del.clone(),
                });
            },
        )]);

    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    oarchat_bottom_sheet_overlay(
        Some("issues-sheet-project-actions-bd"),
        Some("issues-sheet-project-actions-scrim"),
        spec,
        vp,
        safe_insets,
        dismiss,
    )
}

pub fn render_mobile_project_form_overlay(
    store: ClientStore,
    editing_id: Option<Uuid>,
    vp: ViewportProfile,
    dismiss: impl Fn() + Clone + 'static,
) -> View {
    let st = store.issues;
    let name_ref = element_ref();
    let desc_ref = element_ref();
    // `Some(true)` = Start Date inline calendar open, `Some(false)` = Target Date inline calendar open.
    let mobile_cal_open: Signal<Option<bool>> = signal(None);

    let submit_proj = {
        let nr = name_ref;
        let dr = desc_ref;
        move || {
            nr.commit_composition();
            dr.commit_composition();
            match editing_id {
                Some(pid) => issues_api::submit_update_project(store, pid),
                None => issues_api::submit_create_project(store),
            }
        }
    };

    effect(move || {
        let _ = st.draft_project_start_date.get();
        let _ = st.draft_project_target_date.get();
        if st.draft_project_date_error.get_untracked().is_some() {
            st.draft_project_date_error.set(None);
        }
    });

    let top_bar = {
        let on_back = dismiss.clone();
        let on_submit = submit_proj;
        dynamic(move || {
            let top_pad = store.viewport_chrome_memo.get().safe_top;
            let ok = !st.draft_project_name.get().trim().is_empty() && !st.busy.get();
            let title = store.tr(if editing_id.is_some() {
                "issuesProjectEditTitle"
            } else {
                "issuesNewProject"
            });
            let cta = store.tr(if editing_id.is_some() {
                "issuesProjectSaveBtn"
            } else {
                "issuesProjectCreateBtn"
            });
            ui_row(8.0)
                .flex_shrink_0()
                .w_full()
                .pt(px(top_pad + 8.0))
                .pb(px(10.0))
                .px(px(12.0))
                .bg(P::surface())
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    super::flex_min0(ui_row(6.0).items_center())
                        .child(
                            ui_icon_btn(
                                "issues-m-proj-form-back",
                                I::ArrowLeft,
                                18.0,
                                40.0,
                                R::FULL,
                                P::ink(),
                                false,
                                on_back.clone(),
                            )
                            .flex_shrink_0(),
                        )
                        .child(super::trunc_flex(ui_heading(title, T::SUBHEAD, P::ink()))),
                )
                .child(oarchat_action_button(
                    "issues-m-proj-form-submit",
                    None,
                    cta,
                    V::Primary,
                    vp,
                    ok,
                    false,
                    true,
                    on_submit,
                ))
        })
    };

    // Inline chip/row pickers on mobile so 320px·130% never clips an anchored popup.
    let status_selector = dynamic(move || {
        let cur = st.draft_project_status.get();
        let mut row = ui_row(6.0).w_full().flex_wrap();
        for &status in ALL_ISSUE_PROJECT_STATUSES {
            let active = cur == status;
            let (fg, bg, border, _) = project_status_colors(status);
            row = row.child(
                ui_pressable(&format!("issues-m-pf-st-{status}"), move || {
                    st.draft_project_status.set(status.to_string());
                })
                .min_h(px(32.0))
                .px(px(10.0))
                .rounded(px(R::FULL))
                .bg(if active { bg } else { P::surface() })
                .border_1()
                .border_color(if active { border } else { P::line() })
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.tr(project_status_label_key(status)),
                    T::MICRO,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { fg } else { P::ink2() },
                )),
            );
        }
        row
    });

    let lead_selector = dynamic(move || {
        let cur = st.draft_project_lead_id.get();
        let mut choices: Vec<(Option<Uuid>, String)> = vec![(None, store.tr("issuesUnassigned"))];
        store.members.with(|ms| {
            for m in ms {
                choices.push((Some(m.id), m.display_name.clone()));
            }
        });
        let mut row = ui_row(6.0).w_full().flex_wrap();
        for (uid_opt, label) in choices {
            let active = cur == uid_opt;
            let slug = uid_opt
                .map(|u| u.to_string())
                .unwrap_or_else(|| "none".into());
            row = row.child(
                ui_pressable(&format!("issues-m-pf-lead-{slug}"), move || {
                    st.draft_project_lead_id.set(uid_opt);
                })
                .min_h(px(32.0))
                .px(px(10.0))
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
                )),
            );
        }
        row
    });

    let channel_selector = dynamic(move || {
        let cur = st.draft_project_channel_id.get();
        let mut choices: Vec<(Option<Uuid>, String)> =
            vec![(None, store.tr("issuesProjectNoChannel"))];
        store.channels.with(|chs| {
            for c in chs.iter().filter(|c| !c.is_direct()).take(10) {
                choices.push((Some(c.id), format!("#{}", c.name)));
            }
        });
        let mut row = ui_row(6.0).w_full().flex_wrap();
        for (cid_opt, label) in choices {
            let active = cur == cid_opt;
            let slug = cid_opt
                .map(|u| u.to_string())
                .unwrap_or_else(|| "none".into());
            row = row.child(
                ui_pressable(&format!("issues-m-pf-ch-{slug}"), move || {
                    st.draft_project_channel_id.set(cid_opt);
                })
                .min_h(px(32.0))
                .px(px(10.0))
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
                )),
            );
        }
        row
    });

    let notebook_selector = dynamic(move || {
        let cur_id = st.draft_project_notebook_id.get();
        let cur_title = st.draft_project_notebook_title.get();
        let notes = shared_channel_notes(store);
        let mut row = ui_row(6.0).w_full().flex_wrap();
        let none_active = cur_id.is_none() && cur_title.is_none();
        row = row.child(
            ui_pressable("issues-m-pf-nb-none", move || {
                st.draft_project_notebook_id.set(None);
                st.draft_project_notebook_title.set(None);
            })
            .min_h(px(32.0))
            .px(px(10.0))
            .rounded(px(R::FULL))
            .bg(if none_active {
                P::accent_soft()
            } else {
                P::surface()
            })
            .border_1()
            .border_color(if none_active {
                P::accent_border()
            } else {
                P::line()
            })
            .items_center()
            .justify_center()
            .child(ui_txt(
                store.tr("issuesProjectNoNotebook"),
                T::MICRO,
                if none_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if none_active { P::accent() } else { P::ink2() },
            )),
        );
        if let Some(ref existing_title) = cur_title
            && !existing_title.trim().is_empty()
            && !notes
                .iter()
                .any(|(nid, t)| cur_id == Some(*nid) || t == existing_title)
        {
            let t_keep = existing_title.clone();
            row = row.child(
                ui_pressable("issues-m-pf-nb-current", move || {
                    st.draft_project_notebook_id.set(cur_id);
                    st.draft_project_notebook_title.set(Some(t_keep.clone()));
                })
                .min_h(px(32.0))
                .px(px(10.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .justify_center()
                .child(ui_txt(
                    existing_title.clone(),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )),
            );
        }
        for (nid, title) in notes.into_iter().take(8) {
            let active = cur_id == Some(nid);
            let t_click = title.clone();
            row = row.child(
                ui_pressable(&format!("issues-m-pf-nb-{nid}"), move || {
                    st.draft_project_notebook_id.set(Some(nid));
                    st.draft_project_notebook_title.set(Some(t_click.clone()));
                })
                .min_h(px(32.0))
                .px(px(10.0))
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
                    title,
                    T::MICRO,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if active { P::accent() } else { P::ink2() },
                )),
            );
        }
        row
    });

    let dates_block = {
        let s_input = oarchat_dialog_field(
            store.tr("issuesProjectFieldStartDate"),
            None,
            render_date_picker_trigger(
                store,
                "issues-m-proj-start",
                None,
                st.draft_project_start_date,
                move || mobile_cal_open.get() == Some(true),
                true,
                move || {
                    if mobile_cal_open.get_untracked() == Some(true) {
                        mobile_cal_open.set(None);
                    } else {
                        sync_calendar_month_for_field(store, true);
                        mobile_cal_open.set(Some(true));
                    }
                },
            ),
        );
        let t_input = oarchat_dialog_field(
            store.tr("issuesProjectFieldTargetDate"),
            None,
            render_date_picker_trigger(
                store,
                "issues-m-proj-target",
                None,
                st.draft_project_target_date,
                move || mobile_cal_open.get() == Some(false),
                true,
                move || {
                    if mobile_cal_open.get_untracked() == Some(false) {
                        mobile_cal_open.set(None);
                    } else {
                        sync_calendar_month_for_field(store, false);
                        mobile_cal_open.set(Some(false));
                    }
                },
            ),
        );
        let pair_row = if vp.width < 360.0 {
            ui_col(10.0).w_full().child(s_input).child(t_input)
        } else {
            ui_row(10.0)
                .w_full()
                .child(view().flex_1().min_w(px(0.0)).child(s_input))
                .child(view().flex_1().min_w(px(0.0)).child(t_input))
        };
        ui_col(8.0).w_full().child(pair_row).child(dynamic(move || {
            if let Some(is_start) = mobile_cal_open.get() {
                render_project_calendar_card(store, is_start, true, Some(mobile_cal_open))
            } else {
                view()
            }
        }))
    };

    let bottom_pad = store.viewport_chrome_memo.get_untracked().safe_bottom + 28.0;
    let mut form_card = ui_col(14.0)
        .w_full()
        .child(oarchat_dialog_field(
            store.tr("issuesPropProject"),
            None,
            oarchat_input(
                "issues-m-proj-name",
                st.draft_project_name,
                &store.tr("issuesProjectNamePlaceholder"),
                vp,
                false,
            )
            .element_ref(&name_ref)
            .w_full(),
        ))
        .child(oarchat_dialog_field(
            store.tr("issuesProjectDescLabel"),
            None,
            oarchat_textarea(
                "issues-m-proj-desc",
                st.draft_project_desc,
                &store.tr("issuesProjectDescPlaceholder"),
                vp,
                72.0,
                160.0,
            )
            .element_ref(&desc_ref)
            .w_full(),
        ))
        .child(oarchat_dialog_field(
            store.tr("issuesProjectFieldStatus"),
            None,
            status_selector,
        ))
        .child(oarchat_dialog_field(
            store.tr("issuesProjectFieldLead"),
            None,
            lead_selector,
        ))
        .child(
            ui_col(8.0)
                .w_full()
                .child(dates_block)
                .child(render_quick_schedule_row(store))
                .child(dynamic(move || {
                    if let Some(err) = st.draft_project_date_error.get() {
                        view().child(ui_txt(err, T::MICRO, FontWeight::MEDIUM, P::red_text()))
                    } else {
                        view()
                    }
                })),
        )
        .child(oarchat_dialog_field(
            store.tr("issuesProjectFieldChannel"),
            None,
            channel_selector,
        ))
        .child(oarchat_dialog_field(
            store.tr("issuesProjectFieldNotebook"),
            Some(
                ui_txt(
                    store.tr("issuesProjectNotebookSharedHint"),
                    T::MICRO,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .into_element(),
            ),
            notebook_selector,
        ));

    if let Some(pid) = editing_id {
        let cur_name = st.draft_project_name.get_untracked();
        form_card = form_card.child(
            ui_pressable("issues-m-proj-form-delete", move || {
                let n = {
                    let live = st.draft_project_name.get_untracked();
                    if live.trim().is_empty() {
                        cur_name.clone()
                    } else {
                        live
                    }
                };
                st.modal.set(IssuesModal::ConfirmDeleteProject {
                    project_id: pid,
                    name: n,
                });
            })
            .w_full()
            .min_h(px(44.0))
            .rounded(px(R::MD))
            .bg(P::red_soft())
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(6.0))
            .child(tide_icon(I::Trash, 14.0, P::red_text()))
            .child(ui_txt(
                store.tr("issuesProjectDeleteBtn"),
                T::SUBHEAD,
                FontWeight::SEMIBOLD,
                P::red_text(),
            )),
        );
    }

    ui_col(0.0)
        .test_id("issues-mobile-project-form")
        .absolute()
        .inset_0()
        .bg(P::canvas())
        .child(top_bar)
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(
                    view()
                        .w_full()
                        .px(px(12.0))
                        .pt(px(12.0))
                        .pb(px(bottom_pad))
                        .child(
                            ui_card(14.0, R::MD)
                                .w_full()
                                .bg(P::surface())
                                .border_1()
                                .border_color(P::line())
                                .child(form_card),
                        ),
                ),
        )
}

/// Mobile 4-group Quiet Precision Navigation Bottom Sheet (1:1 parity with Desktop Issues Sidebar):
/// Personal (Triage, My Issues) · Workspace (All, Active Cycle, Roadmap) · Projects (+ New) · Linked Channels.
pub fn render_mobile_nav_switcher_sheet(
    store: ClientStore,
    vp: ViewportProfile,
    dismiss: impl Fn() + Copy + 'static,
) -> View {
    let st = store.issues;
    let is_guest = store.is_workspace_guest();
    let me_id = store.current_user_id.get_untracked();
    let cur_tab = st.mobile_tab.get_untracked();
    let cur_proj = st.mobile_project_id.get_untracked();
    let cur_ch = st.mobile_channel_filter.get_untracked();

    let (triage_n, mine_n, all_n, cycle_n, proj_n, ch_counts) = st.issues.with_untracked(|list| {
        let active_cyc = st
            .cycles
            .with_untracked(|cs| cs.iter().find(|c| c.status == "active").map(|c| c.id));
        let mut tr = 0usize;
        let mut mi = 0usize;
        let mut al = 0usize;
        let mut cy = 0usize;
        let mut ch_map: BTreeMap<Uuid, usize> = BTreeMap::new();
        let now = Utc::now();
        for i in list {
            if i.status == ISSUE_STATUS_TRIAGE {
                if is_issue_active_triage(i, now) {
                    tr += 1;
                }
            } else {
                al += 1;
                if me_id.is_some() && i.assignee_id == me_id {
                    mi += 1;
                }
                if active_cyc.is_some() && i.cycle_id == active_cyc {
                    cy += 1;
                }
                if let Some(cid) = i.channel_id {
                    *ch_map.entry(cid).or_insert(0) += 1;
                }
            }
        }
        let pn = st.projects.with_untracked(Vec::len);
        (tr, mi, al, cy, pn, ch_map)
    });

    let nav_sheet_row = |id: &str,
                         icon_view: View,
                         label: String,
                         count_text: Option<String>,
                         amber_badge: bool,
                         active: bool,
                         has_bottom_border: bool,
                         on_tap: Box<dyn Fn()>| {
        let mut r = ui_pressable(id, on_tap)
            .w_full()
            .min_h(px(44.0))
            .px(px(12.0))
            .py(px(8.0))
            .overflow_hidden()
            .bg(if active {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .child(
                super::flex_min0(ui_row(10.0).items_center())
                    .child(icon_view)
                    .child(
                        super::trunc_flex(ui_txt(
                            label,
                            T::SUBHEAD,
                            if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if active { P::accent() } else { P::ink2() },
                        ))
                        .test_id(&format!("{id}-label")),
                    ),
            );
        if has_bottom_border {
            r = r.border_b_1().border_color(P::line());
        }
        let mut trailing = ui_row(6.0)
            .test_id(&format!("{id}-trailing"))
            .flex_shrink_0()
            .items_center();
        if let Some(ct) = count_text {
            if amber_badge {
                trailing = trailing.child(
                    view()
                        .min_w(px(20.0))
                        .h(px(18.0))
                        .px(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::amber_soft())
                        .items_center()
                        .justify_center()
                        .child(
                            text(ct)
                                .font_family(F::MONO)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(P::amber_text()),
                        ),
                );
            } else {
                trailing = trailing.child(
                    text(ct)
                        .font_family(F::MONO)
                        .text_size(px(11.0))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if active { P::accent() } else { P::ink4() }),
                );
            }
        }
        if active {
            trailing = trailing.child(tide_icon(I::Check, 13.5, P::accent()));
        }
        r.child(trailing)
    };

    let icon_slot = |ic: I, active: bool| {
        view()
            .w(px(16.0))
            .h(px(16.0))
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .child(tide_icon(
                ic,
                14.5,
                if active { P::accent() } else { P::ink3() },
            ))
    };

    let select_tab = move |tab: MobileIssuesTab| {
        batch(|| {
            st.mobile_tab.set(tab);
            st.mobile_project_id.set(None);
            st.mobile_channel_filter.set(None);
            st.close_modal();
        });
    };

    let is_root_tab = cur_proj.is_none() && cur_ch.is_none();
    let personal_group = ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(nav_sheet_row(
            "issues-m-nav-triage",
            icon_slot(
                if is_guest { I::Lock } else { I::Inbox },
                is_root_tab && cur_tab == MobileIssuesTab::Triage,
            ),
            store.tr("issuesTriage"),
            if is_guest {
                Some("403".into())
            } else if triage_n > 0 {
                Some(triage_n.to_string())
            } else {
                None
            },
            true,
            is_root_tab && cur_tab == MobileIssuesTab::Triage,
            true,
            Box::new(move || select_tab(MobileIssuesTab::Triage)),
        ))
        .child(nav_sheet_row(
            "issues-m-nav-mine",
            icon_slot(I::User, is_root_tab && cur_tab == MobileIssuesTab::MyIssues),
            store.tr("issuesMyIssues"),
            if mine_n > 0 {
                Some(mine_n.to_string())
            } else {
                None
            },
            false,
            is_root_tab && cur_tab == MobileIssuesTab::MyIssues,
            false,
            Box::new(move || select_tab(MobileIssuesTab::MyIssues)),
        ));

    let workspace_group = ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(nav_sheet_row(
            "issues-m-nav-all",
            icon_slot(
                I::ListChecks,
                is_root_tab && cur_tab == MobileIssuesTab::AllIssues,
            ),
            store.tr("issuesAllIssues"),
            if all_n > 0 {
                Some(all_n.to_string())
            } else {
                None
            },
            false,
            is_root_tab && cur_tab == MobileIssuesTab::AllIssues,
            true,
            Box::new(move || select_tab(MobileIssuesTab::AllIssues)),
        ))
        .child(nav_sheet_row(
            "issues-m-nav-cycle",
            icon_slot(
                I::RefreshCw,
                is_root_tab && cur_tab == MobileIssuesTab::ActiveCycle,
            ),
            store.tr("issuesActiveCycle"),
            if cycle_n > 0 {
                Some(cycle_n.to_string())
            } else {
                None
            },
            false,
            is_root_tab && cur_tab == MobileIssuesTab::ActiveCycle,
            true,
            Box::new(move || select_tab(MobileIssuesTab::ActiveCycle)),
        ))
        .child(nav_sheet_row(
            "issues-m-nav-projects",
            icon_slot(
                if is_guest { I::Lock } else { I::Layers },
                is_root_tab && cur_tab == MobileIssuesTab::Projects,
            ),
            store.tr("issuesProjects"),
            if is_guest {
                Some("403".into())
            } else if proj_n > 0 {
                Some(proj_n.to_string())
            } else {
                None
            },
            is_guest,
            is_root_tab && cur_tab == MobileIssuesTab::Projects,
            false,
            Box::new(move || select_tab(MobileIssuesTab::Projects)),
        ));

    let mut sections = ui_col(12.0)
        .w_full()
        .child(
            ui_col(5.0)
                .w_full()
                .child(view().px(px(6.0)).child(ui_txt(
                    store.tr("issuesSidebarGroupPersonal"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )))
                .child(personal_group),
        )
        .child(
            ui_col(5.0)
                .w_full()
                .child(view().px(px(6.0)).child(ui_txt(
                    store.tr("issuesSidebarGroupWorkspace"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )))
                .child(workspace_group),
        );

    if !is_guest {
        let sorted_projs = st.projects.with_untracked(|ps| sorted_sidebar_projects(ps));
        let mut proj_card = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden();
        let total_p = sorted_projs.len();
        for (idx, proj) in sorted_projs.into_iter().take(8).enumerate() {
            let pid = proj.id;
            let active = cur_proj == Some(pid);
            let cnt_str = if proj.issue_count > 0 {
                format!("{}/{}", proj.done_count, proj.issue_count)
            } else {
                "0".to_string()
            };
            let is_last = idx + 1 == total_p.min(8);
            proj_card = proj_card.child(nav_sheet_row(
                &format!("issues-m-nav-proj-{pid}"),
                project_micro_ring(&proj),
                proj.name.clone(),
                Some(cnt_str),
                false,
                active,
                !is_last,
                Box::new(move || {
                    batch(|| {
                        st.mobile_tab.set(MobileIssuesTab::Projects);
                        st.mobile_project_id.set(Some(pid));
                        st.mobile_channel_filter.set(None);
                        st.close_modal();
                    });
                }),
            ));
        }
        let proj_hdr = ui_row(8.0)
            .w_full()
            .px(px(6.0))
            .items_center()
            .justify_between()
            .child(ui_txt(
                store.tr("issuesSidebarGroupProjects"),
                T::MICRO,
                FontWeight::SEMIBOLD,
                P::ink3(),
            ))
            .child(
                ui_pressable("issues-m-nav-new-proj", move || {
                    st.prepare_create_project_draft();
                    st.modal
                        .set(IssuesModal::MobileProjectForm { project_id: None });
                })
                .flex_row()
                .items_center()
                .gap(px(3.0))
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(R::SM))
                .child(tide_icon(I::Plus, 12.0, P::accent()))
                .child(ui_txt(
                    store.tr("issuesNewBtn"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )),
            );
        if total_p > 0 {
            sections = sections.child(ui_col(5.0).w_full().child(proj_hdr).child(proj_card));
        } else {
            sections = sections.child(proj_hdr);
        }
    }

    let channels: Vec<(Uuid, String)> = store.channels.with_untracked(|chs| {
        chs.iter()
            .filter(|c| !c.is_direct())
            .map(|c| (c.id, c.name.clone()))
            .take(8)
            .collect()
    });
    if !channels.is_empty() {
        let mut ch_card = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden();
        let ch_len = channels.len();
        for (idx, (cid, cname)) in channels.into_iter().enumerate() {
            let active = cur_ch == Some(cid);
            let cnt = ch_counts.get(&cid).copied().unwrap_or(0);
            ch_card = ch_card.child(nav_sheet_row(
                &format!("issues-m-nav-ch-{cid}"),
                icon_slot(I::Hash, active),
                cname,
                if cnt > 0 { Some(cnt.to_string()) } else { None },
                false,
                active,
                idx + 1 < ch_len,
                Box::new(move || {
                    batch(|| {
                        st.mobile_tab.set(MobileIssuesTab::AllIssues);
                        st.mobile_project_id.set(None);
                        st.mobile_channel_filter.set(Some(cid));
                        st.close_modal();
                    });
                }),
            ));
        }
        sections = sections.child(
            ui_col(5.0)
                .w_full()
                .child(view().px(px(6.0)).child(ui_txt(
                    store.tr("issuesLinkedChannels"),
                    T::MICRO,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )))
                .child(ch_card),
        );
    }

    if !is_guest {
        let lbl_cnt = st.workspace_labels.with_untracked(Vec::len);
        let mgr_card = ui_col(0.0)
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .child(nav_sheet_row(
                "issues-m-nav-labels",
                icon_slot(I::Bookmark, false),
                store.tr("issuesLabelManageEntry"),
                if lbl_cnt > 0 {
                    Some(lbl_cnt.to_string())
                } else {
                    None
                },
                false,
                false,
                false,
                Box::new(move || {
                    batch(|| {
                        st.label_mgr_search.set(String::new());
                        st.label_mgr_edit_id.set(None);
                        st.modal.set(IssuesModal::ManageLabels);
                    });
                }),
            ));
        sections = sections.child(mgr_card);
    }

    let chrome = store.viewport_chrome_memo.get_untracked();
    let sheet_panel = ui_col(10.0)
        .test_id("issues-mobile-nav-sheet")
        .w_full()
        .max_w(px(520.0))
        .max_h(relative(0.82))
        .pt(px(10.0))
        .pl(px(chrome.safe_left + 12.0))
        .pr(px(chrome.safe_right + 12.0))
        .pb(px(chrome.safe_bottom + 14.0))
        .bg(P::canvas())
        .border_t_1()
        .border_color(P::line_strong())
        .rounded_t(px(20.0))
        .shadow_lg()
        .on_press(|_: &()| {})
        .child(
            view().flex_shrink_0().w_full().items_center().child(
                view()
                    .w(px(36.0))
                    .h(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(P::ink4()),
            ),
        )
        .child(
            ui_row(8.0)
                .flex_shrink_0()
                .w_full()
                .px(px(4.0))
                .items_center()
                .justify_between()
                .child(ui_heading(
                    store.tr("issuesMobileNavSwitcherTitle"),
                    T::SUBHEAD,
                    P::ink(),
                ))
                .child(oarchat_button(
                    "issues-mobile-nav-done",
                    store.tr("issuesMobileNavDone"),
                    V::Secondary,
                    vp,
                    dismiss,
                )),
        )
        .child(
            scroll()
                .flex_1()
                .w_full()
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(sections),
        );

    view()
        .test_id("issues-mobile-nav-scrim")
        .absolute()
        .inset_0()
        .bg(P::backdrop())
        .flex_col()
        .items_center()
        .justify_end()
        .on_press(move |_: &()| dismiss())
        .child(sheet_panel)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roadmap_window_and_bar_span_handle_scheduled_partial_and_unscheduled() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 31).unwrap();
        let win = build_roadmap_window(today);
        assert_eq!(win.months.len(), 4);
        assert_eq!(win.months[0].key, "2026-12");
        assert!(win.months[0].is_current);
        assert_eq!(win.months[0].quarter, "Q4");
        assert_eq!(win.months[1].key, "2027-01");
        assert_eq!(win.months[1].quarter, "Q1");
        assert_eq!(win.months[3].key, "2027-03");
        let tf = win.today_frac.expect("today falls inside offset=0 window");
        assert!(tf > 0.20 && tf < 0.27);

        let future_win = build_roadmap_window_with_offset(today, 4);
        assert_eq!(future_win.months[0].key, "2027-04");
        assert_eq!(future_win.today_frac, None);

        let base = IssueProjectDto {
            id: Uuid::new_v4(),
            workspace_id: Uuid::new_v4(),
            name: "Demo".into(),
            description: String::new(),
            status: ISSUE_PROJECT_STATUS_IN_PROGRESS.into(),
            lead_id: None,
            lead_name: None,
            start_date: Some("2026-12-05".into()),
            target_date: Some("2027-01-18".into()),
            channel_id: None,
            channel_name: None,
            notebook_note_id: None,
            notebook_title: None,
            issue_count: 10,
            done_count: 5,
            created_at: Utc::now(),
        };
        match classify_project_track_item(&win, &base) {
            RoadmapTrackItem::Bar {
                left_frac,
                width_frac,
                label,
            } => {
                assert!(left_frac >= 0.0 && left_frac + width_frac <= 0.995);
                assert_eq!(label, "12/5-1/18");
            }
            other => panic!("expected Bar, got {other:?}"),
        }

        let mut same_month = base.clone();
        same_month.start_date = Some("2026-12-02".into());
        same_month.target_date = Some("2026-12-28".into());
        match classify_project_track_item(&win, &same_month) {
            RoadmapTrackItem::Bar { label, .. } => assert_eq!(label, "12/2-28"),
            other => panic!("expected same-month Bar, got {other:?}"),
        }

        let mut target_only = base.clone();
        target_only.start_date = None;
        target_only.target_date = Some("2027-02-15".into());
        assert!(matches!(
            classify_project_track_item(&win, &target_only),
            RoadmapTrackItem::Bar { .. }
        ));

        let mut far_future = base.clone();
        far_future.start_date = Some("2027-07-01".into());
        far_future.target_date = Some("2027-08-15".into());
        assert!(matches!(
            classify_project_track_item(&win, &far_future),
            RoadmapTrackItem::OffWindowAfter {
                target_offset: 7,
                ..
            }
        ));

        let mut far_past = base.clone();
        far_past.start_date = Some("2026-06-01".into());
        far_past.target_date = Some("2026-07-15".into());
        assert!(matches!(
            classify_project_track_item(&win, &far_past),
            RoadmapTrackItem::OffWindowBefore {
                target_offset: -6,
                ..
            }
        ));

        let mut unsched = base;
        unsched.start_date = None;
        unsched.target_date = None;
        assert_eq!(
            classify_project_track_item(&win, &unsched),
            RoadmapTrackItem::Unscheduled
        );

        assert_eq!(quick_end_of_month(today), "2026-12-31");
        assert_eq!(quick_end_of_next_month(today), "2027-01-31");
        assert_eq!(quick_end_of_quarter(today), "2026-12-31");

        // Calendar grid: always 42 cells starting on Monday
        let grid = build_calendar_month_grid(2027, 1);
        assert_eq!(grid.len(), 42);
        assert_eq!(grid[0].0.weekday(), chrono::Weekday::Mon);
        let jan1 = NaiveDate::from_ymd_opt(2027, 1, 1).unwrap();
        let jan31 = NaiveDate::from_ymd_opt(2027, 1, 31).unwrap();
        assert!(grid.iter().any(|&(d, in_m)| d == jan1 && in_m));
        assert!(grid.iter().any(|&(d, in_m)| d == jan31 && in_m));
        assert_eq!(grid.iter().filter(|&&(_, in_m)| in_m).count(), 31);

        // Sidebar active-first sort: in_progress -> near_launch -> planned (higher volume first) -> completed
        let mk_p = |name: &str, status: &str, cnt: u32| IssueProjectDto {
            id: Uuid::new_v4(),
            workspace_id: Uuid::new_v4(),
            name: name.into(),
            description: String::new(),
            status: status.into(),
            lead_id: None,
            lead_name: None,
            start_date: None,
            target_date: None,
            channel_id: None,
            channel_name: None,
            notebook_note_id: None,
            notebook_title: None,
            issue_count: cnt,
            done_count: 0,
            created_at: Utc::now(),
        };
        let sorted = sorted_sidebar_projects(&[
            mk_p("Zero Planned", ISSUE_PROJECT_STATUS_PLANNED, 0),
            mk_p("Done Proj", ISSUE_PROJECT_STATUS_COMPLETED, 10),
            mk_p("Active Proj", ISSUE_PROJECT_STATUS_IN_PROGRESS, 4),
            mk_p("Near Launch", ISSUE_PROJECT_STATUS_NEAR_LAUNCH, 5),
            mk_p("Busy Planned", ISSUE_PROJECT_STATUS_PLANNED, 3),
        ]);
        let names: Vec<&str> = sorted.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Active Proj",
                "Near Launch",
                "Busy Planned",
                "Zero Planned",
                "Done Proj"
            ]
        );
    }
}
