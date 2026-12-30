//! Project-first Workspaces Sidebar for OarChat Pilot (Desktop & Tablet).
//!
//! Renders seamlessly on `P::canvas()` beside the Left Icon Rail on Desktop Flat Floating
//! Island (zero double sidebar!), or on `P::sheet_bg()` inside Book/standalone layouts:
//! - Default grouping: **By Project** (collapsible Project headers with square leading mark).
//! - When grouped by **Status** or **Flat**, each row renders the project square tile with
//!   status overlay so project context is never lost.
//! - Top utility row: Back to Apps, Pin-to-Rail, `+ Project`, `+ Host`, Display Prefs, Collapse.
//! - Rows show `1-9` shortcut keycaps (and relative age like `4m`/`2h` beyond 9), pin toggle,
//!   and meta strip (`branch · host · PR · CI`, optional `+adds -dels`).
//! - Inline `+ New workspace` row + 1-line fleet utilization bar.

use crate::pilot_api;
use crate::pilot_state::{PilotGroupBy, PilotModal, PilotPopoverPlacement, PilotSurface};
use crate::pilot_view::pilot_anchor_pressable;
use crate::row_hover_wash;
use crate::state::{ClientStore, WorkspaceAppId};
use chrono::{DateTime, Utc};
use nsh_core::prelude::*;
use oarchat_protocol::{PilotProjectDto, PilotWorkspaceDto};
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    TideAdaptivePalette as P, TideIcon as I, oarchat_progress_ring, oarchat_tooltip, tide_icon,
    ui_col, ui_pressable, ui_row, ui_txt,
};

pub(crate) fn project_badge_colors(accent: &str) -> (AdaptiveColor, AdaptiveColor) {
    match accent {
        "amber" => (P::amber_soft(), P::amber_text()),
        "sage" => (P::green_soft(), P::green_text()),
        "violet" => (P::purple_soft(), P::purple()),
        "slate" => (P::accent_soft(), P::accent()),
        _ => (P::ink(), P::on_ink()),
    }
}

pub(crate) fn format_compact_age(ts: DateTime<Utc>) -> String {
    let secs = (Utc::now() - ts).num_seconds().max(0);
    if secs < 60 {
        "now".to_string()
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

pub(crate) fn workspace_leading_indicator(status: &str) -> View {
    match status {
        "working" => oarchat_progress_ring(68, 13.0, P::accent(), P::line_strong()),
        "needs_input" => view()
            .flex_shrink_0()
            .w(px(13.0))
            .h(px(13.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(7.5))
                    .h(px(7.5))
                    .rounded(px(R::FULL))
                    .bg(P::amber()),
            ),
        "review" => view()
            .flex_shrink_0()
            .w(px(13.0))
            .h(px(13.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(7.5))
                    .h(px(7.5))
                    .rounded(px(R::FULL))
                    .bg(P::green_dot()),
            ),
        _ => view()
            .flex_shrink_0()
            .w(px(13.0))
            .h(px(13.0))
            .items_center()
            .justify_center()
            .child(
                view()
                    .w(px(6.5))
                    .h(px(6.5))
                    .rounded(px(R::FULL))
                    .bg(P::ink4()),
            ),
    }
}

fn render_project_leading(project: Option<&PilotProjectDto>, status: &str) -> View {
    let (badge_bg, badge_fg) = project
        .map(|p| project_badge_colors(&p.accent_kind))
        .unwrap_or_else(|| (P::ink(), P::on_ink()));
    let badge_lbl = project
        .map(|p| {
            if p.icon_badge.is_empty() {
                "P".to_string()
            } else {
                p.icon_badge.clone()
            }
        })
        .unwrap_or_else(|| "P".to_string());
    let dot_col = match status {
        "needs_input" => Some(P::amber()),
        "working" => Some(P::accent()),
        "review" => Some(P::green_dot()),
        _ => None,
    };

    let mut box_v = view()
        .relative()
        .flex_shrink_0()
        .w(px(19.0))
        .h(px(19.0))
        .rounded(px(5.0))
        .bg(badge_bg)
        .items_center()
        .justify_center()
        .child(ui_txt(badge_lbl, 9.5, FontWeight::SEMIBOLD, badge_fg));
    if let Some(col) = dot_col {
        box_v = box_v.child(
            view()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(R::FULL))
                .bg(col)
                .border_1()
                .border_color(P::surface()),
        );
    }
    box_v
}

#[allow(clippy::too_many_arguments)]
fn render_workspace_row(
    store: ClientStore,
    ws: &PilotWorkspaceDto,
    project: Option<&PilotProjectDto>,
    show_project_tile: bool,
    shortcut_idx: Option<usize>,
    show_diff: bool,
    active_id: Option<&str>,
    touch: bool,
) -> View {
    let is_active = active_id == Some(ws.id.as_str())
        && store.pilot.surface.get_untracked() == PilotSurface::Session;
    let ws_id = ws.id.clone();
    let ws_id_pin = ws.id.clone();
    let is_pinned = ws.pinned;
    let branch_label = ws.branch.clone();
    let host_label = ws.host_name.clone();
    let pr_number = ws.pr_number;
    let pr_status = ws.pr_status.clone();
    let ci_status = ws.ci_status.clone();
    let adds = ws.additions;
    let dels = ws.deletions;

    let mut meta = ui_row(6.0).w_full().min_w(px(0.0));
    if !branch_label.is_empty() {
        meta = meta.child(
            ui_row(3.0)
                .min_w(px(0.0))
                .child(tide_icon(I::GitBranch, 11.0, P::ink4()))
                .child(
                    ui_txt(branch_label, T::MICRO, FontWeight::NORMAL, P::ink3())
                        .font_family(TideFontFamilies::MONO)
                        .truncate(),
                ),
        );
    }
    if !host_label.is_empty() {
        meta = meta.child(
            ui_row(3.0)
                .flex_shrink_0()
                .child(tide_icon(I::Laptop, 10.5, P::ink4()))
                .child(ui_txt(host_label, T::MICRO, FontWeight::NORMAL, P::ink3()).truncate()),
        );
    }
    if let Some(pr_num) = pr_number {
        let pr_color = match pr_status.as_deref() {
            Some("merged") => P::purple(),
            Some("open") => P::green_text(),
            _ => P::ink3(),
        };
        let pr_suffix = match pr_status.as_deref() {
            Some("merged") => format!("#{pr_num} {}", store.tr("pilotPrMerged")),
            _ => format!("#{pr_num}"),
        };
        meta = meta.child(
            ui_row(2.5)
                .flex_shrink_0()
                .child(tide_icon(I::GitPullRequest, 10.5, pr_color))
                .child(ui_txt(pr_suffix, T::MICRO, FontWeight::MEDIUM, pr_color)),
        );
    }
    if let Some(ci) = ci_status.as_deref() {
        match ci {
            "passed" => {
                meta = meta.child(
                    ui_row(2.5)
                        .flex_shrink_0()
                        .child(tide_icon(I::CheckCircle, 10.5, P::green_text()))
                        .child(ui_txt(
                            store.tr("pilotCiPassed"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::green_text(),
                        )),
                );
            }
            "failed" => {
                meta = meta.child(
                    ui_row(2.5)
                        .flex_shrink_0()
                        .child(tide_icon(I::AlertCircle, 10.5, P::red_text()))
                        .child(ui_txt(
                            store.tr("pilotCiFailed"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::red_text(),
                        )),
                );
            }
            _ => {}
        }
    }
    if show_diff && (adds > 0 || dels > 0) {
        meta = meta.child(
            ui_row(3.0)
                .flex_shrink_0()
                .child(
                    ui_txt(
                        format!("+{adds}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::diff_add_text(),
                    )
                    .font_family(TideFontFamilies::MONO),
                )
                .child(
                    ui_txt(
                        format!("-{dels}"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::diff_del_text(),
                    )
                    .font_family(TideFontFamilies::MONO),
                ),
        );
    }

    let leading = if show_project_tile {
        render_project_leading(project, &ws.status)
    } else {
        workspace_leading_indicator(&ws.status)
    };

    let mut top_row = ui_row(7.0).w_full().min_w(px(0.0)).child(leading).child(
        ui_txt(
            ws.title.clone(),
            T::SUBHEAD,
            if is_active || ws.unread {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if is_active { P::ink() } else { P::ink2() },
        )
        .flex_1()
        .min_w(px(0.0))
        .truncate(),
    );

    if is_pinned {
        top_row = top_row.child(
            ui_pressable(&format!("pilot-unpin-{}", ws.id), move || {
                pilot_api::toggle_pin_pilot_workspace_action(store, ws_id_pin.clone(), false);
            })
            .w(px(18.0))
            .h(px(18.0))
            .rounded(px(R::XS))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(store.t("pilotUnpinWorkspace")))
            .child(tide_icon(I::Pin, 11.0, P::accent())),
        );
    } else if let Some(idx) = shortcut_idx.filter(|&i| i < 9) {
        top_row = top_row.child(
            view()
                .flex_shrink_0()
                .min_w(px(18.0))
                .h(px(18.0))
                .px(px(4.0))
                .rounded(px(R::XS))
                .bg(P::keycap_bg())
                .border_1()
                .border_color(P::line())
                .items_center()
                .justify_center()
                .child(
                    ui_txt(format!("{}", idx + 1), 10.5, FontWeight::MEDIUM, P::ink3())
                        .font_family(TideFontFamilies::MONO),
                ),
        );
    } else {
        top_row = top_row.child(
            ui_txt(
                format_compact_age(ws.updated_at),
                10.5,
                FontWeight::NORMAL,
                P::ink4(),
            )
            .font_family(TideFontFamilies::MONO)
            .flex_shrink_0(),
        );
    }

    let row_bg = if is_active {
        P::active_pill()
    } else {
        P::transparent()
    };
    let row_border = if is_active {
        P::line()
    } else {
        P::transparent()
    };
    let meta_indent = if show_project_tile { 26.0 } else { 20.0 };

    ui_pressable(&format!("pilot-ws-row-{}", ws.id), move || {
        pilot_api::select_pilot_workspace(store, ws_id.clone(), touch);
    })
    .w_full()
    .min_h(px(if touch { 54.0 } else { 46.0 }))
    .px(px(9.0))
    .py(px(7.0))
    .rounded(px(R::MD))
    .bg(row_bg)
    .border_1()
    .border_color(row_border)
    .hover(move |s| {
        s.bg(if is_active {
            P::active_pill()
        } else {
            row_hover_wash()
        })
    })
    .child(
        ui_col(3.0).w_full().min_w(px(0.0)).child(top_row).child(
            view()
                .pl(px(meta_indent))
                .w_full()
                .min_w(px(0.0))
                .child(meta),
        ),
    )
}

fn render_project_group_header(
    store: ClientStore,
    project: &PilotProjectDto,
    collapsed: bool,
) -> View {
    let pid = project.id.clone();
    let (badge_bg, badge_fg) = project_badge_colors(&project.accent_kind);
    let badge_label = if project.icon_badge.is_empty() {
        "P".to_string()
    } else {
        project.icon_badge.clone()
    };

    ui_pressable(&format!("pilot-proj-hdr-{}", project.id), move || {
        store.pilot.toggle_project_collapsed(&pid);
    })
    .w_full()
    .min_h(px(30.0))
    .px(px(6.0))
    .py(px(4.0))
    .rounded(px(R::SM))
    .flex_row()
    .items_center()
    .gap(px(8.0))
    .hover(|s| s.bg(row_hover_wash()))
    .child(
        view()
            .flex_shrink_0()
            .w(px(19.0))
            .h(px(19.0))
            .rounded(px(5.0))
            .bg(badge_bg)
            .items_center()
            .justify_center()
            .child(ui_txt(badge_label, 10.0, FontWeight::SEMIBOLD, badge_fg)),
    )
    .child(
        ui_txt(
            project.name.clone(),
            T::SUBHEAD,
            FontWeight::SEMIBOLD,
            P::ink(),
        )
        .flex_1()
        .min_w(px(0.0))
        .truncate(),
    )
    .child(tide_icon(
        if collapsed {
            I::ChevronRight
        } else {
            I::ChevronDown
        },
        13.0,
        P::ink4(),
    ))
}

pub fn pilot_desktop_sidebar(store: ClientStore, docked_on_canvas: bool, top_inset: f32) -> View {
    let pilot = store.pilot;
    let touch = store.viewport.get_untracked().is_touch;

    let header = ui_row(2.0)
        .w_full()
        .min_h(px(if docked_on_canvas { 44.0 } else { 38.0 }))
        .px(px(6.0))
        .py(px(6.0))
        .window_drag(docked_on_canvas && !touch)
        .child(
            ui_pressable("pilot-sidebar-back-apps", move || {
                store.dismiss_workspace_app_transient_overlays(false);
                store.active_workspace_app.set(None);
            })
            .w(px(26.0))
            .h(px(26.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(store.t("pilotBackToApps")))
            .child(tide_icon(I::ArrowLeft, 13.5, P::ink3())),
        )
        .child(
            ui_txt(
                move || store.tr("pilotWorkspacesHeading"),
                T::SUBHEAD,
                FontWeight::SEMIBOLD,
                P::ink(),
            )
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
        )
        .child(dynamic(move || {
            let pinned = store.is_workspace_app_pinned(WorkspaceAppId::Pilot);
            ui_pressable("pilot-sidebar-pin-rail", move || {
                store.toggle_pin_workspace_app(WorkspaceAppId::Pilot);
            })
            .w(px(26.0))
            .h(px(26.0))
            .rounded(px(R::SM))
            .bg(if pinned {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(if pinned {
                store.t("appsUnpinFromRail")
            } else {
                store.t("appsPinToRail")
            }))
            .child(tide_icon(
                I::Pin,
                13.0,
                if pinned { P::accent() } else { P::ink3() },
            ))
        }))
        .child(dynamic(move || {
            let group_key = match pilot.group_by.get() {
                PilotGroupBy::Project => "pilotGroupShortProject",
                PilotGroupBy::Status => "pilotGroupShortStatus",
                PilotGroupBy::Flat => "pilotGroupShortFlat",
            };
            let prefs_open = pilot.modal.get() == PilotModal::DisplayPrefs;
            pilot_anchor_pressable("pilot-sidebar-display-prefs", pilot, move |anchor| {
                pilot.open_popover(
                    PilotModal::DisplayPrefs,
                    anchor,
                    PilotPopoverPlacement::BelowEnd,
                );
            })
            .h(px(26.0))
            .px(px(5.5))
            .rounded(px(R::SM))
            .bg(if prefs_open {
                P::active_pill()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if prefs_open {
                P::accent_border()
            } else {
                P::transparent()
            })
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(3.5))
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(store.t("pilotDisplayPrefs")))
            .child(ui_txt(
                store.tr(group_key),
                10.5,
                FontWeight::MEDIUM,
                if prefs_open { P::accent() } else { P::ink4() },
            ))
            .child(tide_icon(
                I::Sliders,
                12.0,
                if prefs_open { P::accent() } else { P::ink3() },
            ))
        }))
        .child(
            ui_pressable("pilot-sidebar-collapse", move || {
                store.apps_sidebar_collapsed.set(true);
            })
            .w(px(26.0))
            .h(px(26.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(store.t("appsCollapseSidebar")))
            .child(tide_icon(I::PanelLeft, 13.5, P::ink3())),
        );

    let list_body = dynamic(move || {
        let ov_opt = pilot.overview.get();
        let group_by = pilot.group_by.get();
        let collapsed = pilot.collapsed_projects.get();
        let show_diff = pilot.show_diff_stats_in_sidebar.get();
        let host_filter = pilot.host_filter_id.get();
        let active_id = pilot.active_workspace_id.get();
        let surface = pilot.surface.get();
        let is_admin = store.is_workspace_admin_or_owner();

        let (project_count, online_host_count, filtered) = if let Some(ref ov) = ov_opt {
            let online = ov.hosts.iter().filter(|h| h.status == "online").count();
            let items: Vec<&PilotWorkspaceDto> = ov
                .workspaces
                .iter()
                .filter(|w| {
                    host_filter
                        .as_deref()
                        .is_none_or(|h| w.host_id.as_deref() == Some(h))
                })
                .collect();
            (ov.projects.len(), online, items)
        } else {
            (0, 0, Vec::new())
        };

        let mut col = ui_col(4.0).w_full().px(px(6.0)).pb(px(10.0));
        let mut shortcut_counter = 0usize;
        let show_onboarding_card = filtered.is_empty() && project_count == 0;

        if show_onboarding_card {
            let mut empty_card = ui_col(10.0)
                .w_full()
                .mt(px(4.0))
                .mb(px(4.0))
                .p(px(12.0))
                .rounded(px(R::LG))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_row(9.0)
                        .w_full()
                        .items_start()
                        .child(
                            view()
                                .flex_shrink_0()
                                .w(px(26.0))
                                .h(px(26.0))
                                .mt(px(1.0))
                                .rounded(px(7.0))
                                .bg(P::accent_soft())
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Terminal, 13.0, P::accent())),
                        )
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.tr("pilotSidebarEmptyTitle"),
                                    T::SUBHEAD,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(ui_txt(
                                    store.tr("pilotSidebarEmptyDesc"),
                                    T::MICRO,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                )),
                        ),
                )
                .child(view().w_full().h(px(1.0)).bg(P::line()));

            let mut setup_rows = ui_col(2.0).w_full();
            let proj_row = ui_pressable("pilot-sidebar-add-project", move || {
                pilot_api::open_add_project_modal_action(store);
            })
            .w_full()
            .min_h(px(30.0))
            .px(px(6.0))
            .rounded(px(R::SM))
            .flex_row()
            .items_center()
            .justify_between()
            .hover(|s| s.bg(row_hover_wash()))
            .child(
                ui_row(7.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tide_icon(I::Folder, 13.0, P::ink3()))
                    .child(
                        ui_txt(
                            store.tr("pilotAddProject"),
                            T::CAPTION,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )
                        .truncate(),
                    ),
            )
            .child(if project_count > 0 {
                view()
                    .px(px(6.0))
                    .py(px(1.0))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .child(
                        ui_txt(
                            project_count.to_string(),
                            10.5,
                            FontWeight::SEMIBOLD,
                            P::ink3(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    )
            } else {
                tide_icon(I::ChevronRight, 12.0, P::ink4())
            });
            setup_rows = setup_rows.child(proj_row);

            if is_admin {
                let host_row = ui_pressable("pilot-sidebar-add-host", move || {
                    pilot.modal.set(PilotModal::AddHost);
                })
                .w_full()
                .min_h(px(30.0))
                .px(px(6.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .justify_between()
                .hover(|s| s.bg(row_hover_wash()))
                .child(
                    ui_row(7.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tide_icon(I::Server, 13.0, P::ink3()))
                        .child(
                            ui_txt(
                                store.tr(if online_host_count > 0 {
                                    "pilotAddRemoteHost"
                                } else {
                                    "pilotAddHost"
                                }),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )
                            .truncate(),
                        ),
                )
                .child(if online_host_count > 0 {
                    ui_row(4.0)
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(R::FULL))
                        .bg(P::green_soft())
                        .child(
                            view()
                                .w(px(5.5))
                                .h(px(5.5))
                                .rounded(px(R::FULL))
                                .bg(P::green_dot()),
                        )
                        .child(
                            ui_txt(
                                online_host_count.to_string(),
                                10.5,
                                FontWeight::SEMIBOLD,
                                P::green_text(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        )
                } else {
                    tide_icon(I::ChevronRight, 12.0, P::ink4())
                });
                setup_rows = setup_rows.child(host_row);
            }

            empty_card = empty_card.child(setup_rows);
            col = col.child(empty_card);
        } else if let Some(ref ov) = ov_opt {
            match group_by {
                PilotGroupBy::Project => {
                    for proj in &ov.projects {
                        let group_ws: Vec<&PilotWorkspaceDto> = filtered
                            .iter()
                            .copied()
                            .filter(|w| w.project_id.as_deref() == Some(proj.id.as_str()))
                            .collect();
                        let is_collapsed = collapsed.contains(&proj.id);
                        col = col.child(render_project_group_header(store, proj, is_collapsed));
                        if !is_collapsed {
                            for ws in group_ws {
                                col = col.child(render_workspace_row(
                                    store,
                                    ws,
                                    Some(proj),
                                    false,
                                    Some(shortcut_counter),
                                    show_diff,
                                    active_id.as_deref(),
                                    touch,
                                ));
                                shortcut_counter += 1;
                            }
                        }
                    }
                    let orphans: Vec<&PilotWorkspaceDto> = filtered
                        .iter()
                        .copied()
                        .filter(|w| {
                            w.project_id
                                .as_deref()
                                .is_none_or(|pid| !ov.projects.iter().any(|p| p.id == pid))
                        })
                        .collect();
                    for ws in orphans {
                        col = col.child(render_workspace_row(
                            store,
                            ws,
                            None,
                            false,
                            Some(shortcut_counter),
                            show_diff,
                            active_id.as_deref(),
                            touch,
                        ));
                        shortcut_counter += 1;
                    }
                }
                PilotGroupBy::Status => {
                    let sections: &[(&str, &str)] = &[
                        ("needs_input", "pilotStatusNeedsInput"),
                        ("working", "pilotStatusWorking"),
                        ("review", "pilotStatusReview"),
                        ("idle", "pilotStatusIdle"),
                        ("done", "pilotStatusDone"),
                    ];
                    for (status_key, label_key) in sections {
                        let matching: Vec<&PilotWorkspaceDto> = filtered
                            .iter()
                            .copied()
                            .filter(|w| w.status == *status_key)
                            .collect();
                        if matching.is_empty() {
                            continue;
                        }
                        col = col.child(
                            ui_row(6.0)
                                .px(px(8.0))
                                .pt(px(8.0))
                                .pb(px(2.0))
                                .justify_between()
                                .child(ui_txt(
                                    store.tr(label_key),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::ink4(),
                                ))
                                .child(ui_txt(
                                    matching.len().to_string(),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink4(),
                                )),
                        );
                        for ws in matching {
                            let proj = ws
                                .project_id
                                .as_deref()
                                .and_then(|pid| ov.projects.iter().find(|p| p.id == pid));
                            col = col.child(render_workspace_row(
                                store,
                                ws,
                                proj,
                                true,
                                Some(shortcut_counter),
                                show_diff,
                                active_id.as_deref(),
                                touch,
                            ));
                            shortcut_counter += 1;
                        }
                    }
                }
                PilotGroupBy::Flat => {
                    for &ws in &filtered {
                        let proj = ws
                            .project_id
                            .as_deref()
                            .and_then(|pid| ov.projects.iter().find(|p| p.id == pid));
                        col = col.child(render_workspace_row(
                            store,
                            ws,
                            proj,
                            true,
                            Some(shortcut_counter),
                            show_diff,
                            active_id.as_deref(),
                            touch,
                        ));
                        shortcut_counter += 1;
                    }
                }
            }
        }

        // Inline `+ New workspace` row directly below the project tree (1:1 mockup accent highlight!)
        let nw_active = surface == PilotSurface::NewWorkspace;
        col = col.child(
            ui_pressable("pilot-sidebar-new-workspace", move || {
                pilot.open_new_workspace(touch);
                crate::pilot_api::fetch_pilot_project_worktrees_action(store);
            })
            .w_full()
            .mt(px(4.0))
            .min_h(px(34.0))
            .px(px(9.0))
            .rounded(px(R::MD))
            .bg(if nw_active {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if nw_active {
                P::accent_border()
            } else {
                P::transparent()
            })
            .flex_row()
            .items_center()
            .gap(px(7.0))
            .hover(move |s| {
                s.bg(if nw_active {
                    P::accent_soft()
                } else {
                    row_hover_wash()
                })
            })
            .child(tide_icon(
                I::Plus,
                14.0,
                if nw_active { P::accent() } else { P::ink3() },
            ))
            .child(ui_txt(
                store.tr("pilotNewWorkspace"),
                T::SUBHEAD,
                if nw_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if nw_active { P::accent() } else { P::ink2() },
            )),
        );

        // When projects or workspaces exist, offer quiet text-labeled Add Project / Connect Host actions below
        if !show_onboarding_card {
            let mut util_row = ui_row(4.0).w_full().mt(px(4.0)).child(
                ui_pressable("pilot-sidebar-add-project", move || {
                    pilot_api::open_add_project_modal_action(store);
                })
                .flex_1()
                .min_w(px(0.0))
                .h(px(28.0))
                .px(px(7.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .hover(|s| s.bg(row_hover_wash()))
                .child(tide_icon(I::Folder, 12.0, P::ink4()))
                .child(
                    ui_txt(
                        store.tr("pilotAddProject"),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )
                    .truncate(),
                ),
            );
            if is_admin {
                util_row = util_row.child(
                    ui_pressable("pilot-sidebar-add-host", move || {
                        pilot.modal.set(PilotModal::AddHost);
                    })
                    .flex_1()
                    .min_w(px(0.0))
                    .h(px(28.0))
                    .px(px(7.0))
                    .rounded(px(R::SM))
                    .flex_row()
                    .items_center()
                    .justify_center()
                    .gap(px(5.0))
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tide_icon(I::Server, 12.0, P::ink4()))
                    .child(
                        ui_txt(
                            store.tr("pilotAddHost"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )
                        .truncate(),
                    ),
                );
            }
            col = col.child(util_row);
        }

        col
    });

    let usage_footer = dynamic(move || {
        let (online_hosts, primary_host_name, primary_latency, pct) = pilot.overview.with(|opt| {
            opt.as_ref()
                .map(|o| {
                    let online: Vec<_> = o.hosts.iter().filter(|h| h.status == "online").collect();
                    let primary = online
                        .iter()
                        .find(|h| h.is_local_auto)
                        .or_else(|| online.first())
                        .copied();
                    let hname = primary.map(|h| h.name.clone()).unwrap_or_default();
                    let lat = primary.and_then(|h| h.latency_ms);
                    (online.len(), hname, lat, o.usage_pct.clamp(0.0, 100.0))
                })
                .unwrap_or((0, String::new(), None, 0.0))
        });
        let daemon_st = pilot.local_daemon_status.get();
        let daemon_busy = pilot.local_daemon_busy.get();
        let user_stopped = pilot.local_runner_user_stopped.get();
        let is_admin = store.is_workspace_admin_or_owner();
        let local_running = !touch && daemon_st.as_ref().is_some_and(|st| st.running);
        let can_run_local = !touch
            && store.live_mode.get()
            && daemon_st
                .as_ref()
                .is_none_or(|st| st.embedded_supported || st.binary_found);

        let footer_col = ui_col(7.0)
            .w_full()
            .px(px(12.0))
            .py(px(10.0))
            .border_t_1()
            .border_color(P::line());

        if !touch && daemon_busy && online_hosts == 0 {
            return footer_col.child(
                ui_row(6.0)
                    .w_full()
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(R::FULL))
                            .bg(P::accent()),
                    )
                    .child(
                        ui_txt(
                            store.tr("pilotLocalPairing"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )
                        .truncate(),
                    ),
            );
        }

        if !touch && user_stopped && !local_running {
            return footer_col.child(
                ui_row(6.0)
                    .w_full()
                    .justify_between()
                    .child(
                        ui_row(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                view()
                                    .flex_shrink_0()
                                    .w(px(6.5))
                                    .h(px(6.5))
                                    .rounded(px(R::FULL))
                                    .bg(P::ink4()),
                            )
                            .child(
                                ui_txt(
                                    store.tr("pilotLocalPaused"),
                                    T::MICRO,
                                    FontWeight::MEDIUM,
                                    P::ink3(),
                                )
                                .truncate(),
                            ),
                    )
                    .child(
                        ui_pressable("pilot-local-daemon-start", move || {
                            pilot_api::start_local_daemon_action(store, None, None, None);
                        })
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(R::XS))
                        .bg(P::accent_soft())
                        .child(ui_txt(
                            store.tr("pilotLocalDaemonStart"),
                            T::MICRO,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )),
                    ),
            );
        }

        if online_hosts == 0 {
            let mut offline_row = ui_row(6.0).w_full().justify_between().child(
                ui_row(6.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(6.5))
                            .h(px(6.5))
                            .rounded(px(R::FULL))
                            .bg(P::ink4()),
                    )
                    .child(
                        ui_txt(
                            store.tr("pilotSidebarNoOnlineHosts"),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        )
                        .truncate(),
                    ),
            );
            if can_run_local && !daemon_busy {
                offline_row = offline_row.child(
                    ui_pressable("pilot-local-daemon-start", move || {
                        pilot_api::start_local_daemon_action(store, None, None, None);
                    })
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(R::XS))
                    .bg(P::accent_soft())
                    .child(ui_txt(
                        store.tr("pilotLocalDaemonStart"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                );
            } else if is_admin {
                offline_row = offline_row.child(
                    ui_pressable("pilot-footer-connect-host", move || {
                        pilot.modal.set(PilotModal::AddHost);
                    })
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded(px(R::XS))
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(ui_txt(
                        store.tr("pilotSidebarConnectHost"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::accent(),
                    )),
                );
            }
            footer_col.child(offline_row)
        } else {
            let host_label = if online_hosts > 1 {
                format!("{primary_host_name} +{}", online_hosts - 1)
            } else {
                primary_host_name
            };
            let lat_label = primary_latency.map(|ms| {
                if ms < 1.0 {
                    format!("{ms:.1}ms")
                } else {
                    format!("{ms:.0}ms")
                }
            });
            let mut fleet_row = ui_row(6.0).w_full().justify_between().child(
                pilot_anchor_pressable("pilot-footer-host-chip", pilot, move |anchor| {
                    pilot.open_popover(
                        PilotModal::HostPicker,
                        anchor,
                        PilotPopoverPlacement::AboveStart,
                    );
                })
                .flex_1()
                .min_w(px(0.0))
                .py(px(2.0))
                .px(px(4.0))
                .rounded(px(R::XS))
                .hover(|s| s.bg(row_hover_wash()))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(6.5))
                        .h(px(6.5))
                        .rounded(px(R::FULL))
                        .bg(P::green_dot()),
                )
                .child(ui_txt(host_label, T::MICRO, FontWeight::MEDIUM, P::ink2()).truncate()),
            );
            let mut right_meta = ui_row(6.0).flex_shrink_0();
            if let Some(lat) = lat_label {
                right_meta = right_meta.child(
                    ui_txt(lat, 10.5, FontWeight::NORMAL, P::ink3())
                        .font_family(TideFontFamilies::MONO),
                );
            } else if pct >= 1.0 {
                right_meta = right_meta.child(
                    ui_txt(
                        format!("{pct:.0}%"),
                        T::MICRO,
                        FontWeight::SEMIBOLD,
                        P::ink2(),
                    )
                    .font_family(TideFontFamilies::MONO),
                );
            }
            fleet_row = fleet_row.child(right_meta);
            if pct >= 1.0 {
                footer_col.child(fleet_row).child(
                    view()
                        .w_full()
                        .h(px(3.5))
                        .rounded(px(R::FULL))
                        .bg(P::subtle())
                        .overflow_hidden()
                        .child(
                            view()
                                .h_full()
                                .w(px(((pct as f32) / 100.0) * 236.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent()),
                        ),
                )
            } else {
                footer_col.child(fleet_row)
            }
        }
    });

    let base = ui_col(0.0)
        .test_id("pilot-desktop-sidebar")
        .w(px(264.0))
        .flex_shrink_0()
        .h_full();
    let styled = if docked_on_canvas {
        base.bg(P::canvas())
            .pt(px(top_inset))
            .pl(px(4.0))
            .pr(px(6.0))
            .pb(px(6.0))
    } else {
        base.bg(P::sheet_bg()).border_r_1().border_color(P::line())
    };

    styled
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .child(list_body),
        )
        .child(usage_footer)
}

pub(crate) fn render_pilot_sidebar(store: ClientStore) -> View {
    pilot_desktop_sidebar(store, false, 0.0)
}
