//! Unified Quiet Precision v5.0 (Tide Slate) Context Menus (Desktop) &
//! Touch-Native Bottom Sheets / Selection Pill (Mobile) for OarChat Notebook.
//!
//! Covers all 5 Desktop right-click scenarios + TextField fallback + 4 Mobile
//! touch-native scenarios:
//! - Desktop: Block (+ `⋮⋮` handle), Selection, Note Card, Encrypted Image,
//!   Empty Canvas, and Auxiliary Text Fields (Title / Search / Tag / Markdown).
//! - Mobile: Ceramic Block Sheet, Ceramic Note Card Sheet, Floating Selection
//!   Pill (`320pt`-safe), and Obsidian Full-Screen Image Lightbox Sheet.

use crate::notebook_api;
use crate::notebook_state::{
    DecryptedNotebookNote, NB_FOCUS_TAG_ADD, NotebookBlockDragPayload, NotebookBlockDropTarget,
    NotebookClientState, NotebookContextMenuState, NotebookContextTarget, NotebookEditorMode,
    NotebookMobileDragState, NotebookScopeFilter, NotebookTextFieldKind,
};
use crate::state::{ActiveOverlay as Ov, ClientStore};
use nsh_core::element::input;
use nsh_core::geometry::point;
use nsh_core::keymap::When;
use nsh_core::prelude::*;
use nsh_core::{CanDrop, DragEvent, DragValue, Haptic, HapticImpact};
use oarchat_core::{NOTEBOOK_FOLDER_MAX_DEPTH, NoteBlock, NoteImageItem, NotebookFolderColor};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuHeader, ContextMenuRow, ContextMenuSpec,
    OarChatScrollExt, SheetBadgeTone, SheetHeader, SheetQuickTile, SheetRow, SheetSurfaceTone,
    TideAdaptivePalette as P, TideIcon as I, format_shortcut_badge, oarchat_bottom_sheet_overlay,
    oarchat_context_menu_card, oarchat_sheet_inset_card, oarchat_tooltip, tide_icon, ui_col,
    ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct NotebookNoteDragPayload {
    pub note_id: Uuid,
}

pub(crate) fn folder_color_adaptive(color: NotebookFolderColor) -> AdaptiveColor {
    match color {
        NotebookFolderColor::Neutral => P::ink3(),
        NotebookFolderColor::Tide => P::accent(),
        NotebookFolderColor::Emerald => P::green(),
        NotebookFolderColor::Amber => P::amber(),
        NotebookFolderColor::Violet => P::purple(),
        NotebookFolderColor::Terracotta => P::red(),
    }
}

pub(crate) fn folder_color_label_key(color: NotebookFolderColor) -> &'static str {
    match color {
        NotebookFolderColor::Neutral => "notebookFolderColorNeutral",
        NotebookFolderColor::Tide => "notebookFolderColorTide",
        NotebookFolderColor::Emerald => "notebookFolderColorEmerald",
        NotebookFolderColor::Amber => "notebookFolderColorAmber",
        NotebookFolderColor::Violet => "notebookFolderColorViolet",
        NotebookFolderColor::Terracotta => "notebookFolderColorTerracotta",
    }
}

pub(crate) fn note_card_drag_preview(title: String) -> View {
    view()
        .max_w(px(236.0))
        .px(px(11.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(P::surface())
        .border_1()
        .border_color(P::accent_border())
        .shadow_md()
        .flex_row()
        .items_center()
        .gap(px(7.0))
        .child(tide_icon(I::FileText, 13.5, P::accent()))
        .child(
            ui_txt(title, 12.0, FontWeight::SEMIBOLD, P::ink())
                .line_height(px(16.0))
                .truncate(),
        )
}

pub(crate) fn is_folder_ctx_target(nb: NotebookClientState, folder_id: Uuid) -> bool {
    nb.context_menu.with(|opt| {
        matches!(
            opt.as_ref().map(|m| &m.target),
            Some(NotebookContextTarget::Folder { folder_id: fid }) if *fid == folder_id
        )
    })
}

pub(crate) fn open_folder_editor_overlay(
    store: ClientStore,
    folder_id: Option<Uuid>,
    preset_parent_id: Option<Uuid>,
    auto_move_note_id: Option<Uuid>,
) {
    let nb = store.notebook;
    if let Some(fid) = folder_id
        && let Some(existing) = nb.find_folder_untracked(fid)
    {
        batch(|| {
            nb.folder_editor_name.set(existing.payload.name);
            nb.folder_editor_parent.set(existing.parent_folder_id);
            nb.folder_editor_color.set(existing.payload.color);
            nb.folder_editor_error.set(None);
        });
    } else {
        batch(|| {
            nb.folder_editor_name.set(String::new());
            nb.folder_editor_parent.set(preset_parent_id);
            nb.folder_editor_color.set(NotebookFolderColor::Tide);
            nb.folder_editor_error.set(None);
        });
    }
    store.overlay.set(Some(Ov::NotebookFolderEditor {
        folder_id,
        preset_parent_id,
        auto_move_note_id,
    }));
}

pub(crate) fn is_block_ctx_target(nb: NotebookClientState, block_id: &str) -> bool {
    nb.context_menu.with(|opt| {
        matches!(
            opt.as_ref().map(|m| &m.target),
            Some(NotebookContextTarget::Block { block_id: bid, .. }) if bid == block_id
        )
    })
}

pub(crate) fn is_card_ctx_target(nb: NotebookClientState, note_id: Uuid) -> bool {
    nb.context_menu.with(|opt| {
        matches!(
            opt.as_ref().map(|m| &m.target),
            Some(NotebookContextTarget::NoteCard { note_id: nid }) if *nid == note_id
        )
    })
}

pub(crate) fn is_image_ctx_target(nb: NotebookClientState, image_id: &str) -> bool {
    nb.context_menu.with(|opt| {
        matches!(
            opt.as_ref().map(|m| &m.target),
            Some(NotebookContextTarget::Image { image_id: iid, .. }) if iid == image_id
        )
    })
}

pub(crate) fn open_block_context_menu(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    x: f32,
    y: f32,
    is_mobile_sheet: bool,
) {
    let nb = store.notebook;
    let (sel_start, sel_end, selected_text) =
        notebook_api::resolve_block_selection(nb, note_id, block_id);
    if is_mobile_sheet {
        store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
    }
    nb.open_context_menu(
        NotebookContextTarget::Block {
            note_id,
            block_id: block_id.to_string(),
            selection_start: sel_start,
            selection_end: sel_end,
            selected_text,
        },
        x,
        y,
        is_mobile_sheet,
    );
}

pub(crate) fn open_field_context_menu(
    store: ClientStore,
    note_id: Option<Uuid>,
    field: NotebookTextFieldKind,
    key: &str,
    x: f32,
    y: f32,
) {
    let nb = store.notebook;
    let full = notebook_api::read_text_field_value(store, note_id, field);
    let (sel_start, sel_end, selected_text) = notebook_api::resolve_field_selection(nb, key, &full);
    nb.open_context_menu(
        NotebookContextTarget::TextField {
            note_id,
            field,
            selection_start: sel_start,
            selection_end: sel_end,
            selected_text,
        },
        x,
        y,
        false,
    );
}

pub(super) fn note_scope_subtitle(store: ClientStore, note: &DecryptedNotebookNote) -> String {
    if note.scope == "channel" {
        let ch_name = note
            .channel_id
            .and_then(|cid| {
                store
                    .channels
                    .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
            })
            .unwrap_or_else(|| "general".to_string());
        format!(
            "#{ch_name} · {}",
            store.tr_plural("notebookE2eeChannelBadge", note.member_count.max(1), &[])
        )
    } else {
        store.tr("notebookE2eePrivateBadge")
    }
}

pub(super) fn block_display_title(store: ClientStore, block: &NoteBlock) -> String {
    let kind = store.tr(match block {
        NoteBlock::Heading { .. } => "notebookInsertHeading",
        NoteBlock::Paragraph { .. } => "notebookInsertParagraph",
        NoteBlock::Todo { .. } => "notebookInsertTodo",
        NoteBlock::Callout { .. } => "notebookInsertCallout",
        NoteBlock::Code { .. } => "notebookInsertCode",
        NoteBlock::Quote { .. } => "notebookInsertQuote",
        NoteBlock::Images { .. } => "notebookInsertImage",
        NoteBlock::Divider { .. } => "notebookInsertDivider",
        NoteBlock::Unknown(_) => "notebookInsertParagraph",
    });
    let snippet = notebook_api::block_plain_text(block)
        .unwrap_or_default()
        .lines()
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take(18)
        .collect::<String>();
    if snippet.is_empty() {
        kind
    } else {
        format!("{kind} · {snippet}")
    }
}

/// Top-level host mounted inside `notebook_pane_view` and
/// `channel_notebook_panel`. Renders either the floating Desktop context menu
/// (`overlay().anchor_point(...)`) or the Mobile Ceramic Bottom Sheet
/// (`oarchat_bottom_sheet_overlay(...)`).
pub(crate) fn render_notebook_context_menu_host(store: ClientStore) -> View {
    let nb = store.notebook;
    view()
        .absolute()
        .inset_0()
        .pointer_events(PointerEvents::BoxNone)
        .child(dynamic(move || {
            let Some(ctx) = nb.context_menu.get() else {
                return view().pointer_events(PointerEvents::None);
            };
            if ctx.is_mobile_sheet {
                render_mobile_context_sheet(store, ctx)
            } else {
                render_desktop_context_overlay(store, ctx)
            }
        }))
        .child(dynamic(move || {
            let flags = store.viewport_flags_memo.get();
            if !(flags.is_touch || flags.is_compact_shell) {
                return view().pointer_events(PointerEvents::None);
            }
            let Some(nid) = nb.tag_editor_note_id.get() else {
                return view().pointer_events(PointerEvents::None);
            };
            render_mobile_tag_sheet(store, nid)
        }))
}

mod desktop_menus;
mod drag_reorder;
mod mobile_sheets;

pub(crate) use desktop_menus::*;
pub(crate) use drag_reorder::*;
pub(crate) use mobile_sheets::*;
