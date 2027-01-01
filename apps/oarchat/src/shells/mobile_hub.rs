//! Thin Quiet Precision v5.0 Mobile Hub Outer Shell (`width < 900pt`).
//!
//! Uses NSH's native [`NavStack`] / [`NavPage`] (`stack()` / `screen()`) so
//! every Level-2/Level-3 mobile screen (Channel Chat, Chat Inspector panels,
//! Rail sub-pages, Settings Index, Settings Detail, and Fullscreen Search)
//! participates in native iOS interactive swipe-back (`UINavigationController`
//! screen-edge & iOS 26 content pop) and Android predictive back gestures, and
//! owns its own full-bleed top safe-area background (`P::canvas()` for Level-1
//! Root Tabs vs `P::surface()` for Level-2 Push Pages).

use nsh_core::element::{screen, stack};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use nsh_core::{BackdropMaterial, BoxShadow, Color, ScreenAnimation};
use oarchat_theme::{
    BoxShadowSpec, LiquidGlassSpec, TideElevation, TideMotion as M, TidePalette, TideRadius as R,
};
use oarchat_ui::{
    TideAdaptivePalette as P, TideIcon, VerticalBarSide, WindowControlsSide, adaptive,
    enter_surface_fade, oarchat_brand_mark, tide_icon, to_nsh_color, ui_pressable, ui_row, ui_txt,
};
use oarchat_views::{
    ActiveOverlay as AO, ClientStore, IssueChannelId, MobileTab, NotebookClientState,
    NotebookEditorMode, NotebookFolderId, NotebookVaultStage, RailView, RightPanel,
    SettingsSection, ThemePreference, WorkspaceAppId, apps_mobile_center_screen,
    apps_mobile_detail_screen, attachments::is_audio_attachment, channel_notify_menu_overlay,
    command_palette_overlay, issues_mobile_channel_screen, issues_mobile_detail_screen,
    mobile_channel_chat_page_view, mobile_developer_docs_screen, mobile_dms_list_view,
    mobile_home_hub_view, mobile_profile_tab_view, mobile_settings_detail_view,
    mobile_settings_index_view, mobile_threads_list_view, mobile_workspace_subview,
    mobile_workspace_switcher_sheet, monitor_mobile_node_screen, notebook_context_menu_host_view,
    notebook_mobile_detail_screen, notebook_mobile_folder_screen, notebook_mobile_folders_screen,
    notebook_mobile_reorder_screen, notebook_mobile_root_screen, rail_workspace_view,
    right_inspector_panel, support_mobile_chat_screen, support_mobile_queue_screen,
    wire_settings_hydration,
};

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}

type TabSpec = (
    &'static str,
    MobileTab,
    TideIcon,
    &'static str,
    fn(ClientStore) -> u32,
);

const TABS: [TabSpec; 4] = [
    (
        "mobile-tab-chat",
        MobileTab::Home,
        TideIcon::Home,
        "railHome",
        ClientStore::channel_unread,
    ),
    (
        "mobile-tab-dms",
        MobileTab::Dms,
        TideIcon::Chat,
        "mobileTabMessages",
        ClientStore::mobile_messages_unread,
    ),
    (
        "mobile-tab-threads",
        MobileTab::Threads,
        TideIcon::Threads,
        "railThreads",
        ClientStore::unread_threads_count,
    ),
    (
        "mobile-tab-settings",
        MobileTab::Me,
        TideIcon::User,
        "mobileTabMe",
        |_| 0,
    ),
];

const DOCK_HEIGHT: f32 = 56.0;
const DOCK_RADIUS: f32 = LiquidGlassSpec::BORDER_RADIUS_PX;
const DOCK_MAX_WIDTH: f32 = 440.0;
const DOCK_TRACK_PAD: f32 = 4.0;
const DOCK_ITEM_HEIGHT: f32 = 48.0;
const DOCK_LENS_RADIUS: f32 = 24.0;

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

fn dock_outer_shadows(is_dark: bool) -> [BoxShadow; 2] {
    if is_dark {
        [
            shadow_from_spec(LiquidGlassSpec::DARK_OUTER_SHADOW),
            BoxShadow {
                offset_x: px(0.0),
                offset_y: px(2.0),
                blur: px(8.0),
                spread: px(0.0),
                color: Color::from(black().opacity(0.20)),
                inset: false,
            },
        ]
    } else {
        let ink = to_nsh_color(TidePalette::light().ink);
        [
            BoxShadow {
                offset_x: px(0.0),
                offset_y: px(8.0),
                blur: px(24.0),
                spread: px(-4.0),
                color: Color::from(ink.opacity(0.071)),
                inset: false,
            },
            BoxShadow {
                offset_x: px(0.0),
                offset_y: px(2.0),
                blur: px(6.0),
                spread: px(0.0),
                color: Color::from(ink.opacity(0.031)),
                inset: false,
            },
        ]
    }
}

fn tab_index(tab: MobileTab) -> usize {
    match tab {
        MobileTab::Home => 0,
        MobileTab::Dms => 1,
        MobileTab::Threads => 2,
        MobileTab::Me => 3,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MobileRoute {
    Hub,
    Rail,
    AppsDetail,
    BeaconNode,
    IssuesDetail,
    ChannelIssues(IssueChannelId),
    SupportChat,
    NotebookFolders,
    NotebookFolder(NotebookFolderId),
    NotebookDetail,
    NotebookReorder,
    Chat,
    ChatInspector,
    SettingsIndex,
    SettingsDetail,
    WorkspaceSubView,
    DeveloperDocs,
    Search,
}

pub(crate) fn has_blocking_modal_or_sheet(store: ClientStore) -> bool {
    let vp_w = store.viewport.get().width;
    let is_compact = store.viewport_flags_memo.get().is_compact_shell;
    store.overlay.with(Option::is_some)
        || store.workspace_menu_open.get()
        || store.pad_sidebar_drawer_open.get()
        || store.channel_notify_menu_open.get()
        || store.image_context_menu_key.with(Option::is_some)
        || store.link_context_menu_key.with(Option::is_some)
        || store.context_menu_message_id.with(Option::is_some)
        || store.command_palette_filter_menu_open.get() != 0
        || store.composer_plus_menu_open.get()
        || store.composer_emoji_open.get()
        || store.composer_schedule_menu_open.get()
        || store.composer_expanded.get()
        || store.thread_emoji_open.get()
        || store.reaction_picker_anchor.get() != oarchat_views::ReactionPickerAnchor::None
        || store.notebook.has_open_popover_or_menu()
        || store.has_mounted_beacon_modal()
        || store.has_mounted_pulse_modal()
        || store.has_mounted_issues_modal()
        || store.apps_rail_popover_open.get()
        || store.apps_mobile_sheet_app.with(Option::is_some)
        || (is_compact && store.has_mounted_pulse_popover())
        || (store.settings_open.get()
            && store.settings_section.get() == oarchat_views::SettingsSection::LiveSupport
            && (!is_compact || store.mobile_settings_detail_open.get())
            && store.support.rotate_hmac_confirm_open.get())
        || (!store.settings_open.get()
            && store.rail_view.get() == RailView::Support
            && store
                .support
                .has_mounted_workbench_popover(vp_w, is_compact))
}

pub(crate) fn narrow_desktop_titlebar_height(
    is_touch: bool,
    chrome: oarchat_ui::WindowChromeInsets,
) -> Option<f32> {
    if is_touch {
        return None;
    }
    match chrome.controls_side {
        WindowControlsSide::Leading => Some(chrome.titlebar_height.max(28.0)),
        WindowControlsSide::Trailing => Some(chrome.titlebar_height.max(32.0)),
        WindowControlsSide::None => None,
    }
}

fn render_tab_btn(store: ClientStore, (id, tab, icon, key, badge_fn): TabSpec) -> View {
    let is_active = computed(move || store.mobile_tab.get() == tab);
    let act = move || is_active.get() as usize;
    let badge_memo = computed(move || badge_fn(store));
    let badge_id = format!("{id}-badge");
    let on_tap = move || {
        dismiss_keyboard();
        let on_hub_root = !store.mobile_chat_open.get_untracked()
            && store.right_panel.get_untracked() == RightPanel::None
            && store.rail_view.get_untracked() == RailView::Home
            && !store.settings_open.get_untracked()
            && !store.command_palette_open.get_untracked();
        let same_tab = store.mobile_tab.get_untracked() == tab;
        if same_tab && on_hub_root {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.workspace_menu_open.set(false);
            store.trigger_mobile_tab_scroll_to_top(tab);
            return;
        }
        if !same_tab {
            store.trigger_haptic(nsh_core::Haptic::Selection);
        }
        batch(|| {
            store.workspace_menu_open.set(false);
            store.mobile_chat_open.set(false);
            store.composer_expanded.set(false);
            store.composer_schedule_menu_open.set(false);
            store.notebook.panel_editing.set(false);
            store.right_panel.set(RightPanel::None);
            store.rail_view.set(RailView::Home);
            store.active_workspace_app.set(None);
            store.dismiss_workspace_app_transient_overlays(true);
            store.notebook.reset_mobile_nav();
            store.support.mobile_chat_open.set(false);
            store.support.dismiss_all_popovers();
            store.close_settings();
            store.mobile_tab.set(tab);
        });
        if tab == MobileTab::Threads {
            oarchat_views::live_api::fetch_threads(store);
        }
    };
    let badge_pill = when(
        move || badge_memo.get() > 0,
        move || {
            let lbl = move || {
                let n = badge_memo.get();
                SharedString::from(if n > 99 { "99+".into() } else { n.to_string() })
            };
            let t = ui_txt(lbl, 10.5, FontWeight::BOLD, P::on_brand())
                .line_height(px(12.0))
                .tabular_nums();
            st!(view(); test_id(&badge_id), absolute, top(px(-4.0)), right(px(-9.0)), min_w(px(16.0)), h(px(16.0)),
                px(px(4.0)), rounded(px(R::FULL)), bg(P::brand_surface()), items_center, justify_center, child(t))
        },
    );
    let ic = tide_icon(icon, 20.0, move || [P::ink3(), P::ink()][act()]);
    let ic_box = st!(view(); relative, w(px(20.0)), h(px(20.0)), items_center, justify_center, child(ic), child(badge_pill));
    let lbl = dynamic(move || {
        ui_txt(
            move || store.tr(key),
            11.0,
            [FontWeight::MEDIUM, FontWeight::SEMIBOLD][act()],
            [P::ink3(), P::ink()][act()],
        )
        .line_height(px(13.0))
        .max_w(relative(1.0))
        .truncate()
    });
    let ink_light = to_nsh_color(TidePalette::light().ink);
    let hover_tint = AdaptiveColor::new(ink_light.opacity(0.03), white().opacity(0.06));
    let press_tint = AdaptiveColor::new(ink_light.opacity(0.045), white().opacity(0.08));
    st!(ui_pressable(id, on_tap); relative, flex_1, min_w(px(0.0)), h(px(DOCK_ITEM_HEIGHT)),
        px(px(2.0)), rounded(px(DOCK_LENS_RADIUS)),
        hover(move |s| s.bg(move || {
            if is_active.get() || store.viewport_flags_memo.get().is_touch {
                P::transparent()
            } else {
                hover_tint
            }
        })),
        active(move |s| s.opacity(1.0).bg(move || {
            if is_active.get() {
                P::transparent()
            } else {
                press_tint
            }
        })),
        flex_col, items_center, justify_center, gap(px(2.0)), child(ic_box), child(lbl))
}

fn render_floating_dock(store: ClientStore, reduce_motion_memo: Memo<bool>) -> View {
    let active_idx = computed(move || tab_index(store.mobile_tab.get()));
    let is_dark = computed(move || match store.theme.get() {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => dark(),
    });
    let (lg_l, lg_d) = (
        LiquidGlassSpec::palette(false),
        LiquidGlassSpec::palette(true),
    );
    let glass_top = adaptive(lg_l.top_tint, lg_d.top_tint);
    let glass_bot = adaptive(lg_l.bottom_tint, lg_d.bottom_tint);
    let glass_hairline = adaptive(lg_l.outer_hairline, lg_d.outer_hairline);
    let glass_rim = adaptive(lg_l.rim_mid, lg_d.rim_mid);

    let lens_top = AdaptiveColor::new(white().opacity(0.96), white().opacity(0.18));
    let lens_bot = AdaptiveColor::new(
        to_nsh_color(TidePalette::light().surface()).opacity(0.88),
        white().opacity(0.10),
    );
    let lens_border = AdaptiveColor::new(white(), white().opacity(0.165));

    let capsule = dynamic(move || {
        let dark_now = is_dark.get();
        let outer_shadows = dock_outer_shadows(dark_now);
        let lens_shadows: Vec<BoxShadow> = TideElevation::card_shadows(dark_now)
            .iter()
            .copied()
            .map(shadow_from_spec)
            .collect();
        let rim_spec = if dark_now {
            lg_d.rim_top_left
        } else {
            lg_l.rim_top_left
        };
        let inset_rim_shadow = BoxShadow {
            offset_x: px(0.0),
            offset_y: px(1.0),
            blur: px(0.0),
            spread: px(0.0),
            color: Color::from(to_nsh_color(rim_spec)),
            inset: true,
        };

        let prev_lens_idx: Stored<usize> = stored(active_idx.get_untracked());
        let animate_lens = computed(move || {
            let cur = active_idx.get();
            let changed = prev_lens_idx.with(|p| {
                let c = *p != cur;
                *p = cur;
                c
            });
            changed && !reduce_motion_memo.get()
        });

        let sliding_lens = view()
            .test_id("mobile-bottom-tabbar-lens")
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .left(px(0.0))
            .w(relative(0.25))
            .h_full()
            .pointer_events(PointerEvents::None)
            .rounded(px(DOCK_LENS_RADIUS))
            .bg_linear_to_b()
            .gradient_from(lens_top)
            .gradient_to(lens_bot)
            .border_1()
            .border_color(lens_border)
            .shadow(lens_shadows)
            .translate_x(move || relative(active_idx.get() as f32))
            .transition_transform()
            .duration(move || {
                if animate_lens.get() {
                    M::DOCK_MS
                } else {
                    0.0_f32
                }
            })
            .ease_bezier(
                M::EASE_OUT_CUBIC[0],
                M::EASE_OUT_CUBIC[1],
                M::EASE_OUT_CUBIC[2],
                M::EASE_OUT_CUBIC[3],
            );

        let tabs_row = TABS
            .into_iter()
            .fold(ui_row(0.0).relative().size_full(), |r, spec| {
                r.child(render_tab_btn(store, spec))
            });

        let track = view()
            .relative()
            .size_full()
            .child(sliding_lens)
            .child(tabs_row);

        let outer_hairline = view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::None)
            .rounded(px(DOCK_RADIUS))
            .border(px(0.5))
            .border_color(glass_hairline);

        let inner_rim = view()
            .absolute()
            .inset(px(0.5))
            .pointer_events(PointerEvents::None)
            .rounded(px(DOCK_RADIUS - 0.5))
            .border_1()
            .border_color(glass_rim);

        let glass = view()
            .test_id("mobile-liquid-glass-dock")
            .relative()
            .w_full()
            .h(px(DOCK_HEIGHT))
            .rounded(px(DOCK_RADIUS))
            .overflow_hidden()
            .backdrop_blur(px(LiquidGlassSpec::BLUR_SIGMA))
            .backdrop_material(BackdropMaterial::Thin)
            .bg_linear_to_b()
            .gradient_from(glass_top)
            .gradient_to(glass_bot)
            .shadow([inset_rim_shadow])
            .p(px(DOCK_TRACK_PAD))
            .child(track)
            .child(inner_rim)
            .child(outer_hairline);

        view()
            .w_full()
            .max_w(px(DOCK_MAX_WIDTH))
            .h(px(DOCK_HEIGHT))
            .rounded(px(DOCK_RADIUS))
            .shadow(outer_shadows)
            .child(glass)
    });

    st!(view(); absolute, left_0, right_0, bottom(px(0.0)),
        pointer_events(PointerEvents::BoxNone),
        items_center,
        pl(move || {
            let compact = store.viewport_flags_memo.get().is_mobile_compact_avatars;
            px(if compact { 12.0 } else { 16.0 } + store.viewport_chrome_memo.get().safe_left)
        }),
        pr(move || {
            let compact = store.viewport_flags_memo.get().is_mobile_compact_avatars;
            px(if compact { 12.0 } else { 16.0 } + store.viewport_chrome_memo.get().safe_right)
        }),
        pb(move || px(store.viewport_chrome_memo.get().safe_bottom.max(10.0))),
        child(capsule))
}

fn render_hub_page(
    store: ClientStore,
    is_hub_top: Memo<bool>,
    reduce_motion_memo: Memo<bool>,
) -> View {
    let prev_tab: Stored<MobileTab> = stored(store.mobile_tab.get_untracked());
    let tab_body = dynamic(move || {
        let cur = store.mobile_tab.get();
        let switched = prev_tab.with(|p| {
            let changed = *p != cur;
            *p = cur;
            changed
        });
        let page = match cur {
            MobileTab::Home => mobile_home_hub_view(store).key("mobile-screen-home"),
            MobileTab::Dms => mobile_dms_list_view(store).key("mobile-screen-dms"),
            MobileTab::Threads => mobile_threads_list_view(store).key("mobile-screen-threads"),
            MobileTab::Me => mobile_profile_tab_view(store).key("mobile-screen-profile"),
        };
        if switched {
            enter_surface_fade(page, reduce_motion_memo.get_untracked())
        } else {
            page
        }
    });
    // Only hide the root floating dock / adjust hub bottom padding when Hub itself
    // is the top route; opening a keyboard on pushed pages (Settings, Chat, Search)
    // must never unmount Hub's dock or trigger a layout/lens replay on pop.
    // On iPhone Duo 5.4" outer display (`duo_vertical_bar != None`), the horizontal
    // bottom dock yields to the native-aligned side vertical 4-Tab pill so vertical
    // height is maximized for content.
    let show_dock = computed(move || {
        store.viewport_flags_memo.get().duo_vertical_bar == VerticalBarSide::None
            && (!is_hub_top.get() || keyboard_height().0 <= 0.5)
    });
    let dock = when(
        move || show_dock.get(),
        move || render_floating_dock(store, reduce_motion_memo),
    );
    let content = st!(view(); size_full, overflow_hidden, child(tab_body));
    st!(view(); relative, size_full, bg(P::canvas()),
        pb(move || px(if is_hub_top.get() { keyboard_height().0.max(0.0) } else { 0.0 })),
        child(content), child(dock))
}

/// Authentic Apple iOS 27 iPhone Duo outer-display vertical control column (`466×678`
/// D-shape outer display with asymmetric `safe_right >= 48pt` or `safe_left >= 48pt`):
/// places navigation at top (Back `<` on pushed routes / Quick Compose `✎` on Hub),
/// symbol-only Search tool in upper-middle, and symbol-only Vertical Liquid Glass 4-Tab
/// Bar anchored at bottom — matching Apple's iPhone Duo HIG while keeping content full-height.
fn render_duo_outer_vertical_bar(
    store: ClientStore,
    is_hub_top: Memo<bool>,
    reduce_motion_memo: Memo<bool>,
) -> View {
    const VBAR_ITEM_H: f32 = 44.0;
    const VBAR_PAD: f32 = 4.0;
    const VBAR_PILL_W: f32 = 54.0;

    let active_idx = computed(move || tab_index(store.mobile_tab.get()));
    let is_dark = computed(move || match store.theme.get() {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => dark(),
    });
    let (lg_l, lg_d) = (
        LiquidGlassSpec::palette(false),
        LiquidGlassSpec::palette(true),
    );
    let glass_top = adaptive(lg_l.top_tint, lg_d.top_tint);
    let glass_bot = adaptive(lg_l.bottom_tint, lg_d.bottom_tint);
    let glass_hairline = adaptive(lg_l.outer_hairline, lg_d.outer_hairline);
    let lens_top = AdaptiveColor::new(white().opacity(0.96), white().opacity(0.18));
    let lens_bot = AdaptiveColor::new(
        to_nsh_color(TidePalette::light().surface()).opacity(0.88),
        white().opacity(0.10),
    );
    let lens_border = AdaptiveColor::new(white(), white().opacity(0.165));

    let pop_top_route = move || {
        if store.command_palette_open.get_untracked() {
            store.close_command_palette();
        } else if store.settings_open.get_untracked() {
            if store.mobile_settings_detail_open.get_untracked() {
                store.back_from_mobile_settings_detail();
            } else {
                store.close_settings();
            }
        } else if store.rail_view.get_untracked() == RailView::Notebook
            && store.notebook.step_back_mobile()
        {
            // Stepped back one Notebook sub-level (Reorder -> Detail -> Folder -> All Folders -> List).
        } else if store.step_back_workspace_app() {
            // Stepped back from Level-3 Workspace App Detail to Level-2 Apps Center.
        } else if store.rail_view.get_untracked() == RailView::Support
            && store.support.mobile_chat_open.get_untracked()
        {
            store.support.dismiss_all_popovers();
            store.support.mobile_chat_open.set(false);
        } else if store.rail_view.get_untracked() != RailView::Home {
            store.notebook.reset_mobile_nav();
            store.support.dismiss_all_popovers();
            store.support.mobile_chat_open.set(false);
            store.dismiss_workspace_app_transient_overlays(true);
            store.active_workspace_app.set(None);
            store.rail_view.set(RailView::Home);
        } else if store.right_panel.get_untracked() != RightPanel::None {
            store.notebook.panel_editing.set(false);
            store.right_panel.set(RightPanel::None);
        } else if store.mobile_chat_open.get_untracked() {
            store.channel_notify_menu_open.set(false);
            store.composer_expanded.set(false);
            store.composer_schedule_menu_open.set(false);
            store.mobile_chat_open.set(false);
        }
    };

    let inner = dynamic(move || {
        let side = store.viewport_flags_memo.get().duo_vertical_bar;
        if side == VerticalBarSide::None {
            return view();
        }
        let nav_circle = dynamic(move || {
            let on_hub = is_hub_top.get();
            let ic = if on_hub {
                TideIcon::Edit
            } else {
                TideIcon::ArrowLeft
            };
            ui_pressable("duo-vbar-nav-btn", move || {
                if on_hub {
                    store.overlay.set(Some(AO::MobileQuickActions));
                } else {
                    store.pop_mobile_screen(pop_top_route);
                }
            })
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::FULL))
            .backdrop_blur(px(LiquidGlassSpec::BLUR_SIGMA))
            .backdrop_material(BackdropMaterial::Thin)
            .bg_linear_to_b()
            .gradient_from(glass_top)
            .gradient_to(glass_bot)
            .border_1()
            .border_color(glass_hairline)
            .shadow(dock_outer_shadows(is_dark.get()))
            .items_center()
            .justify_center()
            .child(tide_icon(ic, 18.0, P::ink()))
        });

        let search_pill = ui_pressable("duo-vbar-search-btn", move || {
            if store.command_palette_open.get_untracked() {
                store.close_command_palette();
            } else {
                store.open_command_palette();
            }
        })
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::FULL))
        .backdrop_blur(px(LiquidGlassSpec::BLUR_SIGMA))
        .backdrop_material(BackdropMaterial::Thin)
        .bg_linear_to_b()
        .gradient_from(glass_top)
        .gradient_to(glass_bot)
        .border_1()
        .border_color(glass_hairline)
        .items_center()
        .justify_center()
        .child(tide_icon(TideIcon::Search, 18.0, P::ink2()));

        let vtabs = dynamic(move || {
            let dark_now = is_dark.get();
            let lens_shadows: Vec<BoxShadow> = TideElevation::card_shadows(dark_now)
                .iter()
                .copied()
                .map(shadow_from_spec)
                .collect();
            let prev_idx: Stored<usize> = stored(active_idx.get_untracked());
            let animate_lens = computed(move || {
                let cur = active_idx.get();
                let changed = prev_idx.with(|p| {
                    let c = *p != cur;
                    *p = cur;
                    c
                });
                changed && !reduce_motion_memo.get()
            });
            let lens = view()
                .test_id("duo-vertical-tabbar-lens")
                .absolute()
                .left(px(0.0))
                .right(px(0.0))
                .top(px(0.0))
                .h(px(VBAR_ITEM_H))
                .pointer_events(PointerEvents::None)
                .rounded(px(22.0))
                .bg_linear_to_b()
                .gradient_from(lens_top)
                .gradient_to(lens_bot)
                .border_1()
                .border_color(lens_border)
                .shadow(lens_shadows)
                .translate_y(move || px(active_idx.get() as f32 * VBAR_ITEM_H))
                .transition_transform()
                .duration(move || {
                    if animate_lens.get() {
                        M::DOCK_MS
                    } else {
                        0.0_f32
                    }
                })
                .ease_bezier(
                    M::EASE_OUT_CUBIC[0],
                    M::EASE_OUT_CUBIC[1],
                    M::EASE_OUT_CUBIC[2],
                    M::EASE_OUT_CUBIC[3],
                );

            let mut col = view().relative().w_full().flex_col();
            for (id, tab, icon, _key, badge_fn) in TABS {
                let is_act = computed(move || store.mobile_tab.get() == tab);
                let badge_m = computed(move || badge_fn(store));
                let badge = when(
                    move || badge_m.get() > 0,
                    move || {
                        let lbl = move || {
                            let n = badge_m.get();
                            SharedString::from(if n > 99 { "99+".into() } else { n.to_string() })
                        };
                        st!(view(); absolute, top(px(3.0)), right(px(3.0)), min_w(px(14.0)), h(px(14.0)),
                            px(px(3.0)), rounded(px(R::FULL)), bg(P::brand_surface()), items_center, justify_center,
                            child(ui_txt(lbl, 10.0, FontWeight::BOLD, P::on_brand()).line_height(px(11.0)).tabular_nums()))
                    },
                );
                let item = ui_pressable(id, move || {
                    dismiss_keyboard();
                    let on_hub_root = !store.mobile_chat_open.get_untracked()
                        && store.right_panel.get_untracked() == RightPanel::None
                        && store.rail_view.get_untracked() == RailView::Home
                        && !store.settings_open.get_untracked()
                        && !store.command_palette_open.get_untracked();
                    let same_tab = store.mobile_tab.get_untracked() == tab;
                    if same_tab && on_hub_root {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.workspace_menu_open.set(false);
                        store.trigger_mobile_tab_scroll_to_top(tab);
                        return;
                    }
                    if !same_tab {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                    }
                    batch(|| {
                        store.workspace_menu_open.set(false);
                        store.mobile_chat_open.set(false);
                        store.composer_expanded.set(false);
                        store.composer_schedule_menu_open.set(false);
                        store.notebook.panel_editing.set(false);
                        store.right_panel.set(RightPanel::None);
                        store.rail_view.set(RailView::Home);
                        store.active_workspace_app.set(None);
                        store.dismiss_workspace_app_transient_overlays(true);
                        store.notebook.reset_mobile_nav();
                        store.support.mobile_chat_open.set(false);
                        store.support.dismiss_all_popovers();
                        store.close_settings();
                        store.mobile_tab.set(tab);
                    });
                    if tab == MobileTab::Threads {
                        oarchat_views::live_api::fetch_threads(store);
                    }
                })
                .relative()
                .w_full()
                .h(px(VBAR_ITEM_H))
                .rounded(px(22.0))
                .items_center()
                .justify_center()
                .child(tide_icon(icon, 19.0, move || {
                    [P::ink3(), P::ink()][is_act.get() as usize]
                }))
                .child(badge);
                col = col.child(item);
            }

            let track = view().relative().w_full().child(lens).child(col);
            view()
                .test_id("duo-vertical-tabbar")
                .relative()
                .w(px(VBAR_PILL_W))
                .p(px(VBAR_PAD))
                .rounded(px(27.0))
                .overflow_hidden()
                .backdrop_blur(px(LiquidGlassSpec::BLUR_SIGMA))
                .backdrop_material(BackdropMaterial::Thin)
                .bg_linear_to_b()
                .gradient_from(glass_top)
                .gradient_to(glass_bot)
                .border_1()
                .border_color(glass_hairline)
                .shadow(dock_outer_shadows(dark_now))
                .child(track)
        });

        let rail = view()
            .test_id("duo-outer-vertical-bar")
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .w(px(64.0))
            .pointer_events(PointerEvents::BoxNone)
            .flex_col()
            .items_center()
            .gap(px(10.0))
            .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(46.0)))
            .pb(move || {
                let kb = keyboard_height().0.max(0.0);
                let sb = store.viewport_chrome_memo.get().safe_bottom.max(16.0);
                px(kb.max(sb))
            })
            .child(nav_circle)
            .child(search_pill)
            .child(view().flex_1())
            .child(vtabs);
        match side {
            VerticalBarSide::Right => rail.right(px(4.0)),
            VerticalBarSide::Left => rail.left(px(4.0)),
            VerticalBarSide::None => view(),
        }
    });
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(inner)
}

pub fn mobile_hub_shell(store: ClientStore) -> View {
    wire_settings_hydration(store);
    let reduce_motion_memo = store.reduce_motion_memo;
    let routes = computed(move || {
        let mut r = Vec::with_capacity(10);
        r.push(MobileRoute::Hub);
        let rv = store.rail_view.get();
        let in_apps_issues = rv == RailView::Apps
            && store.active_workspace_app.get() == Some(WorkspaceAppId::Issues);
        if store.mobile_chat_open.get() {
            r.push(MobileRoute::Chat);
            if let Some(ch_iss_id) = store.issues.mobile_channel_issues_id.get() {
                r.push(MobileRoute::ChannelIssues(ch_iss_id));
                if !in_apps_issues && store.issues.mobile_detail_open.get() {
                    r.push(MobileRoute::IssuesDetail);
                }
            }
        }
        if store.right_panel.get() != RightPanel::None {
            r.push(MobileRoute::ChatInspector);
        }
        if rv != RailView::Home {
            r.push(MobileRoute::Rail);
            if rv == RailView::Apps && store.active_workspace_app.get().is_some() {
                r.push(MobileRoute::AppsDetail);
                if store.active_workspace_app.get() == Some(WorkspaceAppId::Beacon)
                    && store.monitor.mobile_node_open.get()
                {
                    r.push(MobileRoute::BeaconNode);
                }
                if store.active_workspace_app.get() == Some(WorkspaceAppId::Issues)
                    && store.issues.mobile_detail_open.get()
                {
                    r.push(MobileRoute::IssuesDetail);
                }
            }
            if rv == RailView::Support && store.support.mobile_chat_open.get() {
                r.push(MobileRoute::SupportChat);
            }
            if rv == RailView::Notebook
                && store.notebook.vault_stage.get() == NotebookVaultStage::Unlocked
            {
                if store.notebook.mobile_folders_open.get() {
                    r.push(MobileRoute::NotebookFolders);
                }
                if let Some(active_fid) = store.notebook.mobile_active_folder_id.get() {
                    let path = store
                        .notebook
                        .folders
                        .with(|fs| NotebookClientState::folder_path_in(fs, active_fid));
                    for seg in path {
                        r.push(MobileRoute::NotebookFolder(seg.id));
                    }
                }
                if store.notebook.mobile_detail_open.get() {
                    r.push(MobileRoute::NotebookDetail);
                    if store.notebook.mobile_editing.get()
                        && store.notebook.mobile_reordering.get()
                        && store.notebook.editor_mode.get() != NotebookEditorMode::MarkdownSource
                    {
                        r.push(MobileRoute::NotebookReorder);
                    }
                }
            }
        }
        if store.settings_open.get() {
            if store.mobile_settings_detail_open.get() {
                if !store.mobile_settings_direct_detail.get() {
                    r.push(MobileRoute::SettingsIndex);
                }
                r.push(MobileRoute::SettingsDetail);
                if store.settings_section.get() == SettingsSection::Workspace
                    && store.workspace_subview.get().is_some()
                {
                    r.push(MobileRoute::WorkspaceSubView);
                }
                if store.settings_section.get() == SettingsSection::Developer
                    && store.developer_docs_open.get()
                {
                    r.push(MobileRoute::DeveloperDocs);
                }
            } else {
                r.push(MobileRoute::SettingsIndex);
            }
        }
        if store.command_palette_open.get() {
            r.push(MobileRoute::Search);
        }
        r
    });
    let is_hub_top = computed(move || routes.with(|r| r.len() <= 1));

    let anim = move || {
        if reduce_motion_memo.get() {
            ScreenAnimation::None
        } else {
            ScreenAnimation::Default
        }
    };
    let can_pop = move || !has_blocking_modal_or_sheet(store);
    // Auto-hide iOS/Android system status bar during fullscreen image & video previews
    // so edge-to-edge screenshots never collide with live OS clock/battery indicators.
    // For dark obsidian `MediaStaging`, keep the status bar visible with crisp light
    // foreground icons/text in BOTH Light and Dark app themes.
    let media_status_bar = computed(move || {
        store.overlay.with(|ov| match ov {
            Some(AO::ImageLightbox { .. } | AO::NotebookImageLightbox { .. }) => {
                StatusBarSetting::default()
                    .foreground(StatusBarStyle::Light)
                    .hidden(true)
                    .animated(true)
            }
            Some(AO::VideoPlayer { title, .. }) if !is_audio_attachment(title, "") => {
                StatusBarSetting::default()
                    .foreground(StatusBarStyle::Light)
                    .hidden(true)
                    .animated(true)
            }
            Some(AO::MediaStaging) => StatusBarSetting::default()
                .foreground(StatusBarStyle::Light)
                .hidden(false)
                .animated(true),
            _ => StatusBarSetting::default()
                .foreground(StatusBarStyle::Default)
                .hidden(false)
                .animated(true),
        })
    });

    let nav =
        stack().size_full().child(each(
            move || routes.get(),
            |route| *route,
            move |route, _| match route.get_untracked() {
                MobileRoute::Hub => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .child(render_hub_page(store, is_hub_top, reduce_motion_memo)),
                MobileRoute::Rail => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.notebook.reset_mobile_nav();
                        store.support.mobile_chat_open.set(false);
                        store.support.dismiss_all_popovers();
                        store.dismiss_workspace_app_transient_overlays(true);
                        store.apps_mobile_search_open.set(false);
                        store.active_workspace_app.set(None);
                        store.rail_view.set(RailView::Home);
                    })
                    .child(view().size_full().bg(P::canvas()).child(dynamic(move || {
                        let rv = store.rail_view.get();
                        if rv == RailView::Notebook {
                            notebook_mobile_root_screen(store).key("mobile-screen-nb-root")
                        } else if rv == RailView::Support {
                            support_mobile_queue_screen(store).key("mobile-screen-support-queue")
                        } else if rv == RailView::Apps {
                            apps_mobile_center_screen(store).key("mobile-screen-apps-center")
                        } else {
                            rail_workspace_view(store).key("mobile-screen-rail")
                        }
                    }))),
                MobileRoute::AppsDetail => {
                    screen()
                        .header_visible(false)
                        .status_bar(media_status_bar)
                        .animation(anim)
                        .pop_on_swipe(can_pop)
                        .pop_on_back(can_pop)
                        .on_dismiss(move |_: &()| {
                            store.dismiss_workspace_app_transient_overlays(true);
                            store.active_workspace_app.set(None);
                        })
                        .child(view().size_full().bg(P::surface()).child(
                            apps_mobile_detail_screen(store).key("mobile-screen-apps-detail"),
                        ))
                }
                MobileRoute::BeaconNode => {
                    screen()
                        .header_visible(false)
                        .status_bar(media_status_bar)
                        .animation(anim)
                        .pop_on_swipe(can_pop)
                        .pop_on_back(can_pop)
                        .on_dismiss(move |_: &()| {
                            store.dismiss_workspace_app_transient_overlays(true);
                        })
                        .child(view().size_full().bg(P::canvas()).child(
                            monitor_mobile_node_screen(store).key("mobile-screen-beacon-node"),
                        ))
                }
                MobileRoute::IssuesDetail => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.issues.mobile_detail_open.set(false);
                        store.issues.close_modal();
                        store.issues.dismiss_popovers();
                    })
                    .child(view().size_full().bg(P::canvas()).child(
                        issues_mobile_detail_screen(store).key("mobile-screen-issues-detail"),
                    )),
                MobileRoute::ChannelIssues(ch_id) => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.issues.mobile_channel_issues_id.set(None);
                        store.issues.mobile_detail_open.set(false);
                        store.issues.close_modal();
                        store.issues.dismiss_popovers();
                    })
                    .child(
                        view().size_full().bg(P::canvas()).child(
                            issues_mobile_channel_screen(store, ch_id)
                                .key("mobile-screen-channel-issues"),
                        ),
                    ),
                MobileRoute::SupportChat => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.support.dismiss_all_popovers();
                        store.support.mobile_chat_open.set(false);
                    })
                    .child(view().size_full().bg(P::surface()).child(
                        support_mobile_chat_screen(store).key("mobile-screen-support-chat"),
                    )),
                MobileRoute::NotebookFolders => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        let nb = store.notebook;
                        if nb.mobile_active_folder_id.get_untracked().is_none()
                            && !nb.mobile_detail_open.get_untracked()
                        {
                            nb.mobile_folders_open.set(false);
                        }
                    })
                    .child(view().size_full().bg(P::canvas()).child(
                        notebook_mobile_folders_screen(store).key("mobile-screen-nb-folders"),
                    )),
                MobileRoute::NotebookFolder(fid) => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        let nb = store.notebook;
                        if nb.mobile_active_folder_id.get_untracked() == Some(fid) {
                            let parent = nb
                                .find_folder_untracked(fid)
                                .and_then(|f| f.parent_folder_id);
                            nb.mobile_active_folder_id.set(parent);
                        }
                    })
                    .child(
                        view().size_full().bg(P::canvas()).child(
                            notebook_mobile_folder_screen(store, fid)
                                .key(format!("mobile-screen-nb-folder-{fid}")),
                        ),
                    ),
                MobileRoute::NotebookDetail => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        let nb = store.notebook;
                        batch(|| {
                            nb.mobile_detail_open.set(false);
                            nb.mobile_editing.set(false);
                            nb.mobile_reordering.set(false);
                            nb.mobile_drag.set(None);
                            nb.mobile_selection.set(None);
                        });
                    })
                    .child(view().size_full().bg(P::surface()).child(
                        notebook_mobile_detail_screen(store).key("mobile-screen-nb-detail"),
                    )),
                MobileRoute::NotebookReorder => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        let nb = store.notebook;
                        batch(|| {
                            nb.mobile_reordering.set(false);
                            nb.mobile_drag.set(None);
                        });
                    })
                    .child(view().size_full().bg(P::canvas()).child(
                        notebook_mobile_reorder_screen(store).key("mobile-screen-nb-reorder"),
                    )),
                MobileRoute::Chat => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.channel_notify_menu_open.set(false);
                        store.composer_expanded.set(false);
                        store.composer_schedule_menu_open.set(false);
                        store.mobile_chat_open.set(false);
                    })
                    .child(
                        view()
                            .size_full()
                            .bg(P::surface())
                            .child(mobile_channel_chat_page_view(store).key("mobile-screen-chat")),
                    ),
                MobileRoute::ChatInspector => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.notebook.panel_editing.set(false);
                        store.right_panel.set(RightPanel::None);
                    })
                    .child(
                        view()
                            .size_full()
                            .bg(P::surface())
                            .child(right_inspector_panel(store).key("mobile-screen-inspector")),
                    ),
                MobileRoute::SettingsIndex => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.close_settings();
                    })
                    .child(mobile_settings_index_view(store).key("mobile-screen-settings")),
                MobileRoute::SettingsDetail => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.back_from_mobile_settings_detail();
                    })
                    .child(mobile_settings_detail_view(store).key("mobile-screen-settings-detail")),
                MobileRoute::WorkspaceSubView => {
                    let can_pop_ws =
                        move || can_pop() && !store.sso_busy.get() && !store.scim_busy.get();
                    screen()
                        .header_visible(false)
                        .status_bar(media_status_bar)
                        .animation(anim)
                        .pop_on_swipe(can_pop_ws)
                        .pop_on_back(can_pop_ws)
                        .on_dismiss(move |_: &()| {
                            store.force_dismiss_workspace_subview();
                        })
                        .child(
                            mobile_workspace_subview(store).key("mobile-screen-workspace-subview"),
                        )
                }
                MobileRoute::DeveloperDocs => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.developer_docs_open.set(false);
                    })
                    .child(mobile_developer_docs_screen(store).key("mobile-screen-dev-docs")),
                MobileRoute::Search => screen()
                    .header_visible(false)
                    .status_bar(media_status_bar)
                    .animation(anim)
                    .pop_on_swipe(can_pop)
                    .pop_on_back(can_pop)
                    .on_dismiss(move |_: &()| {
                        store.mark_escape_consumed();
                        store.close_command_palette();
                    })
                    .child(
                        view()
                            .relative()
                            .size_full()
                            .bg(P::surface())
                            .child(command_palette_overlay(store).key("mobile-screen-search")),
                    ),
            },
        ));

    let desktop_bar = when(
        move || {
            narrow_desktop_titlebar_height(
                store.viewport_flags_memo.get().is_touch,
                store.viewport_chrome_memo.get(),
            )
            .is_some()
        },
        move || {
            let win_brand = when(
                move || {
                    store.viewport_chrome_memo.get().controls_side == WindowControlsSide::Trailing
                },
                move || {
                    ui_row(6.0)
                        .pl(px(12.0))
                        .items_center()
                        .select_none()
                        .child(oarchat_brand_mark(13.5, P::ink3()))
                        .child(
                            ui_txt("OarChat", 12.0, FontWeight::MEDIUM, P::ink3())
                                .line_height(px(16.0)),
                        )
                },
            );
            st!(view(); test_id("narrow-desktop-titlebar"), w_full, flex_shrink_0,
                h(move || {
                    let h = narrow_desktop_titlebar_height(
                        store.viewport_flags_memo.get().is_touch,
                        store.viewport_chrome_memo.get(),
                    )
                    .unwrap_or(28.0);
                    px(h)
                }),
                bg(P::canvas()), flex_row, items_center, window_drag(true), child(win_brand))
        },
    );
    let duo_vbar = when(
        move || store.viewport_flags_memo.get().duo_vertical_bar != VerticalBarSide::None,
        move || render_duo_outer_vertical_bar(store, is_hub_top, reduce_motion_memo),
    );
    let nav_wrap = st!(view(); flex_1, min_h(px(0.0)), w_full, child(nav));

    st!(view(); test_id("mobile-hub-shell"), relative, size_full, bg(P::canvas()), flex_col,
    child(desktop_bar),
    child(nav_wrap),
    child(duo_vbar),
    child(mobile_workspace_switcher_sheet(store)),
    child(channel_notify_menu_overlay(store)),
    child(when(
        move || store.rail_view.get() == RailView::Notebook,
        move || notebook_context_menu_host_view(store),
    )))
}
