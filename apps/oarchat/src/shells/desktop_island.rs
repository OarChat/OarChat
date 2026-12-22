//! Thin Quiet Precision v5.0 Desktop Floating Island Outer Shell (`width >= 900pt`).

use nsh_core::prelude::*;
use oarchat_theme::TideRadius as R;
use oarchat_ui::{TideAdaptivePalette as P, enter_right_drawer, enter_surface_fade};
use oarchat_views::{
    ClientStore, ComposerScope, RailView, RightPanel, SidebarChromeLayout,
    channel_file_drop_overlay, channel_island_header, channel_notify_menu_overlay,
    handle_file_drop_for_scope, message_composer, message_stream, rail_workspace_view,
    right_inspector_panel, workspace_channel_sidebar, workspace_icon_rail,
    workspace_lifecycle_banner, workspace_menu_overlay,
};

macro_rules! st {
    ($e:expr; $($m:ident $(($($a:tt)*))?),+ $(,)?) => {{ let v = $e; $(let v = v.$m($($($a)*)?);)+ v }};
}

fn island_card() -> View {
    st!(view(); h_full, rounded(px(R::LG)), bg(P::surface()), border_1, border_color(P::line()), overflow_hidden)
}

pub fn desktop_island_shell(store: ClientStore) -> View {
    let layout = SidebarChromeLayout::resolve(&store.viewport.get_untracked());
    let is_home = computed(move || store.rail_view.get() == RailView::Home);
    let has_right = computed(move || store.right_panel.get() != RightPanel::None);
    let prev_rail: Stored<RailView> = stored(store.rail_view.get_untracked());
    let body = dynamic(move || {
        let cur = store.rail_view.get();
        let switched = prev_rail.with(|p| {
            let changed = *p != cur;
            *p = cur;
            changed
        });
        let rm = store.viewport.get_untracked().reduce_motion;
        let inner = if is_home.get() {
            st!(view(); key("island-body-home"), relative, flex_1, size_full, flex_col,
                on_file_drag_enter(move |_: &FileDragEvent| store.composer_drag_hover.set(true)),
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
        } else {
            rail_workspace_view(store).key("island-body-rail")
        };
        if switched {
            enter_surface_fade(inner, rm)
        } else {
            inner
        }
    });
    let main = st!(island_card(); test_id("desktop-floating-island"), relative, flex_1, flex_col, child(body), child(channel_notify_menu_overlay(store)));
    let right = when(
        move || has_right.get(),
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            let panel_w = move || match store.right_panel.get() {
                RightPanel::Pinned => px(364.0),
                RightPanel::ChannelSettings => px(344.0),
                _ => px(320.0),
            };
            let drawer =
                st!(island_card(); w(panel_w), ml(px(8.0)), child(right_inspector_panel(store)));
            enter_right_drawer(drawer, rm)
        },
    );
    let sidebar = when(
        move || is_home.get(),
        move || workspace_channel_sidebar(store, layout.header_top_inset),
    );
    let center =
        st!(view(); flex_1, h_full, py(px(8.0)), pr(px(8.0)), flex_row, child(main), child(right));
    st!(view(); test_id("desktop-island-shell"), relative, size_full, bg(P::canvas()), flex_row,
        child(workspace_icon_rail(store, layout.rail_top_inset)), child(sidebar), child(center), child(workspace_menu_overlay(store)))
}
