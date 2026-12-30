//! Shared Pure Rust NSH Workspace Apps Module (Option A — Desktop & Mobile):
//! - Desktop Flat Floating Island: Borderless `P::canvas()` Apps Sidebar (`apps_desktop_sidebar`)
//!   and Pure `P::surface()` Floating Island (`apps_desktop_island`) hosting either the Apps Directory
//!   Hub or the active workspace app (e.g. Pulse Analytics) with Pin-to-Left-Rail support.
//! - Mobile Hub: Native Level-2 Mobile Apps Center (`apps_mobile_center_screen`) pushed from
//!   Home's Workspace Apps card -> Level-3 App Detail (`apps_mobile_detail_screen`) on `NavStack`.
//! - Book / Tabletop fallback: Unified `apps_pane_view` using `P::sheet_bg()` inner sidebar.

use crate::analytics_view::analytics_pane_view;
use crate::monitor_view::monitor_pane_view;
use crate::pilot_view::{pilot_desktop_sidebar, pilot_island_view, pilot_pane_view};
use crate::row_hover_wash;
use crate::state::{
    ClientStore, RailView, WorkspaceAppCategory, WorkspaceAppDescriptor, WorkspaceAppId,
};
use nsh_core::element::input;
use nsh_core::prelude::*;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    oarchat_filter_chip, oarchat_input, oarchat_tooltip, tide_icon, ui_col, ui_divider,
    ui_pressable, ui_row,
};

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c)
}

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn matches_app_filter(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    cat: WorkspaceAppCategory,
    query_lower: &str,
) -> bool {
    if cat != WorkspaceAppCategory::All && desc.category != cat {
        return false;
    }
    if query_lower.is_empty() {
        return true;
    }
    let title = store.tr(desc.title_key).to_lowercase();
    let sub = store.tr(desc.subtitle_key).to_lowercase();
    let desc_txt = store.tr(desc.description_key).to_lowercase();
    let slug = desc.slug;
    title.contains(query_lower)
        || sub.contains(query_lower)
        || desc_txt.contains(query_lower)
        || slug.contains(query_lower)
}

fn filtered_visible_apps(store: ClientStore) -> Vec<WorkspaceAppDescriptor> {
    let cat = store.apps_category_filter.get();
    let q = store.apps_search_query.get().trim().to_lowercase();
    store
        .visible_workspace_apps()
        .into_iter()
        .filter(|d| matches_app_filter(store, *d, cat, &q))
        .collect()
}

fn render_active_workspace_app(store: ClientStore, app: WorkspaceAppId) -> View {
    match app {
        WorkspaceAppId::Pulse => analytics_pane_view(store).key("apps-active-pulse"),
        WorkspaceAppId::Beacon => monitor_pane_view(store).key("apps-active-beacon"),
        WorkspaceAppId::Pilot => pilot_pane_view(store).key("apps-active-pilot"),
    }
}

fn render_active_workspace_app_island(store: ClientStore, app: WorkspaceAppId) -> View {
    match app {
        WorkspaceAppId::Pulse => analytics_pane_view(store).key("apps-active-pulse"),
        WorkspaceAppId::Beacon => monitor_pane_view(store).key("apps-active-beacon"),
        WorkspaceAppId::Pilot => pilot_island_view(store).key("apps-active-pilot-island"),
    }
}

fn render_apps_sidebar_inner(store: ClientStore, docked_on_canvas: bool, top_inset: f32) -> View {
    let touch = store.viewport.get_untracked().is_touch;
    let sidebar_w = move || {
        let w = store.viewport.get().width;
        px(if w < 900.0 { 216.0 } else { 232.0 })
    };

    let header_row = ui_row(8.0)
        .w_full()
        .px(px(6.0))
        .min_h(px(if docked_on_canvas { 44.0 } else { 36.0 }))
        .items_center()
        .justify_between()
        .window_drag(docked_on_canvas && !touch)
        .child(
            tsb(move || store.tr("railApps"), T::TITLE, P::ink())
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(
            ui_pressable("apps-sidebar-collapse-btn", move || {
                store.apps_sidebar_collapsed.set(true);
            })
            .w(px(if touch { 36.0 } else { 28.0 }))
            .h(px(if touch { 36.0 } else { 28.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(store.t("appsCollapseSidebar")))
            .child(tide_icon(I::PanelLeft, 15.0, P::ink3())),
        );

    let nav_list = dynamic(move || {
        let active_app = store.active_workspace_app.get();
        let all_active = active_app.is_none();
        let apps = store.visible_workspace_apps();
        let row_h = if touch { 44.0 } else { 34.0 };

        let all_row = ui_pressable("apps-sidebar-all", move || {
            store.dismiss_workspace_app_transient_overlays(false);
            store.active_workspace_app.set(None);
        })
        .w_full()
        .min_h(px(row_h))
        .px(px(10.0))
        .rounded(px(9.0))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .border_1()
        .bg(if all_active {
            P::active_pill()
        } else {
            P::transparent()
        })
        .border_color(if all_active {
            P::line()
        } else {
            P::transparent()
        })
        .hover(move |s| {
            s.bg(if all_active {
                P::active_pill()
            } else {
                row_hover_wash()
            })
        })
        .child(tide_icon(
            I::LayoutGrid,
            15.5,
            if all_active { P::accent() } else { P::ink3() },
        ))
        .child(
            tm(
                store.tr("appsAllApps"),
                T::SUBHEAD,
                if all_active { P::ink() } else { P::ink2() },
            )
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
        );

        let mut col = ui_col(4.0)
            .w_full()
            .child(all_row)
            .child(view().h(px(1.0)).mx(px(8.0)).my(px(4.0)).bg(P::line()))
            .child(
                tsb(store.tr("appsInstalledSection"), T::MICRO, P::ink4())
                    .px(px(10.0))
                    .py(px(3.0)),
            );

        for desc in apps {
            let app_id = desc.id;
            let is_act = active_app == Some(app_id);
            let is_pinned = store.is_workspace_app_pinned(app_id);

            let main_btn = ui_pressable(&format!("apps-sidebar-item-{}", desc.slug), move || {
                store.open_workspace_app(app_id);
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(row_h))
            .pl(px(10.0))
            .pr(px(4.0))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(tide_icon(
                desc.icon,
                15.5,
                if is_act { P::accent() } else { P::ink3() },
            ))
            .child(
                tm(
                    store.tr(desc.title_key),
                    T::SUBHEAD,
                    if is_act { P::ink() } else { P::ink2() },
                )
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
            );

            let pin_tip = if is_pinned {
                store.t("appsUnpinFromRail")
            } else {
                store.t("appsPinToRail")
            };
            let pin_btn = ui_pressable(&format!("apps-sidebar-pin-{}", desc.slug), move || {
                store.toggle_pin_workspace_app(app_id);
            })
            .flex_shrink_0()
            .w(px(if touch { 36.0 } else { 26.0 }))
            .h(px(if touch { 36.0 } else { 26.0 }))
            .mr(px(4.0))
            .rounded(px(7.0))
            .items_center()
            .justify_center()
            .bg(if is_pinned {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(pin_tip))
            .child(tide_icon(
                I::Pin,
                13.0,
                if is_pinned { P::accent() } else { P::ink4() },
            ));

            let row_shell = ui_row(2.0)
                .w_full()
                .items_center()
                .rounded(px(9.0))
                .border_1()
                .bg(if is_act {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_color(if is_act { P::line() } else { P::transparent() })
                .hover(move |s| {
                    s.bg(if is_act {
                        P::active_pill()
                    } else {
                        row_hover_wash()
                    })
                })
                .child(main_btn)
                .child(pin_btn);

            col = col.child(row_shell);
        }

        col
    });

    let footer_row = ui_row(8.0)
        .w_full()
        .pt(px(8.0))
        .px(px(6.0))
        .border_t_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(tc(
            move || {
                let cnt = store.visible_workspace_apps().len();
                store.tr_args("appsInstalledCount", &[("count", &cnt.to_string())])
            },
            T::CAPTION,
            P::ink3(),
        ));

    let base = ui_col(0.0)
        .test_id("apps-desktop-sidebar")
        .flex_shrink_0()
        .w(sidebar_w)
        .h_full()
        .gap(px(8.0));
    let styled = if docked_on_canvas {
        // Rests directly on `P::canvas()` beside the Left Icon Rail (1:1 matching Home
        // and Live Support) so the right Floating Island keeps clean 14pt ceramic corners.
        base.bg(P::canvas())
            .pt(px(top_inset))
            .pl(px(4.0))
            .pr(px(10.0))
            .pb(px(10.0))
    } else {
        base.border_r_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .p(px(10.0))
    };

    styled
        .child(header_row)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(nav_list),
        )
        .child(footer_row)
}

/// Borderless `P::canvas()` Apps sidebar mounted beside the Left Icon Rail on Desktop
/// Flat Floating Island shell (matching `workspace_channel_sidebar` & `support_desktop_queue_sidebar`).
pub fn apps_desktop_sidebar(store: ClientStore, top_inset: f32) -> View {
    view().h_full().flex_shrink_0().child(dynamic(move || {
        if store.active_workspace_app.get() == Some(WorkspaceAppId::Pilot) {
            pilot_desktop_sidebar(store, true, top_inset).key("apps-sidebar-pilot")
        } else {
            render_apps_sidebar_inner(store, true, top_inset).key("apps-sidebar-hub")
        }
    }))
}

fn render_desktop_app_card(
    store: ClientStore,
    desc: WorkspaceAppDescriptor,
    vp: ViewportProfile,
) -> View {
    let app_id = desc.id;
    let is_pinned = store.is_workspace_app_pinned(app_id);
    let touch_idx = vp.is_touch as usize;
    let ctrl_h = vp.control_height();
    let ctrl_rad = [R::SM, R::MD][touch_idx];
    let open_font_sz = T::scaled([T::SUBHEAD, T::BODY_MOBILE][touch_idx], vp.text_scale);
    let pin_font_sz = T::scaled([T::CAPTION, T::SUBHEAD][touch_idx], vp.text_scale);

    let icon_box = view()
        .flex_shrink_0()
        .w(px(40.0))
        .h(px(40.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(desc.icon, 19.0, P::accent()));

    let title_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tsb(store.tr(desc.title_key), vp.ui_body_size(), P::ink()).truncate())
        .child(tc(store.tr(desc.category.label_key()), T::MICRO, P::ink3()).truncate());

    let mut top_row = ui_row(12.0)
        .w_full()
        .items_center()
        .child(icon_box)
        .child(title_col);
    if is_pinned {
        top_row = top_row.child(
            view()
                .flex_shrink_0()
                .px(px(8.0))
                .py(px(3.0))
                .rounded(px(R::FULL))
                .bg(P::accent_soft())
                .child(tsb(store.tr("appsPinnedBadge"), T::MICRO, P::accent())),
        );
    }

    let desc_box = view()
        .w_full()
        .flex_1()
        .min_w(px(0.0))
        .mt(px(12.0))
        .child(tc(store.tr(desc.description_key), T::CAPTION, P::ink2()).line_height(px(20.0)));

    let pin_label = if is_pinned {
        store.tr("appsUnpinFromRail")
    } else {
        store.tr("appsPinToRail")
    };
    let pin_btn = ui_pressable(&format!("apps-card-pin-{}", desc.slug), move || {
        store.toggle_pin_workspace_app(app_id);
    })
    .min_h(px(ctrl_h))
    .px(px(10.0))
    .ml(px(if is_pinned { 0.0 } else { -10.0 }))
    .rounded(px(ctrl_rad))
    .border_1()
    .border_color(if is_pinned {
        P::accent_border()
    } else {
        P::transparent()
    })
    .bg(if is_pinned {
        P::accent_soft()
    } else {
        P::transparent()
    })
    .flex_row()
    .items_center()
    .gap(px(6.0))
    .hover(move |s| {
        s.bg(if is_pinned {
            P::accent_soft_hover()
        } else {
            P::subtle()
        })
    })
    .focus_visible(|s| s.border_color(P::accent()))
    .child(tide_icon(
        I::Pin,
        13.5,
        if is_pinned { P::accent() } else { P::ink3() },
    ))
    .child(tm(
        pin_label,
        pin_font_sz,
        if is_pinned { P::accent() } else { P::ink2() },
    ));

    // Quiet Precision UI: peer app cards use calm Secondary action buttons rather than
    // repeating solid `Primary` CTAs across the viewport.
    let open_btn = ui_pressable(&format!("apps-card-open-{}", desc.slug), move || {
        store.open_workspace_app(app_id);
    })
    .flex_row()
    .items_center()
    .justify_center()
    .gap(px(5.0))
    .min_h(px(ctrl_h))
    .px(px([12.0, 16.0][touch_idx]))
    .rounded(px(ctrl_rad))
    .bg(P::surface())
    .border_1()
    .border_color(P::line_strong())
    .hover(|s| s.bg(P::subtle()).border_color(P::ink4()))
    .active(|s| s.opacity(0.90).scale(0.98))
    .focus_visible(|s| s.border_color(P::accent()))
    .child(tm(store.tr("appsOpenAction"), open_font_sz, P::ink()))
    .child(tide_icon(
        I::ArrowUpRight,
        [13.5, 15.0][touch_idx],
        P::ink3(),
    ));

    // Build footer separation via proximity (`20px` top margin + stretched `desc_box`)
    // instead of an inner hairline divider.
    let footer = ui_row(8.0)
        .w_full()
        .mt(px(20.0))
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(pin_btn)
        .child(open_btn);

    let card_tid = format!("apps-hub-card-{}", desc.slug);
    view()
        .test_id(&card_tid)
        .flex_1()
        .min_w(px(0.0))
        .flex_col()
        .p(px(20.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .transition()
        .hover(|s| s.border_color(P::line_strong()))
        .child(top_row)
        .child(desc_box)
        .child(footer)
}

fn apps_desktop_hub_page(store: ClientStore) -> View {
    let vp_init = store.viewport.get_untracked();

    let reopen_btn = when(
        move || {
            store.apps_sidebar_collapsed.get() && !store.viewport_flags_memo.get().sidebar_as_drawer
        },
        move || {
            let is_touch = store.viewport.get_untracked().is_touch;
            ui_pressable("apps-reopen-sidebar-btn", move || {
                store.apps_sidebar_collapsed.set(false);
            })
            .w(px(if is_touch { 44.0 } else { 30.0 }))
            .h(px(if is_touch { 44.0 } else { 30.0 }))
            .rounded(px(R::SM))
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .tooltip(oarchat_tooltip(move || store.tr("appsExpandSidebar")))
            .child(tide_icon(I::PanelLeft, 15.0, P::ink2()))
        },
    );

    let title_row = ui_row(10.0)
        .items_center()
        .flex_1()
        .min_w(px(0.0))
        .child(reopen_btn)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(tsb(move || store.tr("appsHubTitle"), T::TITLE, P::ink()).truncate())
                .child(tc(move || store.tr("appsHubSubtitle"), T::CAPTION, P::ink3()).truncate()),
        );

    let count_pill = view()
        .flex_shrink_0()
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tm(
            move || {
                let cnt = store.visible_workspace_apps().len();
                store.tr_args("appsInstalledCount", &[("count", &cnt.to_string())])
            },
            T::CAPTION,
            P::ink2(),
        ));

    let header = ui_row(12.0)
        .w_full()
        .px(px(24.0))
        .py(px(16.0))
        .items_center()
        .justify_between()
        .child(title_row)
        .child(count_pill);

    let mut cat_row = ui_row(6.0).items_center().flex_wrap();
    for &cat in WorkspaceAppCategory::ALL {
        let sel = signal(store.apps_category_filter.get_untracked() == cat);
        effect(move || {
            let next = store.apps_category_filter.get() == cat;
            if sel.get_untracked() != next {
                sel.set(next);
            }
        });
        cat_row = cat_row.child(oarchat_filter_chip(
            &format!("apps-cat-{}", cat.slug()),
            move || store.tr(cat.label_key()),
            sel,
            vp_init,
            move || store.apps_category_filter.set(cat),
        ));
    }

    let search_h = vp_init.control_height();
    let search_rad = [R::SM, R::MD][vp_init.is_touch as usize];
    let search_font_sz = T::scaled(
        if vp_init.is_touch {
            T::BODY_MOBILE
        } else {
            T::SUBHEAD
        },
        vp_init.text_scale,
    );
    let clear_search_btn = when(
        move || !store.apps_search_query.with(|q| q.is_empty()),
        move || {
            let clear_sz = if vp_init.is_touch { 32.0 } else { 20.0 };
            ui_pressable("apps-search-clear", move || {
                store.apps_search_query.set(String::new());
            })
            .flex_shrink_0()
            .w(px(clear_sz))
            .h(px(clear_sz))
            .rounded(px(R::FULL))
            .items_center()
            .justify_center()
            .hover(|s| s.bg(row_hover_wash()))
            .child(tide_icon(I::Close, 12.0, P::ink3()))
        },
    );
    let search_box = ui_row(7.0)
        .w(move || {
            px(if store.viewport.get().width < 760.0 {
                220.0
            } else {
                260.0
            })
        })
        .h(px(search_h))
        .px(px(10.0))
        .rounded(px(search_rad))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .transition()
        .hover(|s| s.border_color(P::ink4()))
        .focus_within(|s| s.border_color(P::accent()))
        .items_center()
        .child(tide_icon(I::Search, 14.0, P::ink3()))
        .child(
            input()
                .test_id("apps-search-input")
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .bg(P::transparent())
                .value(move || store.apps_search_query.get())
                .placeholder(move || store.tr("appsSearchPlaceholder"))
                .text_size(px(search_font_sz))
                .text_color(P::ink())
                .on_change(move |next: &str| store.apps_search_query.set(next.to_string())),
        )
        .child(clear_search_btn);

    let toolbar = ui_row(12.0)
        .w_full()
        .px(px(24.0))
        .pt(px(16.0))
        .pb(px(12.0))
        .items_center()
        .justify_between()
        .flex_wrap()
        .child(cat_row)
        .child(search_box);

    let body = dynamic(move || {
        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let sidebar_visible = !store.apps_sidebar_collapsed.get() && !vf.sidebar_as_drawer;
        let visible_all = store.visible_workspace_apps();
        let filtered = filtered_visible_apps(store);

        let chrome_w = if sidebar_visible {
            if vp.width < 900.0 { 300.0 } else { 316.0 }
        } else {
            88.0
        };
        let island_w = (vp.width - chrome_w).max(320.0);
        let cols = if island_w < 680.0 {
            1usize
        } else if island_w >= 1120.0 && visible_all.len() >= 3 {
            3usize
        } else {
            2usize
        };

        if visible_all.is_empty() {
            ui_col(8.0)
                .w_full()
                .py(px(72.0))
                .px(px(24.0))
                .items_center()
                .child(tide_icon(I::LayoutGrid, 28.0, P::ink4()))
                .child(tsb(store.tr("appsEmptyGuest"), T::SUBHEAD, P::ink2()))
                .child(tc(store.tr("appsEmptyGuestSub"), T::CAPTION, P::ink3()))
        } else if filtered.is_empty() {
            ui_col(8.0)
                .w_full()
                .py(px(72.0))
                .px(px(24.0))
                .items_center()
                .child(tide_icon(I::Search, 28.0, P::ink4()))
                .child(tsb(store.tr("appsEmptySearch"), T::SUBHEAD, P::ink2()))
                .child(tc(store.tr("appsEmptySearchSub"), T::CAPTION, P::ink3()))
        } else {
            let mut grid = ui_col(16.0).w_full().px(px(24.0)).pt(px(8.0)).pb(px(24.0));
            for chunk in filtered.chunks(cols) {
                let mut row = view().w_full().flex_row().items_stretch().gap(px(16.0));
                for desc in chunk {
                    row = row.child(render_desktop_app_card(store, *desc, vp));
                }
                for _ in chunk.len()..cols {
                    row = row.child(view().flex_1().min_w(px(0.0)));
                }
                grid = grid.child(row);
            }
            grid
        }
    });

    view()
        .test_id("apps-hub-page")
        .size_full()
        .flex_col()
        .bg(P::surface())
        .child(header)
        .child(ui_divider())
        .child(toolbar)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(body),
        )
}

/// Pure ceramic-surface (`P::surface()`) island body hosted inside `desktop-floating-island`
/// when `RailView::Apps` is active.
pub fn apps_desktop_island(store: ClientStore) -> View {
    view().size_full().bg(P::surface()).child(dynamic(move || {
        match store.active_workspace_app.get() {
            Some(app) => render_active_workspace_app_island(store, app),
            None => apps_desktop_hub_page(store).key("apps-hub-page"),
        }
    }))
}

/// Level-2 Mobile Apps Center screen pushed onto `mobile_hub_shell`'s native `NavStack`.
pub fn apps_mobile_center_screen(store: ClientStore) -> View {
    let vp_init = store.viewport.get_untracked();

    let back_btn = ui_pressable("rail-mobile-back", move || {
        store.pop_mobile_screen(move || {
            store.monitor.mobile_node_open.set(false);
            store.active_workspace_app.set(None);
            store.rail_view.set(RailView::Home);
        });
    })
    .min_w(px(44.0))
    .min_h(px(44.0))
    .rounded(px(R::MD))
    .items_center()
    .justify_center()
    .child(tide_icon(I::ArrowLeft, 20.0, P::ink()));

    let header = ui_row(6.0)
        .test_id("apps-mobile-header")
        .w_full()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .pt(move || px(store.viewport_chrome_memo.get().safe_top + 6.0))
        .pb(px(8.0))
        .pl(move || px(8.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
        .items_center()
        .child(back_btn)
        .child(
            tsb(move || store.tr("appsHubTitle"), T::TITLE, P::ink())
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        );

    let mut cat_row = ui_row(6.0).w_full().items_center().flex_wrap();
    for &cat in WorkspaceAppCategory::ALL {
        let sel = signal(store.apps_category_filter.get_untracked() == cat);
        effect(move || {
            let next = store.apps_category_filter.get() == cat;
            if sel.get_untracked() != next {
                sel.set(next);
            }
        });
        cat_row = cat_row.child(oarchat_filter_chip(
            &format!("mobile-apps-cat-{}", cat.slug()),
            move || store.tr(cat.label_key()),
            sel,
            vp_init,
            move || store.apps_category_filter.set(cat),
        ));
    }

    let search_field = oarchat_input(
        "mobile-apps-search-input",
        store.apps_search_query,
        store.t("appsSearchPlaceholder"),
        vp_init,
        false,
    )
    .w_full();

    let list_content = dynamic(move || {
        let visible_all = store.visible_workspace_apps();
        let filtered = filtered_visible_apps(store);

        if visible_all.is_empty() {
            ui_col(8.0)
                .w_full()
                .py(px(56.0))
                .items_center()
                .child(tide_icon(I::LayoutGrid, 26.0, P::ink4()))
                .child(tsb(store.tr("appsEmptyGuest"), T::SUBHEAD, P::ink2()))
                .child(tc(store.tr("appsEmptyGuestSub"), T::CAPTION, P::ink3()))
        } else if filtered.is_empty() {
            ui_col(8.0)
                .w_full()
                .py(px(56.0))
                .items_center()
                .child(tide_icon(I::Search, 26.0, P::ink4()))
                .child(tsb(store.tr("appsEmptySearch"), T::SUBHEAD, P::ink2()))
                .child(tc(store.tr("appsEmptySearchSub"), T::CAPTION, P::ink3()))
        } else {
            let mut card = view()
                .w_full()
                .rounded(px(R::LG))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .shadow_2xs()
                .overflow_hidden()
                .flex_col();

            for (idx, desc) in filtered.into_iter().enumerate() {
                if idx > 0 {
                    card = card.child(view().h(px(1.0)).ml(px(62.0)).bg(P::line()));
                }
                let app_id = desc.id;
                let icon_tile = view()
                    .flex_shrink_0()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(10.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(desc.icon, 18.0, P::accent()));

                let row = ui_pressable(&format!("mobile-app-row-{}", desc.slug), move || {
                    store.trigger_haptic(Haptic::Selection);
                    store.open_workspace_app(app_id);
                })
                .w_full()
                .min_h(px(62.0))
                .px(px(14.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    ui_row(12.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(icon_tile)
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    tsb(store.tr(desc.title_key), T::SUBHEAD, P::ink()).truncate(),
                                )
                                .child(
                                    tc(store.tr(desc.subtitle_key), T::CAPTION, P::ink3())
                                        .truncate(),
                                ),
                        ),
                )
                .child(
                    view()
                        .flex_shrink_0()
                        .child(tide_icon(I::ChevronRight, 15.0, P::ink4())),
                );
                card = card.child(crate::with_row_press_feedback(row, store));
            }
            card
        }
    });

    let scroll_body = ui_col(12.0)
        .w_full()
        .pt(px(14.0))
        .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
        .pb(move || px(20.0 + store.viewport_chrome_memo.get().safe_bottom))
        .child(search_field)
        .child(cat_row)
        .child(list_content);

    view()
        .test_id("apps-mobile-center")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(header)
        .child(
            scroll()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(scroll_body),
        )
}

/// Level-3 Mobile App Detail screen pushed on top of `apps_mobile_center_screen`.
pub fn apps_mobile_detail_screen(store: ClientStore) -> View {
    view().size_full().bg(P::surface()).child(dynamic(move || {
        match store.active_workspace_app.get() {
            Some(app) => render_active_workspace_app(store, app),
            None => view(),
        }
    }))
}

/// Unified Apps view rendered inside `rail_workspace_view` on Book / Tabletop / fallback shells.
pub fn apps_pane_view(store: ClientStore) -> View {
    view().size_full().child(dynamic(move || {
        let vf = store.viewport_flags_memo.get();
        if vf.is_compact_shell {
            if store.active_workspace_app.get().is_some() {
                return apps_mobile_detail_screen(store).key("apps-compact-detail");
            }
            return apps_mobile_center_screen(store).key("apps-compact-center");
        }

        let collapsed = store.apps_sidebar_collapsed.get();
        let mut row = ui_row(0.0).size_full().bg(P::surface());
        if !collapsed && !vf.sidebar_as_drawer {
            row = row.child(render_apps_sidebar_inner(store, false, 0.0));
        }
        row.child(
            view()
                .flex_1()
                .min_w(px(0.0))
                .h_full()
                .child(apps_desktop_island(store)),
        )
    }))
}
