//! Mobile 4-Screen Pilot Flow (`Workspaces` list with search/PR/CI/diff badges + single Primary CTA,
//! and Level-4 `PilotSession` hosting `NewWorkspace` compactStack or `Chat | Changes | Terminal` with 12-key bar).

use crate::pilot_api;
use crate::pilot_state::{PilotMobileSubTab, PilotModal, PilotSurface};
use crate::pilot_view::changes_panel::render_changes_panel;
use crate::pilot_view::new_workspace::render_new_workspace_canvas;
use crate::pilot_view::session::{render_pilot_session, render_terminal_drawer};
use crate::pilot_view::sidebar::{format_compact_age, workspace_leading_indicator};
use crate::row_hover_wash;
use crate::state::ClientStore;
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon as I, oarchat_button,
    oarchat_input, tide_icon, ui_col, ui_heading, ui_pressable, ui_row, ui_txt,
};

/// Mobile Level-3 screen: Project-first Workspaces list with search, PR/CI/diff meta, and single Primary CTA.
pub(crate) fn render_pilot_mobile_list(store: ClientStore) -> View {
    let pilot = store.pilot;
    let vp = store.viewport.get_untracked();

    let list = dynamic(move || {
        let query = pilot.sidebar_search.get().trim().to_lowercase();
        let host_filter = pilot.host_filter_id.get();
        let Some(ov) = pilot.overview.get() else {
            return ui_col(10.0).p(px(16.0)).child(ui_txt(
                store.tr("pilotEmptyWorkspaces"),
                T::BODY_MOBILE,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        };

        let mut col = ui_col(14.0).w_full().px(px(14.0)).py(px(12.0));
        let mut any_rendered = false;

        for proj in &ov.projects {
            let group_ws: Vec<_> = ov
                .workspaces
                .iter()
                .filter(|w| w.project_id.as_deref() == Some(proj.id.as_str()))
                .filter(|w| {
                    host_filter
                        .as_deref()
                        .is_none_or(|h| w.host_id.as_deref() == Some(h))
                })
                .filter(|w| {
                    query.is_empty()
                        || w.title.to_lowercase().contains(&query)
                        || w.branch.to_lowercase().contains(&query)
                        || w.host_name.to_lowercase().contains(&query)
                        || proj.name.to_lowercase().contains(&query)
                })
                .collect();
            if group_ws.is_empty() && !query.is_empty() {
                continue;
            }
            any_rendered = true;

            let mut section = ui_col(6.0).w_full().child(
                ui_row(8.0)
                    .px(px(4.0))
                    .child(ui_txt(
                        proj.name.clone(),
                        T::CAPTION,
                        FontWeight::SEMIBOLD,
                        P::ink3(),
                    ))
                    .child(ui_txt(
                        group_ws.len().to_string(),
                        T::MICRO,
                        FontWeight::MEDIUM,
                        P::ink4(),
                    )),
            );

            for ws in group_ws {
                let ws_id = ws.id.clone();
                let mut meta = ui_row(8.0)
                    .pl(px(21.0))
                    .flex_wrap()
                    .child(
                        ui_txt(ws.branch.clone(), T::CAPTION, FontWeight::NORMAL, P::ink3())
                            .font_family(TideFontFamilies::MONO)
                            .truncate(),
                    )
                    .child(ui_txt(
                        ws.host_name.clone(),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                if let Some(pr) = ws.pr_number {
                    meta = meta.child(
                        ui_row(3.0)
                            .child(tide_icon(I::GitPullRequest, 11.0, P::green_text()))
                            .child(ui_txt(
                                format!("#{pr}"),
                                T::MICRO,
                                FontWeight::MEDIUM,
                                P::green_text(),
                            )),
                    );
                }
                if ws.ci_status.as_deref() == Some("passed") {
                    meta = meta.child(tide_icon(I::CheckCircle, 11.0, P::green_text()));
                }
                if ws.additions > 0 || ws.deletions > 0 {
                    meta = meta.child(
                        ui_txt(
                            format!("+{} -{}", ws.additions, ws.deletions),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::diff_add_text(),
                        )
                        .font_family(TideFontFamilies::MONO),
                    );
                }

                section = section.child(
                    ui_pressable(&format!("pilot-m-ws-{}", ws.id), move || {
                        pilot_api::select_pilot_workspace(store, ws_id.clone(), true);
                    })
                    .w_full()
                    .min_h(px(66.0))
                    .px(px(14.0))
                    .py(px(11.0))
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(
                        ui_col(5.0)
                            .w_full()
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .child(workspace_leading_indicator(&ws.status))
                                    .child(
                                        ui_txt(
                                            ws.title.clone(),
                                            T::BODY_MOBILE,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        )
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate(),
                                    )
                                    .child(
                                        ui_txt(
                                            format_compact_age(ws.updated_at),
                                            T::MICRO,
                                            FontWeight::NORMAL,
                                            P::ink4(),
                                        )
                                        .font_family(TideFontFamilies::MONO),
                                    )
                                    .child(tide_icon(I::ChevronRight, 15.0, P::ink4())),
                            )
                            .child(meta),
                    ),
                );
            }
            col = col.child(section);
        }

        if !any_rendered {
            col = col.child(ui_txt(
                store.tr("pilotEmptyWorkspaces"),
                T::BODY_MOBILE,
                FontWeight::NORMAL,
                P::ink3(),
            ));
        }

        col
    });

    ui_col(0.0)
        .size_full()
        .bg(P::canvas())
        .child(
            ui_col(8.0)
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .bg(P::surface())
                .border_b_1()
                .border_color(P::line())
                .child(
                    ui_row(8.0)
                        .w_full()
                        .justify_between()
                        .child(ui_heading(
                            store.tr("pilotWorkspacesHeading"),
                            T::TITLE,
                            P::ink(),
                        ))
                        .child(
                            ui_row(4.0)
                                .child(
                                    ui_pressable("pilot-m-add-proj", move || {
                                        pilot_api::open_add_project_modal_action(store);
                                    })
                                    .w(px(36.0))
                                    .h(px(36.0))
                                    .rounded(px(R::SM))
                                    .items_center()
                                    .justify_center()
                                    .child(tide_icon(
                                        I::Folder,
                                        16.0,
                                        P::ink3(),
                                    )),
                                )
                                .child(dynamic(move || {
                                    if store.is_workspace_admin_or_owner() {
                                        ui_pressable("pilot-m-add-host", move || {
                                            pilot.modal.set(PilotModal::AddHost);
                                        })
                                        .w(px(36.0))
                                        .h(px(36.0))
                                        .rounded(px(R::SM))
                                        .items_center()
                                        .justify_center()
                                        .child(tide_icon(
                                            I::Server,
                                            16.0,
                                            P::ink3(),
                                        ))
                                    } else {
                                        view()
                                    }
                                }))
                                .child(oarchat_button(
                                    "pilot-m-new-ws",
                                    store.tr("pilotNewWorkspace"),
                                    V::Primary,
                                    vp,
                                    move || {
                                        pilot.open_new_workspace(true);
                                        crate::pilot_api::fetch_pilot_project_worktrees_action(
                                            store,
                                        );
                                    },
                                )),
                        ),
                )
                .child(
                    oarchat_input(
                        "pilot-m-search",
                        pilot.sidebar_search,
                        &store.tr("pilotSearchPlaceholder"),
                        vp,
                        false,
                    )
                    .w_full()
                    .on_change(move |v: &str| pilot.sidebar_search.set(v.to_string())),
                ),
        )
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .child(list),
        )
}

/// Mobile Level-4 pushed screen (`MobileRoute::PilotSession`) hosting either the
/// `NewWorkspace` compactStack or the active workspace's `Chat | Changes | Terminal` views.
/// Always enforces Guest RBAC protection and mounts `render_pilot_modal_overlay` on top so
/// `RefPicker`, `ImportSession`, `ShareChannel`, and `ConfirmArchive` never become invisible
/// or lock swipe-back navigation.
pub fn pilot_mobile_session_screen(store: ClientStore) -> View {
    let pilot = store.pilot;

    let body = dynamic(move || {
        if store.is_workspace_guest() {
            return ui_col(10.0)
                .size_full()
                .items_center()
                .justify_center()
                .p(px(24.0))
                .bg(P::surface())
                .child(tide_icon(I::Shield, 28.0, P::ink4()))
                .child(ui_txt(
                    store.tr("pilotGuestCardTitle"),
                    T::SUBHEAD,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ));
        }

        ui_col(0.0)
            .size_full()
            .bg(P::surface())
            .child(
                ui_row(8.0)
                    .w_full()
                    .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(10.0)))
                    .pb(px(10.0))
                    .px(px(12.0))
                    .bg(P::surface())
                    .border_b_1()
                    .border_color(P::line())
                    .child(
                        ui_pressable("pilot-m-back", move || {
                            batch(|| {
                                pilot.close_modal();
                                pilot.mobile_session_open.set(false);
                                pilot.surface.set(PilotSurface::Session);
                            });
                        })
                        .w(px(40.0))
                        .h(px(40.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::ArrowLeft, 18.0, P::ink())),
                    )
                    .child(
                        ui_txt(
                            move || {
                                if pilot.surface.get() == PilotSurface::NewWorkspace {
                                    store.tr("pilotNewWorkspace")
                                } else {
                                    pilot
                                        .detail
                                        .with(|d| d.as_ref().map(|x| x.workspace.title.clone()))
                                        .unwrap_or_else(|| store.tr("appsPilotTitle"))
                                }
                            },
                            T::TITLE,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                    ),
            )
            .child(dynamic(move || {
                if pilot.surface.get() == PilotSurface::NewWorkspace {
                    return render_new_workspace_canvas(store, true);
                }

                let sub = pilot.mobile_sub_tab.get();
                let seg_btn = |id: &'static str, tab: PilotMobileSubTab, key: &'static str| {
                    let sel = sub == tab;
                    ui_pressable(id, move || pilot.mobile_sub_tab.set(tab))
                        .flex_1()
                        .min_h(px(38.0))
                        .rounded(px(R::SM))
                        .items_center()
                        .justify_center()
                        .bg(if sel {
                            P::active_pill()
                        } else {
                            P::transparent()
                        })
                        .border_1()
                        .border_color(if sel { P::line() } else { P::transparent() })
                        .child(ui_txt(
                            store.tr(key),
                            T::CAPTION,
                            if sel {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if sel { P::ink() } else { P::ink3() },
                        ))
                };

                let switcher = ui_row(6.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .bg(P::sheet_bg())
                    .border_b_1()
                    .border_color(P::line())
                    .child(seg_btn(
                        "pilot-m-tab-chat",
                        PilotMobileSubTab::Chat,
                        "pilotTabChat",
                    ))
                    .child(seg_btn(
                        "pilot-m-tab-changes",
                        PilotMobileSubTab::Changes,
                        "pilotTabChanges",
                    ))
                    .child(seg_btn(
                        "pilot-m-tab-terminal",
                        PilotMobileSubTab::Terminal,
                        "pilotTabTerminal",
                    ));

                let active_pane = match sub {
                    PilotMobileSubTab::Chat => render_pilot_session(store, true),
                    PilotMobileSubTab::Changes => render_changes_panel(store, true),
                    PilotMobileSubTab::Terminal => render_terminal_drawer(store, true),
                };

                ui_col(0.0)
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .child(switcher)
                    .child(active_pane)
            }))
    });

    view().relative().size_full().child(body).child(
        crate::pilot_view::render_pilot_modal_overlay_for(store, true),
    )
}
