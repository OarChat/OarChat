//! Right `Files / Changes / PR` Panel with collapsible directory tree, semantic inline diff
//! (`P::diff_add_bg()`, `P::diff_del_bg()`, `P::diff_hunk_bg()`), file filter chip, and `+` line-anchored Steer.

use crate::pilot_api;
use crate::pilot_state::{PilotMobileSubTab, PilotRightTab};
use crate::row_hover_wash;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_protocol::{PilotDiffFileDto, PilotDiffLineDto, PilotFileEntryDto};
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon as I, oarchat_button, tide_icon,
    ui_col, ui_pressable, ui_row, ui_txt,
};
use std::collections::BTreeMap;

fn render_diff_line(
    store: ClientStore,
    file_path: &str,
    line: &PilotDiffLineDto,
    compact_mobile: bool,
) -> View {
    let (bg, fg, prefix) = match line.kind.as_str() {
        "add" => (P::diff_add_bg(), P::diff_add_text(), "+"),
        "del" => (P::diff_del_bg(), P::diff_del_text(), "-"),
        "hunk" => (P::diff_hunk_bg(), P::diff_hunk_text(), ""),
        _ => (P::transparent(), P::ink2(), " "),
    };
    let line_num = line.new_line.or(line.old_line);
    let num_text = line_num
        .map(|n| format!("{n:>4}"))
        .unwrap_or_else(|| "    ".to_string());

    let mut row = ui_row(6.0)
        .w_full()
        .px(px(8.0))
        .py(px(2.5))
        .bg(bg)
        .child(
            ui_txt(num_text, 11.0, FontWeight::NORMAL, P::ink4())
                .font_family(TideFontFamilies::MONO)
                .flex_shrink_0(),
        )
        .child(
            ui_txt(
                format!("{prefix}{}", line.text),
                11.5,
                FontWeight::NORMAL,
                fg,
            )
            .font_family(TideFontFamilies::MONO)
            .flex_1()
            .min_w(px(0.0)),
        );

    if let Some(ln) = line_num.filter(|_| line.kind != "hunk") {
        let path_owned = file_path.to_string();
        let pilot = store.pilot;
        row = row.child(
            ui_pressable(&format!("pilot-steer-line-{ln}"), move || {
                batch(|| {
                    pilot.steer_anchor.set(Some((path_owned.clone(), ln)));
                    if compact_mobile {
                        pilot.mobile_sub_tab.set(PilotMobileSubTab::Chat);
                    }
                });
            })
            .flex_shrink_0()
            .min_h(px(if compact_mobile { 28.0 } else { 20.0 }))
            .px(px(6.0))
            .rounded(px(R::XS))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .hover(|s| s.bg(P::accent_soft()).border_color(P::accent_border()))
            .child(ui_txt(
                format!("+ {}", store.tr("pilotSteerLineBtn")),
                10.5,
                FontWeight::MEDIUM,
                P::accent(),
            )),
        );
    }

    row
}

fn render_diff_file_card(
    store: ClientStore,
    file: &PilotDiffFileDto,
    compact_mobile: bool,
) -> View {
    let mut lines_col = ui_col(0.0).w_full();
    for line in &file.lines {
        lines_col = lines_col.child(render_diff_line(store, &file.path, line, compact_mobile));
    }

    ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::code_surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(
            ui_row(8.0)
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .bg(P::subtle())
                .border_b_1()
                .border_color(P::line())
                .justify_between()
                .child(
                    ui_row(6.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tide_icon(I::FileCode, 13.0, P::ink3()))
                        .child(
                            ui_txt(
                                file.path.clone(),
                                T::CAPTION,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .font_family(TideFontFamilies::MONO)
                            .truncate(),
                        ),
                )
                .child(
                    ui_row(5.0)
                        .flex_shrink_0()
                        .child(
                            ui_txt(
                                format!("+{}", file.additions),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::diff_add_text(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        )
                        .child(
                            ui_txt(
                                format!("-{}", file.deletions),
                                T::MICRO,
                                FontWeight::SEMIBOLD,
                                P::diff_del_text(),
                            )
                            .font_family(TideFontFamilies::MONO),
                        ),
                ),
        )
        .child(lines_col)
}

pub(crate) fn render_changes_panel(store: ClientStore, compact_mobile: bool) -> View {
    let pilot = store.pilot;

    let tabs_bar = dynamic(move || {
        let active_tab = pilot.right_tab.get();
        let tab_btn = |id: &'static str, tab: PilotRightTab, label_key: &'static str| {
            let selected = active_tab == tab;
            ui_pressable(id, move || pilot.right_tab.set(tab))
                .min_h(px(if compact_mobile { 36.0 } else { 28.0 }))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(if selected {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if selected {
                    P::line()
                } else {
                    P::transparent()
                })
                .hover(move |s| {
                    s.bg(if selected {
                        P::active_pill()
                    } else {
                        row_hover_wash()
                    })
                })
                .child(ui_txt(
                    store.tr(label_key),
                    T::CAPTION,
                    if selected {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if selected { P::ink() } else { P::ink3() },
                ))
        };

        let mut row = ui_row(4.0)
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .border_b_1()
            .border_color(P::line())
            .child(tab_btn(
                "pilot-rtab-changes",
                PilotRightTab::Changes,
                "pilotTabChanges",
            ))
            .child(tab_btn(
                "pilot-rtab-files",
                PilotRightTab::Files,
                "pilotTabFiles",
            ))
            .child(tab_btn(
                "pilot-rtab-pr",
                PilotRightTab::PullRequest,
                "pilotTabPr",
            ));
        if !compact_mobile {
            row = row.child(view().flex_1()).child(
                ui_pressable("pilot-rpanel-resize", move || {
                    pilot.right_panel_width.update(|w| {
                        *w = if *w < 350.0 {
                            360.0
                        } else if *w < 460.0 {
                            480.0
                        } else {
                            300.0
                        };
                    });
                })
                .w(px(26.0))
                .h(px(26.0))
                .rounded(px(R::SM))
                .items_center()
                .justify_center()
                .hover(|s| s.bg(row_hover_wash()))
                .child(tide_icon(I::Columns, 13.0, P::ink3())),
            );
        }
        row
    });

    let body = dynamic(move || {
        let tab = pilot.right_tab.get();
        let detail = pilot.detail.get();
        let selected_path = pilot.selected_diff_path.get();
        let collapsed_dirs = pilot.collapsed_dirs.get();
        let Some(d) = detail else {
            return ui_col(8.0).p(px(14.0)).child(ui_txt(
                store.tr("pilotEmptyChanges"),
                T::CAPTION,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        };

        match tab {
            PilotRightTab::Changes => {
                if d.diff_files.is_empty() {
                    return ui_col(8.0).p(px(14.0)).child(ui_txt(
                        store.tr("pilotEmptyChanges"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                }
                let mut col = ui_col(10.0).w_full().p(px(10.0));
                if let Some(ref filter_p) = selected_path {
                    col = col.child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .px(px(8.0))
                            .py(px(5.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_1()
                            .border_color(P::line())
                            .child(
                                ui_txt(filter_p.clone(), T::MICRO, FontWeight::SEMIBOLD, P::ink2())
                                    .font_family(TideFontFamilies::MONO)
                                    .flex_1()
                                    .truncate(),
                            )
                            .child(
                                ui_pressable("pilot-clear-diff-filter", move || {
                                    pilot.selected_diff_path.set(None);
                                })
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(R::XS))
                                .hover(|s| s.bg(row_hover_wash()))
                                .child(ui_txt(
                                    store.tr("pilotClearFilter"),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                            ),
                    );
                }
                for file in &d.diff_files {
                    if selected_path
                        .as_deref()
                        .is_some_and(|sp| sp != file.path.as_str())
                    {
                        continue;
                    }
                    col = col.child(render_diff_file_card(store, file, compact_mobile));
                }
                col
            }
            PilotRightTab::Files => {
                // Group files into collapsible parent directories
                let mut by_dir: BTreeMap<String, Vec<&PilotFileEntryDto>> = BTreeMap::new();
                for f in &d.files {
                    let dir = f
                        .path
                        .rsplit_once('/')
                        .map(|(d_part, _)| d_part.to_string())
                        .unwrap_or_else(|| ".".to_string());
                    by_dir.entry(dir).or_default().push(f);
                }

                let mut col = ui_col(4.0).w_full().p(px(10.0));
                for (dir, entries) in by_dir {
                    let is_col = collapsed_dirs.contains(&dir);
                    let dir_toggle = dir.clone();
                    col = col.child(
                        ui_pressable(&format!("pilot-dir-{dir}"), move || {
                            pilot.toggle_dir_collapsed(&dir_toggle);
                        })
                        .w_full()
                        .min_h(px(28.0))
                        .px(px(6.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(tide_icon(
                            if is_col {
                                I::ChevronRight
                            } else {
                                I::ChevronDown
                            },
                            12.0,
                            P::ink4(),
                        ))
                        .child(tide_icon(I::Folder, 13.0, P::ink3()))
                        .child(
                            ui_txt(dir.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink2())
                                .font_family(TideFontFamilies::MONO)
                                .flex_1()
                                .truncate(),
                        )
                        .child(ui_txt(
                            entries.len().to_string(),
                            T::MICRO,
                            FontWeight::NORMAL,
                            P::ink4(),
                        )),
                    );

                    if !is_col {
                        for f in entries {
                            let path_for_select = f.path.clone();
                            let file_name = f
                                .path
                                .rsplit_once('/')
                                .map(|(_, name)| name.to_string())
                                .unwrap_or_else(|| f.path.clone());
                            col = col.child(
                                ui_pressable(&format!("pilot-file-{}", f.path), move || {
                                    batch(|| {
                                        pilot.selected_diff_path.set(Some(path_for_select.clone()));
                                        pilot.right_tab.set(PilotRightTab::Changes);
                                    });
                                })
                                .w_full()
                                .min_h(px(30.0))
                                .pl(px(24.0))
                                .pr(px(8.0))
                                .rounded(px(R::SM))
                                .hover(|s| s.bg(row_hover_wash()))
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    ui_row(6.0)
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .child(tide_icon(I::FileText, 12.5, P::ink3()))
                                        .child(
                                            ui_txt(
                                                file_name,
                                                T::CAPTION,
                                                FontWeight::MEDIUM,
                                                P::ink2(),
                                            )
                                            .font_family(TideFontFamilies::MONO)
                                            .truncate(),
                                        ),
                                )
                                .child(ui_txt(
                                    f.git_status.clone().unwrap_or_default(),
                                    T::MICRO,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )),
                            );
                        }
                    }
                }
                col
            }
            PilotRightTab::PullRequest => {
                let ws = &d.workspace;
                let vp = store.viewport.get_untracked();
                let pr_title = ws
                    .pr_number
                    .map(|n| format!("PR #{n} · {}", ws.title))
                    .unwrap_or_else(|| ws.title.clone());
                let ci_label = match ws.ci_status.as_deref() {
                    Some("passed") => store.tr("pilotCiPassed"),
                    Some("running") => store.tr("pilotCiRunning"),
                    Some("failed") => store.tr("pilotCiFailed"),
                    _ => "—".to_string(),
                };
                let can_merge = ws.pr_number.is_some()
                    && ws.pr_status.as_deref() != Some("merged")
                    && !store.is_workspace_guest_untracked();
                let merge_ws_id = ws.id.clone();

                let mut pr_card = ui_col(8.0)
                    .w_full()
                    .p(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        ui_row(6.0)
                            .child(tide_icon(I::GitPullRequest, 14.0, P::green_text()))
                            .child(ui_txt(pr_title, T::SUBHEAD, FontWeight::SEMIBOLD, P::ink())),
                    )
                    .child(
                        ui_txt(
                            format!("{} -> {}", ws.branch, ws.base_ref),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    )
                    .child(
                        ui_row(10.0)
                            .child(ui_txt(
                                format!("CI: {ci_label}"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::green_text(),
                            ))
                            .child(
                                ui_txt(
                                    format!("+{} -{}", ws.additions, ws.deletions),
                                    T::CAPTION,
                                    FontWeight::MEDIUM,
                                    P::ink2(),
                                )
                                .font_family(TideFontFamilies::MONO),
                            ),
                    );
                if can_merge {
                    pr_card = pr_card.child(ui_row(8.0).pt(px(4.0)).child(oarchat_button(
                        "pilot-merge-pr-btn",
                        store.tr("pilotMergePr"),
                        V::Secondary,
                        vp,
                        move || {
                            pilot_api::merge_pilot_pr_action(store, merge_ws_id.clone());
                        },
                    )));
                }
                ui_col(10.0).w_full().p(px(12.0)).child(pr_card)
            }
        }
    });

    let container = ui_col(0.0).h_full().bg(P::surface()).child(tabs_bar).child(
        scroll()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .bounces(false)
            .child(body),
    );

    if compact_mobile {
        container.w_full().flex_1()
    } else {
        container
            .w(move || px(pilot.right_panel_width.get().clamp(260.0, 640.0)))
            .flex_shrink_0()
            .border_l_1()
            .border_color(P::line())
    }
}
