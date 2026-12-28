//! Pure Rust NSH UI for OarChat End-to-End Encrypted Notebook (Desktop Floating
//! Island + Mobile Touch-Native Hub + Docked Channel Notebook + Overlays).
//!
//! Strictly adheres to Quiet Precision v5.0 (Tide Slate):
//! - Zero hardcoded colors (consumes `TideAdaptivePalette` exclusively).
//! - Zero raw CJK / inline locale branches (100% `oarchat-i18n`).
//! - Single Primary Focus (`OarChatButtonVariant::Primary` reserved for 1 CTA).
//! - `.bounces(false)` on every `scroll()` / `list()`.
//! - `>= 44pt` mobile touch targets and `320px` narrow-screen safety.

use crate::message_stream::StreamHoverGate;
use crate::notebook_api;
use crate::notebook_context_menu as nb_ctx;
use crate::notebook_state::{
    DecryptedNotebookFolder, DecryptedNotebookNote, NB_FOCUS_MD_SOURCE, NB_FOCUS_QUICK_TODO,
    NB_FOCUS_TITLE, NotebookClientState, NotebookContextTarget, NotebookEditorMode,
    NotebookMobileSelectionState, NotebookScopeFilter, NotebookSyncStatus, NotebookTextFieldKind,
    NotebookVaultStage,
};
use crate::state::{ActiveOverlay as Ov, ClientStore, RailView as RV, RightPanel as RP};
use crate::{row_hover_wash, row_press_wash, with_icon_btn_feedback_store};
use nsh_core::element::{ImageSrc, Input, input};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use nsh_core::{AutoCapitalize, CanDrop, DragEvent, DragValue, ScrollbarSetting};
use oarchat_core::{
    NoteBlock, NoteImageItem, NotebookFolderColor, PassphraseStrength, contains_rich_markdown,
    detect_live_markdown_block_trigger, notebook_crypto,
};
use oarchat_protocol::notebook::NotebookCardDto;
use oarchat_theme::{
    BoxShadowSpec, LiquidGlassSpec, OpsToastTone, TideRadius as R, TideTypography as T,
};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuHeader, ContextMenuRow, ContextMenuSpec,
    K_COMPACT_VERTICAL_FADE_PT, K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT,
    OarChatButtonVariant, OarChatDialogBannerTone, OarChatDialogIconTone, OarChatScrollExt,
    SheetBadgeTone, SheetHeader, SheetRow, TideAdaptivePalette as P, TideIcon as I,
    oarchat_action_button, oarchat_bottom_sheet_overlay, oarchat_button, oarchat_confirm_dialog,
    oarchat_context_menu_card, oarchat_dialog_banner, oarchat_dialog_field, oarchat_input,
    oarchat_rich_dialog, oarchat_switch, oarchat_tooltip, tide_icon, ui_col, ui_divider,
    ui_pressable, ui_row, ui_txt, vertical_feed_fade,
};
use uuid::Uuid;

pub(super) fn tm(
    s: impl IntoReactive<SharedString>,
    sz: f32,
    c: impl IntoReactive<AdaptiveColor>,
) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
}

pub(super) fn nb_action_btn(
    id: &str,
    icon: I,
    lbl: impl IntoReactive<SharedString>,
    var: OarChatButtonVariant,
    vp: oarchat_ui::ViewportProfile,
    cb: impl Fn() + 'static,
) -> View {
    oarchat_action_button(id, Some(icon), lbl, var, vp, true, false, false, cb)
}

pub(super) fn nb_filter_chip(
    id: &str,
    lbl: impl IntoReactive<SharedString>,
    count: Option<usize>,
    active: bool,
    vp: oarchat_ui::ViewportProfile,
    cb: impl Fn() + 'static,
) -> View {
    let touch = vp.is_touch;
    let font_sz = T::scaled(if touch { 13.0 } else { T::CAPTION }, vp.text_scale);
    let mut inner = view()
        .min_h(px(if touch { 32.0 } else { 28.0 }))
        .px(px(if touch { 13.0 } else { 11.0 }))
        .py(px(5.0))
        .rounded(px(R::FULL))
        .border_1()
        .bg(if active {
            P::accent_soft()
        } else {
            P::surface()
        })
        .border_color(if active {
            P::accent_border()
        } else {
            P::line()
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            ui_txt(
                lbl,
                font_sz,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if active { P::accent() } else { P::ink2() },
            )
            .line_height(px(font_sz * 1.2))
            .truncate(),
        );
    if !touch {
        inner = inner.hover(move |s| {
            s.bg(if active {
                P::accent_soft()
            } else {
                P::subtle()
            })
            .border_color(if active {
                P::accent_border()
            } else {
                P::line_strong()
            })
        });
    }
    if let Some(n) = count
        && n > 0
    {
        let c_sz = T::scaled(if touch { 12.0 } else { 11.0 }, vp.text_scale);
        inner = inner.child(
            ui_txt(
                n.to_string(),
                c_sz,
                FontWeight::SEMIBOLD,
                if active { P::accent() } else { P::ink3() },
            )
            .line_height(px(c_sz * 1.2))
            .tabular_nums(),
        );
    }
    center_v(
        ui_pressable(id, cb)
            .flex_shrink_0()
            .min_h(px(if touch { 44.0 } else { 30.0 }))
            .rounded(px(R::FULL))
            .active(|s| s.opacity(0.86)),
    )
    .child(inner)
}

pub(super) fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}

pub(super) fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

pub(super) fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

/// Creates a scroll-gated hover controller pre-seeded at `y = 0.0` so the very
/// first scroll step immediately clears active hover and suppresses hover
/// background/action flashes while scrolling, while idle pointer enters still
/// activate synchronously in 0ms.
pub(super) fn new_scroll_hover_gate() -> StreamHoverGate {
    let gate = StreamHoverGate::new(nsh_core::prelude::Owner::current());
    gate.on_scroll_offset(0.0);
    gate
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct NotebookListCardSnap {
    id: Uuid,
    is_pinned: bool,
    is_starred: bool,
    is_locked: bool,
    is_trashed: bool,
    locked_hidden: bool,
    is_ch_scope: bool,
    folder_id: Option<Uuid>,
    folder_name: Option<String>,
    folder_color: Option<NotebookFolderColor>,
    title: String,
    snippet: String,
    todo_prog: Option<(usize, usize)>,
    img_cnt: usize,
    scope_label: String,
    time_label: String,
}

pub(super) fn snapshot_note_list_card(
    store: ClientStore,
    note: &DecryptedNotebookNote,
) -> NotebookListCardSnap {
    let locked_hidden = note.is_locked_hidden();
    let title = if locked_hidden && note.payload.title.trim().is_empty() {
        store.tr("notebookLockedBadge")
    } else if note.payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        note.payload.title.clone()
    };
    let snippet = if locked_hidden {
        store.tr("notebookLockedSnippet")
    } else {
        note.payload.snippet()
    };
    let todo_prog = (!locked_hidden)
        .then(|| note.payload.todo_progress())
        .flatten();
    let img_cnt = if locked_hidden {
        0
    } else {
        note.payload.image_count()
    };
    let (folder_name, folder_color) = note
        .folder_id
        .and_then(|fid| {
            store.notebook.folders.with_untracked(|fs| {
                fs.iter()
                    .find(|f| f.id == fid)
                    .map(|f| (f.payload.name.clone(), f.payload.color))
            })
        })
        .map_or((None, None), |(name, color)| (Some(name), Some(color)));
    let scope_label = if note.is_locked {
        store.tr("notebookScopeLocked")
    } else if note.scope == "channel" {
        note.channel_id
            .and_then(|cid| {
                store
                    .channels
                    .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
            })
            .unwrap_or_else(|| "general".to_string())
    } else {
        store.tr("notebookScopePrivate")
    };
    let now = chrono::Utc::now();
    let local_dt = note.updated_at.with_timezone(&chrono::Local);
    let local_now = now.with_timezone(&chrono::Local);
    let time_label = if local_dt.date_naive() == local_now.date_naive() {
        oarchat_i18n::formatters::format_chat_time(note.updated_at)
    } else {
        oarchat_i18n::formatters::format_date_divider(
            store.locale.get_untracked(),
            note.updated_at,
            now,
        )
    };
    NotebookListCardSnap {
        id: note.id,
        is_pinned: note.is_pinned,
        is_starred: note.is_starred,
        is_locked: note.is_locked,
        is_trashed: note.is_trashed(),
        locked_hidden,
        is_ch_scope: note.scope == "channel",
        folder_id: note.folder_id,
        folder_name,
        folder_color,
        title,
        snippet,
        todo_prog,
        img_cnt,
        scope_label,
        time_label,
    }
}

pub(super) fn copy_notebook_text(store: ClientStore, txt: String, toast_key: &'static str) {
    // Dispatch clipboard write synchronously inside the current user gesture and
    // report the actual `ClipboardWrite` result (never fake success on failure, #026).
    store.copy_text_with_toast(txt, store.tr(toast_key));
}

pub(super) fn e2ee_badge_pill(label: impl IntoReactive<SharedString>, locked_tone: bool) -> View {
    if locked_tone {
        return ui_row(4.0)
            .flex_shrink_0()
            .h(px(22.0))
            .px(px(8.0))
            .rounded(px(R::FULL))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .items_center()
            .child(tide_icon(I::Lock, 11.0, P::amber_text()))
            .child(tm(label, T::MICRO, P::amber_text()));
    }
    ui_row(4.0)
        .flex_shrink_0()
        .h(px(22.0))
        .px(px(7.0))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .items_center()
        .child(tide_icon(I::Shield, 11.0, P::green()))
        .child(tm(label, T::MICRO, P::ink3()))
}

pub(super) fn close_or_back_header_mobile(
    store: ClientStore,
    header_id: &'static str,
    title: impl IntoReactive<SharedString>,
    trailing: View,
) -> View {
    let back = center_v(with_icon_btn_feedback_store(
        ui_pressable("rail-mobile-back", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.pop_mobile_screen(move || {
                if !store.notebook.step_back_mobile() {
                    store.rail_view.set(RV::Home);
                }
            });
        })
        .flex_shrink_0()
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::MD)),
        store,
    ))
    .child(tide_icon(I::ArrowLeft, 20.0, P::ink2()));
    let left = ui_row(2.0)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(back)
        .child(
            tb(title, 16.0, P::ink())
                .flex_1()
                .line_height(px(20.0))
                .min_w(px(0.0))
                .truncate(),
        );
    ui_row(4.0)
        .test_id(header_id)
        .flex_shrink_0()
        .w_full()
        .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
        .pt(move || px(store.viewport_chrome_memo.get().safe_top))
        .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .justify_between()
        .overflow_hidden()
        .child(left)
        .child(trailing)
}

/* =========================================================================
1. MAIN NOTEBOOK RAIL WORKSPACE VIEW (Desktop 3-Pane + Mobile NavStack)
========================================================================= */

/// Root screen for mobile `MobileRoute::Rail` when `RailView::Notebook` is
/// active: ALWAYS renders either the Vault Gate or the Notebook List screen so
/// pushed child screens (`NotebookFolders`, `NotebookFolder`, `NotebookDetail`,
/// `NotebookReorder`) reveal the real list underneath during native iOS
/// interactive swipe-back gestures.
pub fn notebook_mobile_root_screen(store: ClientStore) -> View {
    oarchat_nshm::install_notebook_context_menu_bridge();
    notebook_api::hydrate_notebook(store);
    view()
        .test_id("notebook-pane-root")
        .relative()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(dynamic(move || {
            let stage = store.notebook.vault_stage.get();
            if stage != NotebookVaultStage::Unlocked {
                render_vault_gate_surface(store, stage, true).key("nb-vault-gate")
            } else {
                render_mobile_list_screen(store).key("nb-m-list")
            }
        }))
}

pub fn notebook_mobile_folders_screen(store: ClientStore) -> View {
    render_mobile_folders_screen(store)
}

pub fn notebook_mobile_folder_screen(store: ClientStore, folder_id: Uuid) -> View {
    render_mobile_folder_screen(store, folder_id)
}

pub fn notebook_mobile_detail_screen(store: ClientStore) -> View {
    render_mobile_detail_screen(store)
}

pub fn notebook_mobile_reorder_screen(store: ClientStore) -> View {
    render_mobile_reorder_screen(store)
}

pub fn notebook_context_menu_host_view(store: ClientStore) -> View {
    nb_ctx::render_notebook_context_menu_host(store)
}

pub fn notebook_pane_view(store: ClientStore) -> View {
    oarchat_nshm::install_notebook_context_menu_bridge();
    notebook_api::hydrate_notebook(store);
    let is_compact = computed(move || {
        let flags = store.viewport_flags_memo.get();
        let vp = store.viewport.get();
        let fold = store.fold_geometry.get();
        let pane_width = match fold.posture {
            oarchat_ui::FoldPosture::BookVertical { hinge_right, .. } => {
                (vp.width - hinge_right - vp.chrome.safe_right - 14.0).max(0.0)
            }
            _ => vp.width,
        };
        flags.is_compact_shell || pane_width < oarchat_ui::K_FOLDABLE_DUAL_PANE_BREAKPOINT
    });
    // Clear stale mobile folder drill-in ID whenever transitioning from compact
    // mobile layout back to desktop layout (W4a-F05, #070).
    effect(move || {
        if !is_compact.get() {
            store.notebook.mobile_active_folder_id.set(None);
        }
    });

    view()
        .test_id("notebook-pane-root")
        .relative()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(dynamic(move || {
            let compact = is_compact.get();
            let stage = store.notebook.vault_stage.get();
            if stage != NotebookVaultStage::Unlocked {
                render_vault_gate_surface(store, stage, compact).key("nb-vault-gate")
            } else if compact {
                render_mobile_notebook_surface(store).key("nb-mobile-ready")
            } else {
                render_desktop_notebook_surface(store).key("nb-desktop-ready")
            }
        }))
        .child(nb_ctx::render_notebook_context_menu_host(store))
}

mod blocks;
mod channel_panel;
mod desktop_shell;
mod dialogs;
mod mobile_shell;
mod vault_gate;

use blocks::*;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) use blocks::{editor_position_to_utf16_offset, format_readonly_code_fence};
pub use channel_panel::channel_notebook_panel;
pub(crate) use channel_panel::render_notebook_card_el;
use desktop_shell::*;
pub(crate) use dialogs::render_notebook_overlay;
use mobile_shell::*;
use vault_gate::*;
