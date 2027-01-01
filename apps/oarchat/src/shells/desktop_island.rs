//! Thin Quiet Precision v5.0 Desktop, Pad & Foldable Adaptive Floating Island Outer Shell (`width >= 600pt`).
//!
//! - `Expanded (>= 1024pt)`: Persistent Icon Rail + Collapsible Channel Sidebar + Main Floating Island + Docked Right Inspector Island (`1024..1180pt` auto-tucks Channel Sidebar when Right Inspector opens).
//! - `FoldableDualPane (716..1023pt unfolded foldables / iPhone Duo Landscape 951×669)`: Persistent Touch Icon Rail + Collapsible Compact Channel Sidebar + Main Floating Island + Floating Right Sheet.
//! - `Medium (600..1023pt Pad Portrait / iPhone Duo Portrait 669×951 / 1/2 Split View)`: Persistent Icon Rail + Full-width Main Floating Island + Ceramic Slide-Over Channel Drawer (`276pt`) + Floating Right Sheet (`372pt`).
//! - `BookVertical` (`reserved_regions()` vertical `Division`): Left pane (`[0..hinge_left - 6]`) hosts Icon Rail + Channel Sidebar, central `P::canvas()` hinge gutter clears the crease, Right pane (`[hinge_right + 6..width]`) hosts Main Floating Island + Floating Right Sheet.
//! - `TabletopHorizontal` (`reserved_regions()` horizontal `Division`): Upper pane (`[0..hinge_top - 6]`) hosts the reading stream/header above the crease, central `P::canvas()` hinge gutter clears the crease, Lower pane (`[hinge_bottom + 6..height]`) hosts the quiet composer / inspector desk.

use nsh_core::prelude::*;
use nsh_core::{BackdropMaterial, BoxShadow, Color};
use oarchat_theme::{BoxShadowSpec, TideElevation, TidePalette, TideRadius as R};
use oarchat_ui::{
    FoldPosture, FoldPostureKind, TideAdaptivePalette as P, TideIcon, enter_left_drawer,
    enter_right_drawer, enter_surface_fade, fade_backdrop, oarchat_brand_mark, tide_icon,
    to_nsh_color, ui_pressable, ui_row, ui_txt,
};
use oarchat_views::{
    ClientStore, ComposerScope, RailView, RightPanel, SidebarChromeLayout, ThemePreference,
    apps_desktop_island, apps_desktop_sidebar, apps_desktop_sidebar_drawer,
    channel_file_drop_overlay, channel_island_header, channel_notify_menu_overlay,
    handle_file_drop_for_scope, message_composer, message_stream, rail_workspace_view,
    right_inspector_panel, support_desktop_chat_island, support_desktop_queue_sidebar,
    workspace_channel_sidebar, workspace_channel_sidebar_book, workspace_channel_sidebar_drawer,
    workspace_icon_rail, workspace_lifecycle_banner, workspace_menu_overlay,
};

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}

fn island_card() -> View {
    st!(view(); h_full, min_w(px(0.0)), min_h(px(0.0)), rounded(px(R::LG)), bg(P::surface()), border_1, border_color(P::line()), overflow_hidden)
}

fn shadow_from_spec(spec: BoxShadowSpec) -> BoxShadow {
    BoxShadow {
        offset_x: px(spec.offset_x),
        offset_y: px(spec.offset_y),
        blur: px(spec.blur_radius),
        spread: px(spec.spread_radius),
        color: Color::from(to_nsh_color(spec.color)),
        inset: false,
    }
}

fn is_dark_resolved(store: ClientStore) -> bool {
    match store.theme.get_untracked() {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => dark(),
    }
}

fn drawer_shadows(store: ClientStore) -> Vec<BoxShadow> {
    TideElevation::island_shadows(is_dark_resolved(store))
        .iter()
        .copied()
        .map(shadow_from_spec)
        .collect()
}

fn left_sidebar_overlay_shadows(store: ClientStore) -> Vec<BoxShadow> {
    if is_dark_resolved(store) {
        vec![
            BoxShadow {
                offset_x: px(14.0),
                offset_y: px(0.0),
                blur: px(36.0),
                spread: px(-6.0),
                color: Color::from(black().opacity(0.54)),
                inset: false,
            },
            BoxShadow {
                offset_x: px(2.0),
                offset_y: px(0.0),
                blur: px(8.0),
                spread: px(0.0),
                color: Color::from(black().opacity(0.28)),
                inset: false,
            },
        ]
    } else {
        let ink = to_nsh_color(TidePalette::light().ink);
        vec![
            BoxShadow {
                offset_x: px(10.0),
                offset_y: px(0.0),
                blur: px(28.0),
                spread: px(-8.0),
                color: Color::from(ink.opacity(0.10)),
                inset: false,
            },
            BoxShadow {
                offset_x: px(1.0),
                offset_y: px(0.0),
                blur: px(3.0),
                spread: px(0.0),
                color: Color::from(ink.opacity(0.04)),
                inset: false,
            },
        ]
    }
}

fn right_sheet_overlay_shadows(store: ClientStore) -> Vec<BoxShadow> {
    if is_dark_resolved(store) {
        vec![
            BoxShadow {
                offset_x: px(-14.0),
                offset_y: px(0.0),
                blur: px(38.0),
                spread: px(-6.0),
                color: Color::from(black().opacity(0.56)),
                inset: false,
            },
            BoxShadow {
                offset_x: px(-2.0),
                offset_y: px(0.0),
                blur: px(8.0),
                spread: px(0.0),
                color: Color::from(black().opacity(0.30)),
                inset: false,
            },
        ]
    } else {
        let ink = to_nsh_color(TidePalette::light().ink);
        vec![
            BoxShadow {
                offset_x: px(-12.0),
                offset_y: px(0.0),
                blur: px(32.0),
                spread: px(-8.0),
                color: Color::from(ink.opacity(0.11)),
                inset: false,
            },
            BoxShadow {
                offset_x: px(-2.0),
                offset_y: px(0.0),
                blur: px(6.0),
                spread: px(-1.0),
                color: Color::from(ink.opacity(0.04)),
                inset: false,
            },
        ]
    }
}

fn warm_island_veil_color() -> AdaptiveColor {
    AdaptiveColor::new(
        to_nsh_color(TidePalette::light().canvas()).opacity(0.58),
        to_nsh_color(TidePalette::dark().canvas()).opacity(0.54),
    )
}

fn resolve_overlay_drawer_width(store: ClientStore) -> f32 {
    let vp = store.viewport.get();
    if vp.is_touch {
        (vp.width - 56.0).clamp(220.0, SidebarChromeLayout::PAD_DRAWER_WIDTH)
    } else {
        let rw = SidebarChromeLayout::resolve(&vp).rail_width;
        (vp.width - rw - 48.0).clamp(212.0, SidebarChromeLayout::DESKTOP_DRAWER_WIDTH)
    }
}

fn resolve_floating_right_width(store: ClientStore, book_pane: bool) -> f32 {
    let vp = store.viewport.get();
    if book_pane
        && let FoldPosture::BookVertical { hinge_right, .. } = store.fold_geometry.get().posture
    {
        let avail = (vp.width - hinge_right - vp.chrome.safe_right - 20.0).max(260.0);
        avail.min(372.0)
    } else {
        let rw = SidebarChromeLayout::resolve(&vp).rail_width;
        let max_w = if vp.is_touch { 372.0 } else { 344.0 };
        (vp.width - rw - 24.0).clamp(300.0, max_w)
    }
}

fn render_main_island(
    store: ClientStore,
    is_home_chat: Memo<bool>,
    in_home_cluster: Memo<bool>,
    has_right: Memo<bool>,
    book_pane: bool,
) -> View {
    let prev_rail: Stored<RailView> = stored(store.rail_view.get_untracked());
    let body = dynamic(move || {
        let cur = store.rail_view.get();
        let switched = prev_rail.with(|p| {
            let changed = *p != cur;
            *p = cur;
            changed
        });
        let rm = store.viewport.get_untracked().reduce_motion;
        let inner = if is_home_chat.get() {
            st!(view(); key("island-body-home"), relative, flex_1, size_full, flex_col,
                on_file_drag_enter(move |_: &FileDragEvent| {
                    if store.editing_message_id.get_untracked().is_none() {
                        store.composer_drag_hover.set(true);
                    }
                }),
                on_file_drag_leave(move |_: &()| store.composer_drag_hover.set(false)),
                on_file_drop(move |ev: &FileDropEvent| {
                    store.composer_drag_hover.set(false);
                    handle_file_drop_for_scope(store, ComposerScope::Main, ev);
                }),
                child(channel_island_header(store)),
                child(workspace_lifecycle_banner(store)),
                child(message_stream(store)),
                child(message_composer(store)),
                child(channel_file_drop_overlay(store)))
        } else if !book_pane && cur == RailView::Support {
            support_desktop_chat_island(store).key("island-body-support-chat")
        } else if !book_pane && cur == RailView::Apps {
            apps_desktop_island(store).key("island-body-apps")
        } else {
            rail_workspace_view(store).key("island-body-rail")
        };
        if switched {
            enter_surface_fade(inner, rm)
        } else {
            inner
        }
    });
    // Warm Alabaster/Obsidian veil strictly clipped INSIDE the floating island card
    // (never smudging the outer 8pt canvas bezel), sized to the exposed click-away region.
    let sidebar_veil = when(
        move || {
            let home_drawer =
                in_home_cluster.get() && store.viewport_flags_memo.get().sidebar_as_drawer;
            let apps_drawer = store.rail_view.get() == RailView::Apps
                && store.active_workspace_app_has_canvas_sidebar()
                && store.apps_sidebar_uses_drawer();
            !book_pane && (home_drawer || apps_drawer) && store.pad_sidebar_drawer_open.get()
        },
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            fade_backdrop(
                view()
                    .test_id("pad-sidebar-drawer-scrim")
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .left(move || px(resolve_overlay_drawer_width(store)))
                    .right(px(0.0))
                    .bg(warm_island_veil_color())
                    .backdrop_material(BackdropMaterial::Thin)
                    .on_press(move |_: &()| store.close_pad_sidebar_drawer()),
                rm,
            )
        },
    );
    let right_veil = when(
        move || {
            has_right.get() && (book_pane || store.viewport_flags_memo.get().right_panel_as_overlay)
        },
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            fade_backdrop(
                view()
                    .test_id("pad-right-inspector-scrim")
                    .absolute()
                    .top(px(0.0))
                    .bottom(px(0.0))
                    .left(px(0.0))
                    .right(move || px(resolve_floating_right_width(store, book_pane)))
                    .bg(warm_island_veil_color())
                    .backdrop_material(BackdropMaterial::Thin)
                    .on_press(move |_: &()| store.set_right_panel_adaptive(RightPanel::None)),
                rm,
            )
        },
    );
    st!(
        island_card();
        test_id("desktop-floating-island"),
        relative,
        flex_1,
        flex_col,
        child(body),
        child(channel_notify_menu_overlay(store)),
        child(sidebar_veil),
        child(right_veil)
    )
}

fn render_floating_right_sheet(store: ClientStore, has_right: Memo<bool>, book_pane: bool) -> View {
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(when(
            move || {
                has_right.get()
                    && (book_pane || store.viewport_flags_memo.get().right_panel_as_overlay)
            },
            move || {
                let rm = store.viewport.get_untracked().reduce_motion;
                let card = st!(
                    island_card();
                    test_id("pad-right-inspector-sheet"),
                    w(move || px(resolve_floating_right_width(store, book_pane))),
                    border_color(P::line_strong()),
                    shadow(right_sheet_overlay_shadows(store)),
                    child(right_inspector_panel(store))
                );
                st!(
                    view();
                    absolute,
                    inset_0,
                    pt(move || {
                        px(if store.viewport_flags_memo.get().win_trailing_controls {
                            0.0
                        } else {
                            8.0
                        })
                    }),
                    pb(px(8.0)),
                    pr(px(8.0)),
                    flex_row,
                    justify_end,
                    pointer_events(PointerEvents::BoxNone),
                    child(enter_right_drawer(card, rm))
                )
            },
        ))
}

fn render_flat_island_row(
    store: ClientStore,
    layout: Memo<SidebarChromeLayout>,
    is_home_chat: Memo<bool>,
    in_home_cluster: Memo<bool>,
    has_right: Memo<bool>,
) -> View {
    let main = render_main_island(store, is_home_chat, in_home_cluster, has_right, false);

    // Expanded (>= 1024pt): right inspector docks side-by-side beside the main island.
    let docked_right = when(
        move || has_right.get() && !store.viewport_flags_memo.get().right_panel_as_overlay,
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            let panel_w = move || match store.right_panel.get() {
                RightPanel::Pinned => px(364.0),
                RightPanel::ChannelNotebook => px(400.0),
                RightPanel::ChannelIssues => px(364.0),
                RightPanel::ChannelSettings => px(344.0),
                _ => px(320.0),
            };
            let drawer =
                st!(island_card(); w(panel_w), ml(px(8.0)), child(right_inspector_panel(store)));
            enter_right_drawer(drawer, rm)
        },
    );

    // Medium / FoldableDualPane (520..1023pt): right inspector floats cleanly over the island with warm veil.
    let floating_right = render_floating_right_sheet(store, has_right, false);

    // Expanded, Desktop 900..1023pt, & FoldableDualPane: inline collapsible Home sidebar
    // (stays docked across Channel Chat + all 5 Home triage/utility views).
    let docked_sidebar = when(
        move || {
            in_home_cluster.get()
                && !store.viewport_flags_memo.get().sidebar_as_drawer
                && !store.sidebar_collapsed_desktop.get()
        },
        move || {
            dynamic(move || {
                let l = layout.get();
                workspace_channel_sidebar(store, l.header_top_inset)
            })
        },
    );

    // Live Support queue sidebar sits directly on `P::canvas()` beside the Left Icon Rail
    // (1:1 matching Home's Channel Sidebar) so the white chat Floating Island has clean
    // 14pt ceramic corners with zero hollow canvas-on-canvas top-left border artifact.
    let docked_support_sidebar = when(
        move || store.rail_view.get() == RailView::Support,
        move || {
            dynamic(move || {
                let l = layout.get();
                support_desktop_queue_sidebar(store, l.header_top_inset)
            })
        },
    );

    // Scheme A (Sidebar Takeover + Full-Width Immersion):
    // - Apps owning secondary navigation (e.g., Issues) take over the borderless `P::canvas()`
    //   sidebar slot directly beside the Left Icon Rail (1:1 matching Home & Live Support,
    //   saving +232pt and eliminating nested double sidebars).
    // - Full-width data/dashboard apps (`Pulse`, `Beacon`) and the Apps Hub automatically run
    //   as a full-width floating ceramic island (`56pt` Rail + 100% island).
    let docked_apps_sidebar = when(
        move || {
            store.rail_view.get() == RailView::Apps
                && store.active_workspace_app_has_canvas_sidebar()
                && !store.apps_sidebar_collapsed.get()
                && !store.apps_sidebar_uses_drawer()
        },
        move || {
            dynamic(move || {
                let l = layout.get();
                apps_desktop_sidebar(store, l.header_top_inset)
            })
        },
    );

    // Seamless unified canvas sidebar overlay anchored flush beside the Left Icon Rail
    // (top 0..bottom 0, P::canvas(), zero muddy dark fog, exact Rail baseline alignment).
    let pad_sidebar_drawer = when(
        move || {
            let home_drawer =
                in_home_cluster.get() && store.viewport_flags_memo.get().sidebar_as_drawer;
            let apps_drawer = store.rail_view.get() == RailView::Apps
                && store.active_workspace_app_has_canvas_sidebar()
                && store.apps_sidebar_uses_drawer();
            (home_drawer || apps_drawer) && store.pad_sidebar_drawer_open.get()
        },
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            let drawer_card = st!(
                view();
                test_id("pad-sidebar-drawer"),
                relative,
                w(move || px(resolve_overlay_drawer_width(store))),
                h_full,
                bg(P::canvas()),
                border_r_1,
                border_color(P::line_strong()),
                overflow_hidden,
                shadow(left_sidebar_overlay_shadows(store)),
                child(dynamic(move || {
                    let _ = layout.get();
                    if store.rail_view.get() == RailView::Apps {
                        apps_desktop_sidebar_drawer(store)
                    } else {
                        workspace_channel_sidebar_drawer(store)
                    }
                }))
            );
            st!(
                view();
                absolute,
                top(px(0.0)),
                bottom(px(0.0)),
                left(move || px(layout.get().rail_width)),
                right(px(0.0)),
                flex_row,
                pointer_events(PointerEvents::BoxNone),
                child(enter_left_drawer(drawer_card, rm))
            )
        },
    );

    let center = st!(
        view();
        relative,
        flex_1,
        min_w(px(0.0)),
        h_full,
        pt(move || {
            px(if store.viewport_flags_memo.get().win_trailing_controls {
                0.0
            } else {
                8.0
            })
        }),
        pb(px(8.0)),
        pr(px(8.0)),
        flex_row,
        child(main),
        child(docked_right),
        child(floating_right)
    );
    let icon_rail = dynamic(move || {
        let l = layout.get();
        workspace_icon_rail(store, l.rail_top_inset)
    });
    st!(
        view();
        key("island-posture-flat"),
        relative,
        flex_1,
        min_h(px(0.0)),
        size_full,
        flex_row,
        child(icon_rail),
        child(docked_sidebar),
        child(docked_support_sidebar),
        child(docked_apps_sidebar),
        child(center),
        child(pad_sidebar_drawer)
    )
}

/// Book Mode (`FoldPosture::BookVertical`): left half-screen (`[0..hinge_left - 6]`)
/// hosts Icon Rail + flexible Channel Sidebar; a quiet `P::canvas()` gutter strictly
/// clears the vertical fold crease; right half-screen (`[hinge_right + 6..width]`)
/// hosts the Main Floating Island + Floating Right Sheet.
fn render_book_vertical_row(
    store: ClientStore,
    layout: Memo<SidebarChromeLayout>,
    is_home_chat: Memo<bool>,
    in_home_cluster: Memo<bool>,
    has_right: Memo<bool>,
) -> View {
    let icon_rail = dynamic(move || {
        let l = layout.get();
        workspace_icon_rail(store, l.rail_top_inset)
    });
    let book_sidebar = dynamic(move || {
        let _ = layout.get();
        workspace_channel_sidebar_book(store)
    });
    let left_pane = st!(
        view();
        test_id("fold-book-left-pane"),
        flex_shrink_0,
        h_full,
        flex_row,
        overflow_hidden,
        w(move || {
            let vp = store.viewport.get();
            if let FoldPosture::BookVertical { hinge_left, .. } = store.fold_geometry.get().posture {
                px((hinge_left - vp.chrome.safe_left - 6.0).max(220.0))
            } else {
                px(320.0)
            }
        }),
        child(icon_rail),
        child(book_sidebar)
    );
    let hinge_gutter = st!(
        view();
        test_id("fold-vertical-hinge-gutter"),
        flex_shrink_0,
        h_full,
        bg(P::canvas()),
        w(move || {
            if let FoldPosture::BookVertical {
                hinge_left,
                hinge_right,
            } = store.fold_geometry.get().posture
            {
                px((hinge_right - hinge_left + 12.0).max(12.0))
            } else {
                px(12.0)
            }
        })
    );
    let main = render_main_island(store, is_home_chat, in_home_cluster, has_right, true);
    let floating_right = render_floating_right_sheet(store, has_right, true);
    let right_pane = st!(
        view();
        test_id("fold-book-right-pane"),
        relative,
        flex_1,
        min_w(px(0.0)),
        h_full,
        pt(move || {
            px(if store.viewport_flags_memo.get().win_trailing_controls {
                0.0
            } else {
                8.0
            })
        }),
        pb(px(8.0)),
        pr(px(8.0)),
        flex_row,
        child(main),
        child(floating_right)
    );
    st!(
        view();
        key("island-posture-book"),
        relative,
        flex_1,
        min_h(px(0.0)),
        size_full,
        flex_row,
        child(left_pane),
        child(hinge_gutter),
        child(right_pane)
    )
}

/// Tabletop / Flex Mode (`FoldPosture::TabletopHorizontal`): upper screen above the
/// horizontal crease hosts the channel header + reading stream; a quiet `P::canvas()`
/// horizontal hinge gutter clears the crease; lower screen hosts the quiet composer desk
/// (or active right inspector panel) so neither messages nor controls straddle the fold.
fn render_tabletop_column(store: ClientStore, is_home: Memo<bool>, has_right: Memo<bool>) -> View {
    let top_body = dynamic(move || {
        if is_home.get() {
            st!(view(); key("tabletop-top-home"), relative, flex_1, size_full, flex_col,
                child(channel_island_header(store)),
                child(workspace_lifecycle_banner(store)),
                child(message_stream(store)))
        } else {
            rail_workspace_view(store).key("tabletop-top-rail")
        }
    });
    let top_card = st!(
        island_card();
        test_id("desktop-floating-island"),
        relative,
        w_full,
        flex_1,
        min_h(px(0.0)),
        flex_col,
        child(top_body),
        child(channel_notify_menu_overlay(store))
    );
    let top_pane = st!(
        view();
        test_id("fold-tabletop-top-pane"),
        flex_shrink_0,
        w_full,
        px(px(8.0)),
        pt(move || {
            px(if store.viewport_flags_memo.get().win_trailing_controls {
                0.0
            } else {
                8.0
            })
        }),
        flex_col,
        h(move || {
            let vp = store.viewport.get();
            let tb_h = if store.viewport_flags_memo.get().win_trailing_controls {
                store.viewport_chrome_memo.get().titlebar_height.max(32.0)
            } else {
                0.0
            };
            if let FoldPosture::TabletopHorizontal { hinge_top, .. } =
                store.fold_geometry.get().posture
            {
                px((hinge_top - vp.chrome.safe_top - tb_h - 6.0).max(160.0))
            } else {
                px(320.0)
            }
        }),
        child(top_card)
    );
    let hinge_gutter = st!(
        view();
        test_id("fold-horizontal-hinge-gutter"),
        flex_shrink_0,
        w_full,
        bg(P::canvas()),
        h(move || {
            if let FoldPosture::TabletopHorizontal {
                hinge_top,
                hinge_bottom,
            } = store.fold_geometry.get().posture
            {
                px((hinge_bottom - hinge_top + 12.0).max(12.0))
            } else {
                px(12.0)
            }
        })
    );
    let render_desk_bar = move || {
        let desk_btn = |id: &str, icon: TideIcon, active: bool, cb: Box<dyn Fn()>| {
            ui_pressable(id, cb)
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(10.0))
                .border_1()
                .bg(if active {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_color(if active {
                    P::accent_border()
                } else {
                    P::line()
                })
                .items_center()
                .justify_center()
                .child(tide_icon(
                    icon,
                    17.5,
                    if active { P::accent() } else { P::ink2() },
                ))
        };
        dynamic(move || {
            let ch_open = store.pad_sidebar_drawer_open.get();
            let rp = store.right_panel.get();
            let ch_btn = desk_btn(
                "tabletop-desk-channels",
                TideIcon::PanelLeft,
                ch_open,
                Box::new(move || store.toggle_channel_sidebar()),
            );
            let pinned_btn = desk_btn(
                "tabletop-desk-pinned",
                TideIcon::Pin,
                rp == RightPanel::Pinned,
                Box::new(move || {
                    if store.right_panel.get_untracked() == RightPanel::Pinned {
                        store.set_right_panel_adaptive(RightPanel::None);
                    } else {
                        store.open_pinned_panel();
                    }
                }),
            );
            let members_btn = desk_btn(
                "tabletop-desk-members",
                TideIcon::Users,
                rp == RightPanel::Members,
                Box::new(move || {
                    let next = if store.right_panel.get_untracked() == RightPanel::Members {
                        RightPanel::None
                    } else {
                        RightPanel::Members
                    };
                    store.set_right_panel_adaptive(next);
                }),
            );
            let settings_btn = desk_btn(
                "tabletop-desk-settings",
                TideIcon::Settings,
                false,
                Box::new(move || store.open_settings_index()),
            );
            let ch_lbl = store.active_channel_meta_memo.get().map_or_else(
                || store.tr("workspaceFallbackName"),
                |m| format!("#{}", m.name),
            );
            let left = ui_row(8.0).min_w(px(0.0)).flex_1().child(ch_btn).child(
                ui_txt(ch_lbl, 13.0, FontWeight::SEMIBOLD, P::ink2())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            );
            let right = ui_row(6.0)
                .flex_shrink_0()
                .child(pinned_btn)
                .child(members_btn)
                .child(settings_btn);
            st!(
                ui_row(8.0);
                test_id("fold-tabletop-desk-bar"),
                flex_shrink_0,
                w_full,
                px(px(12.0)),
                py(px(6.0)),
                border_b_1,
                border_color(P::line()),
                justify_between,
                child(left),
                child(right)
            )
        })
    };
    let bottom_body = dynamic(move || {
        if has_right.get() {
            right_inspector_panel(store).key("tabletop-bottom-inspector")
        } else if !is_home.get() {
            st!(
                view();
                key("tabletop-bottom-rail-desk"),
                relative,
                flex_1,
                size_full,
                flex_col,
                justify_start,
                child(render_desk_bar())
            )
        } else {
            st!(view(); key("tabletop-bottom-composer"), relative, flex_1, size_full, flex_col,
                justify_between,
                on_file_drag_enter(move |_: &FileDragEvent| {
                    if store.editing_message_id.get_untracked().is_none() {
                        store.composer_drag_hover.set(true);
                    }
                }),
                on_file_drag_leave(move |_: &()| store.composer_drag_hover.set(false)),
                on_file_drop(move |ev: &FileDropEvent| {
                    store.composer_drag_hover.set(false);
                    handle_file_drop_for_scope(store, ComposerScope::Main, ev);
                }),
                child(render_desk_bar()),
                child(view().flex_1().min_h(px(0.0))),
                child(message_composer(store)),
                child(channel_file_drop_overlay(store)))
        }
    });
    let bottom_card = st!(
        island_card();
        test_id("fold-tabletop-desk-card"),
        relative,
        w_full,
        flex_1,
        flex_col,
        child(bottom_body)
    );
    let bottom_pane = st!(
        view();
        test_id("fold-tabletop-bottom-pane"),
        flex_1,
        min_h(px(0.0)),
        w_full,
        px(px(8.0)),
        pb(px(8.0)),
        flex_col,
        child(bottom_card)
    );
    let tabletop_drawer = when(
        move || store.pad_sidebar_drawer_open.get(),
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            let scrim = fade_backdrop(
                view()
                    .test_id("pad-sidebar-drawer-scrim")
                    .absolute()
                    .inset_0()
                    .bg(P::backdrop())
                    .on_press(move |_: &()| store.close_pad_sidebar_drawer()),
                rm,
            );
            let drawer_card = st!(
                view();
                test_id("pad-sidebar-drawer"),
                relative,
                w(move || {
                    px((store.viewport.get().width - 56.0)
                        .clamp(220.0, SidebarChromeLayout::PAD_DRAWER_WIDTH))
                }),
                h_full,
                rounded(px(R::LG)),
                bg(P::sheet_bg()),
                border_1,
                border_color(P::line_strong()),
                overflow_hidden,
                shadow(drawer_shadows(store)),
                child(workspace_channel_sidebar_drawer(store))
            );
            st!(
                view();
                absolute,
                inset_0,
                p(px(8.0)),
                flex_row,
                child(scrim),
                child(enter_left_drawer(drawer_card, rm))
            )
        },
    );
    st!(
        view();
        key("island-posture-tabletop"),
        relative,
        flex_1,
        min_h(px(0.0)),
        size_full,
        flex_col,
        child(top_pane),
        child(hinge_gutter),
        child(bottom_pane),
        child(tabletop_drawer)
    )
}

pub fn desktop_island_shell(store: ClientStore) -> View {
    let layout = computed(move || SidebarChromeLayout::resolve(&store.viewport.get()));
    let is_home_chat = computed(move || store.rail_view.get() == RailView::Home);
    let in_home_cluster = computed(move || store.rail_view.get().is_home_cluster());
    let has_right = computed(move || store.right_panel.get() != RightPanel::None);
    let fold_kind = computed(move || store.viewport_flags_memo.get().fold_kind);

    // Auto-restore channel sidebar when an auto-tucked right inspector closes or window widens >= 1180pt.
    effect(move || {
        let right_closed = store.right_panel.get() == RightPanel::None;
        let needs_tuck = store.viewport_flags_memo.get().tuck_sidebar_for_right;
        if (right_closed || !needs_tuck) && store.sidebar_auto_tucked.get_untracked() {
            batch(|| {
                store.sidebar_auto_tucked.set(false);
                store.sidebar_collapsed_desktop.set(false);
            });
        }
    });

    let win_titlebar = when(
        move || store.viewport_flags_memo.get().win_trailing_controls,
        move || {
            let brand = ui_row(6.0)
                .pl(px(14.0))
                .items_center()
                .select_none()
                .child(oarchat_brand_mark(13.5, P::ink3()))
                .child(
                    ui_txt("OarChat", 12.0, FontWeight::MEDIUM, P::ink3()).line_height(px(16.0)),
                );
            let cap_slot = view().w(px(138.0)).h_full().flex_shrink_0();
            st!(
                view();
                test_id("desktop-window-titlebar"),
                w_full,
                flex_shrink_0,
                h(move || px(store.viewport_chrome_memo.get().titlebar_height.max(32.0))),
                bg(P::canvas()),
                flex_row,
                items_center,
                justify_between,
                window_drag(true),
                child(brand),
                child(cap_slot)
            )
        },
    );

    let posture_body = dynamic(move || match fold_kind.get() {
        FoldPostureKind::BookVertical => {
            render_book_vertical_row(store, layout, is_home_chat, in_home_cluster, has_right)
        }
        FoldPostureKind::TabletopHorizontal => {
            render_tabletop_column(store, is_home_chat, has_right)
        }
        FoldPostureKind::Flat => {
            render_flat_island_row(store, layout, is_home_chat, in_home_cluster, has_right)
        }
    });

    st!(
        view();
        test_id("desktop-island-shell"),
        relative,
        size_full,
        bg(P::canvas()),
        flex_col,
        pt(move || {
            if store.viewport_flags_memo.get().is_touch {
                px(store.viewport_chrome_memo.get().safe_top)
            } else {
                px(0.0)
            }
        }),
        pb(move || {
            if store.viewport_flags_memo.get().is_touch {
                let kb = keyboard_height().0.max(0.0);
                px(kb.max(store.viewport_chrome_memo.get().safe_bottom))
            } else {
                px(0.0)
            }
        }),
        pl(move || {
            if store.viewport_flags_memo.get().is_touch {
                px(store.viewport_chrome_memo.get().safe_left)
            } else {
                px(0.0)
            }
        }),
        pr(move || {
            if store.viewport_flags_memo.get().is_touch {
                px(store.viewport_chrome_memo.get().safe_right)
            } else {
                px(0.0)
            }
        }),
        child(win_titlebar),
        child(posture_body),
        child(workspace_menu_overlay(store))
    )
}
