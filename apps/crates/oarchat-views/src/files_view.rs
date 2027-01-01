//! 1:1 Quiet Precision v5.0 (Tide Slate) Files Center view for Desktop & Mobile.
//! Mirrors Flutter `FilesPane` with `OarChatPageHeader`, list/grid mode switch,
//! refresh button, IME-safe search bar with debounced remote search, channel /
//! uploaded-by-me / sort filter pills, horizontal semantic file-type chip strip,
//! real thumbnail rendering, type-aware preview dispatch (image lightbox, video/audio
//! player, inline document/code preview), jump-to-message, download state tracking,
//! desktop right-click & hover menus, mobile grouped cards & bottom action sheets,
//! and reference-guarded destructive file deletion.

use crate::attachments::{self as att, FileBadgeStyle, WorkspaceFileCategory};
use crate::live_api::{self, spawn_app};
use crate::live_api_ext;
use crate::mentions_view::{format_relative_day, format_triage_channel_label};
use crate::state::{
    ActiveOverlay as Ov, ClientStore, FilesSortOrder, FilesViewMode, MediaVariant, RailView as RV,
    WorkspaceFileItem,
};
use crate::{with_icon_btn_feedback, with_icon_btn_feedback_store, with_row_press_feedback_touch};
use chrono::Utc;
use nsh_core::PointerEvents;
use nsh_core::element::{Composition, ElementRef, ImageSrc, input};
use nsh_core::prelude::*;
use oarchat_theme::{TideFontFamilies, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuHeader, ContextMenuRow, ContextMenuSpec,
    K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT, OarChatButtonVariant as BVar,
    OarChatScrollExt, SheetHeader, SheetQuickTile, SheetRow, TideAdaptivePalette as P,
    TideIcon as I, ViewportProfile, enter_modal_sheet, enter_popover, fade_backdrop,
    oarchat_action_button, oarchat_bottom_sheet_overlay, oarchat_button, oarchat_confirm_dialog,
    oarchat_context_menu_card, oarchat_tooltip, skeleton_pulse, tide_icon, ui_col, ui_divider,
    ui_pressable, ui_row, ui_txt, vertical_feed_fade,
};
use std::collections::HashMap;
use std::sync::Arc;
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}

fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

pub(crate) fn sort_order_i18n_key(order: FilesSortOrder) -> &'static str {
    match order {
        FilesSortOrder::Newest => "filesSortNewest",
        FilesSortOrder::Oldest => "filesSortOldest",
        FilesSortOrder::Largest => "filesSortLargest",
        FilesSortOrder::NameAsc => "filesSortNameAsc",
    }
}

pub(crate) fn format_file_channel_label(store: ClientStore, file: &WorkspaceFileItem) -> String {
    if let Some(cid) = file.channel_id {
        let fallback = (!file.channel_name.trim().is_empty()).then_some(file.channel_name.as_str());
        let label = format_triage_channel_label(store, cid, fallback);
        if !label.is_empty() {
            return label;
        }
    }
    let raw = file.channel_name.trim();
    if raw.is_empty() {
        return String::new();
    }
    if file.channel_kind.as_deref() == Some("dm") || raw.starts_with('#') {
        raw.to_string()
    } else {
        format!("#{raw}")
    }
}

pub(crate) fn is_file_referenced_by_message(file: &WorkspaceFileItem) -> bool {
    file.message_id.is_some() || file.parent_id.is_some()
}

pub(crate) fn can_delete_file(store: ClientStore, file: &WorkspaceFileItem) -> bool {
    if store.is_workspace_admin_or_owner() {
        return true;
    }
    let me_uid = store.effective_current_user_id();
    me_uid.is_some() && file.uploader_id == me_uid
}

pub(crate) fn can_jump_to_file(file: &WorkspaceFileItem) -> bool {
    file.message_id.is_some() || file.channel_id.is_some()
}

pub(crate) fn open_file_preview(store: ClientStore, file: &WorkspaceFileItem) {
    store.trigger_haptic(nsh_core::Haptic::Selection);
    let origin = file
        .channel_id
        .zip(file.message_id)
        .map(|(channel_id, message_id)| crate::state::PreviewOrigin {
            channel_id,
            message_id,
            parent_id: file.parent_id,
        });
    if att::is_raster_image_attachment(&file.name, &file.mime) {
        store.lightbox_zoom.set(Default::default());
        store.lightbox_rotation_deg.set(0);
        if store.is_live_connected_untracked() {
            live_api::resolve_file_media_url_priority(store, file.id, "original", &file.mime, true);
        }
        store.overlay.set(Some(Ov::ImageLightbox {
            file_id: Some(file.id),
            title: file.name.clone(),
            url: None,
            size_bytes: file.size_bytes,
            width: None,
            height: None,
            gallery: Vec::new(),
            index: 0,
            origin,
        }));
        return;
    }
    if att::is_video_attachment(&file.name, &file.mime)
        || att::is_audio_attachment(&file.name, &file.mime)
    {
        if store.is_live_connected_untracked() {
            live_api::resolve_file_media_url_priority(store, file.id, "original", &file.mime, true);
        }
        store.overlay.set(Some(Ov::VideoPlayer {
            file_id: Some(file.id),
            title: file.name.clone(),
            url: None,
            size_bytes: file.size_bytes,
            origin,
        }));
        return;
    }
    let _ = store.begin_file_preview_request();
    store.overlay.set(Some(Ov::FilePreview {
        file_id: Some(file.id),
        name: file.name.clone(),
        mime: file.mime.clone(),
        size_bytes: file.size_bytes,
        snippet: String::new(),
        origin,
    }));
    // Gate inline preview fetches by format-specific memory cap (15 MB rich binary / 2 MB text)
    if att::is_inline_previewable(&file.name, &file.mime, file.size_bytes) {
        live_api_ext::fetch_file_preview(
            store,
            file.id,
            file.name.clone(),
            file.mime.clone(),
            file.size_bytes,
        );
    } else {
        let fmt = crate::file_preview::classify_preview_format(&file.name, &file.mime);
        if fmt.is_supported() && file.size_bytes > fmt.max_download_bytes() as u64 {
            store.file_preview_error.set(Some((
                file.id,
                crate::file_preview::FilePreviewDecodeError::TooLarge {
                    max_bytes: fmt.max_download_bytes() as u64,
                },
            )));
        }
    }
}

pub(crate) fn copy_file_name(store: ClientStore, name: String) {
    let write = set_clipboard_text(name);
    spawn_app(async move {
        let res = write.await;
        if matches!(res, ClipboardWrite::Failed) {
            store.toast_err("copyFailedToast");
        } else {
            store.toast_ok("copiedFileNameToast");
        }
    });
}

pub(crate) fn request_delete_file(store: ClientStore, file: &WorkspaceFileItem) {
    if is_file_referenced_by_message(file) {
        store.toast_info("filesDeleteReferencedToast");
        return;
    }
    store.overlay.set(Some(Ov::ConfirmDeleteFile {
        file_id: file.id,
        name: file.name.clone(),
    }));
}

#[derive(Clone, PartialEq)]
pub(crate) struct FileChannelOption {
    pub id: Uuid,
    pub label: String,
    pub is_direct: bool,
    pub is_private: bool,
}

fn file_channel_icon(is_direct: bool, is_private: bool) -> I {
    if is_direct {
        I::Chat
    } else if is_private {
        I::Lock
    } else {
        I::Hash
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct FilesViewData {
    pub total_items: usize,
    pub base_category_count: usize,
    pub category_counts: HashMap<WorkspaceFileCategory, usize>,
    pub visible: Vec<WorkspaceFileItem>,
    pub total_bytes: u64,
    pub channels: Vec<FileChannelOption>,
}

pub(crate) fn available_file_channels(
    store: ClientStore,
    items: &[WorkspaceFileItem],
    active_channel_filter: Option<Uuid>,
) -> Vec<FileChannelOption> {
    let mut seen: HashMap<Uuid, (String, bool, bool)> = HashMap::new();
    let ranks = store.channel_sort_ranks();
    store.channels.with(|chs| {
        for ch in chs {
            let is_dm = ch.is_direct();
            let is_priv = ch.kind == "private";
            let label = if is_dm {
                ch.name.clone()
            } else {
                format!("#{}", ch.name)
            };
            seen.insert(ch.id, (label, is_dm, is_priv));
        }
    });
    for f in items {
        let Some(cid) = f.channel_id else {
            continue;
        };
        let label = format_file_channel_label(store, f);
        let prev = seen.get(&cid).map(|(_, d, p)| (*d, *p));
        let is_dm = prev.map_or_else(
            || {
                matches!(f.channel_kind.as_deref(), Some("dm" | "direct"))
                    || (!label.is_empty() && !label.starts_with('#'))
            },
            |(d, _)| d,
        );
        let is_priv = prev.map_or_else(|| f.channel_kind.as_deref() == Some("private"), |(_, p)| p);
        if !label.is_empty() {
            seen.insert(cid, (label, is_dm, is_priv));
        } else {
            seen.entry(cid)
                .or_insert_with(|| (cid.to_string(), is_dm, is_priv));
        }
    }
    if let Some(active_id) = active_channel_filter
        && !seen.contains_key(&active_id)
    {
        let fallback = store.tr("filesCurrentChannelFallback");
        seen.insert(active_id, (fallback, false, false));
    }
    let mut out: Vec<FileChannelOption> = seen
        .into_iter()
        .map(|(id, (label, is_direct, is_private))| FileChannelOption {
            id,
            label,
            is_direct,
            is_private,
        })
        .collect();
    out.sort_by(|a, b| {
        let ra = ranks
            .get(&a.id)
            .copied()
            .unwrap_or((u8::from(a.is_direct), usize::MAX));
        let rb = ranks
            .get(&b.id)
            .copied()
            .unwrap_or((u8::from(b.is_direct), usize::MAX));
        ra.cmp(&rb).then_with(|| {
            strip_leading_hash(&a.label)
                .to_lowercase()
                .cmp(&strip_leading_hash(&b.label).to_lowercase())
        })
    });
    out
}

pub(crate) fn compute_files_view_data(store: ClientStore) -> FilesViewData {
    let _loc = store.locale.get();
    let items = store.workspace_files.get();
    let query = store.files_search_query.get();
    let category = store.files_category.get();
    let channel_filter = store.files_channel_filter.get();
    let only_mine = store.files_only_mine.get();
    let sort_order = store.files_sort.get();
    let me_uid = store.effective_current_user_id();
    let (me_name, is_live) = if only_mine && me_uid.is_none() {
        (
            store.current_user_name.get().trim().to_string(),
            store.is_live_connected(),
        )
    } else {
        (String::new(), false)
    };

    let q = query.trim().to_lowercase();
    let mut category_counts: HashMap<WorkspaceFileCategory, usize> = HashMap::new();
    let mut base_category_count = 0usize;
    let mut visible = Vec::with_capacity(items.len());
    let mut total_bytes = 0u64;

    for file in &items {
        if let Some(cid) = channel_filter
            && file.channel_id != Some(cid)
        {
            continue;
        }
        if only_mine {
            let is_mine = match me_uid {
                Some(uid) => file.uploader_id == Some(uid),
                None => {
                    !is_live
                        && !me_name.is_empty()
                        && file.uploader_id.is_none()
                        && file.uploader.trim().eq_ignore_ascii_case(&me_name)
                }
            };
            if !is_mine {
                continue;
            }
        }
        if !q.is_empty() {
            let ch_lbl = format_file_channel_label(store, file).to_lowercase();
            let ext = att::file_extension_lower(&file.name);
            let matches = file.name.to_lowercase().contains(&q)
                || file.uploader.to_lowercase().contains(&q)
                || ch_lbl.contains(&q)
                || ext.contains(&q);
            if !matches {
                continue;
            }
        }
        base_category_count += 1;
        let cat = att::workspace_file_category(&file.name, &file.mime);
        *category_counts.entry(cat).or_insert(0) += 1;
        if category == WorkspaceFileCategory::All || cat == category {
            total_bytes = total_bytes.saturating_add(file.size_bytes);
            visible.push(file.clone());
        }
    }

    match sort_order {
        FilesSortOrder::Newest => visible.sort_by_key(|a| std::cmp::Reverse(a.created_at)),
        FilesSortOrder::Oldest => visible.sort_by_key(|a| a.created_at),
        FilesSortOrder::Largest => visible.sort_by(|a, b| {
            b.size_bytes
                .cmp(&a.size_bytes)
                .then_with(|| b.created_at.cmp(&a.created_at))
        }),
        FilesSortOrder::NameAsc => {
            visible.sort_by_key(|a| a.name.to_lowercase());
        }
    }

    let channels = available_file_channels(store, &items, channel_filter);

    FilesViewData {
        total_items: items.len(),
        base_category_count,
        category_counts,
        visible,
        total_bytes,
        channels,
    }
}

pub(crate) fn has_active_filters(store: ClientStore) -> bool {
    !store.files_search_query.get().trim().is_empty()
        || store.files_category.get() != WorkspaceFileCategory::All
        || store.files_channel_filter.get().is_some()
        || store.files_only_mine.get()
}

pub(crate) fn apply_scope_filter(store: ClientStore, channel_id: Option<Uuid>, only_mine: bool) {
    let changed = store.files_channel_filter.get_untracked() != channel_id
        || store.files_only_mine.get_untracked() != only_mine;
    batch(|| {
        store.files_channel_filter.set(channel_id);
        store.files_only_mine.set(only_mine);
        if changed {
            store.files_cursor_created_at.set(None);
            store.files_cursor_id.set(None);
            store.files_has_more.set(false);
        }
    });
    if changed {
        live_api::fetch_workspace_files(store, channel_id, only_mine, true);
    }
}

pub(crate) fn reset_files_filters(store: ClientStore) {
    let prev_ch = store.files_channel_filter.get_untracked();
    let prev_mine = store.files_only_mine.get_untracked();
    let scope_changed = prev_ch.is_some() || prev_mine;
    batch(|| {
        store.files_search_query.set(String::new());
        store.files_category.set(WorkspaceFileCategory::All);
        store.files_channel_filter.set(None);
        store.files_only_mine.set(false);
        store
            .files_search_seq
            .set(store.files_search_seq.get_untracked().wrapping_add(1));
        if scope_changed {
            store.files_cursor_created_at.set(None);
            store.files_cursor_id.set(None);
            store.files_has_more.set(false);
        }
    });
    if scope_changed {
        live_api::fetch_workspace_files(store, None, false, true);
    }
}

fn strip_leading_hash(raw: &str) -> &str {
    raw.strip_prefix('#').map_or(raw, str::trim)
}

#[allow(clippy::too_many_arguments)]
fn filter_chip_btn(
    id: &str,
    icon: Option<I>,
    label: impl IntoReactive<SharedString>,
    count: Option<usize>,
    trailing: Option<I>,
    active: impl Fn() -> bool + Copy + 'static,
    touch: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let min_h = if touch { 44.0 } else { 30.0 };
    let px_pad = if touch { 12.0 } else { 10.0 };
    let rad = if touch { R::MD } else { R::SM };
    let mut b = ui_pressable(id, on_press)
        .flex_shrink_0()
        .min_h(px(min_h))
        .px(px(px_pad))
        .rounded(px(rad))
        .border_1()
        .bg(move || [P::surface(), P::accent_soft()][active() as usize])
        .border_color(move || [P::line(), P::accent_border()][active() as usize])
        .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][active() as usize]))
        .active(|s| s.opacity(0.84))
        .flex_row()
        .items_center()
        .gap(px(5.0));
    if let Some(ic) = icon {
        b = b.child(tide_icon(ic, if touch { 14.0 } else { 13.0 }, move || {
            [P::ink3(), P::accent()][active() as usize]
        }));
    }
    let txt_el = tm(label, if touch { 13.0 } else { 12.0 }, P::ink2())
        .text_color(move || [P::ink2(), P::accent()][active() as usize])
        .truncate();
    b = b.child(view().max_w(px(140.0)).min_w(px(0.0)).child(txt_el));
    if let Some(c) = count {
        let cnt = tc(c.to_string(), 11.0, P::ink3())
            .text_color(move || [P::ink3(), P::accent()][active() as usize])
            .tabular_nums();
        b = b.child(cnt);
    }
    if let Some(tr_ic) = trailing {
        b = b.child(tide_icon(tr_ic, 12.0, move || {
            [P::ink3(), P::accent()][active() as usize]
        }));
    }
    b
}

fn render_view_mode_toggle(store: ClientStore, touch: bool) -> View {
    let bw = if touch { 44.0 } else { 26.0 };
    let bh = if touch { 44.0 } else { 24.0 };
    let isz = if touch { 16.0 } else { 14.0 };
    let mk = |id: &str, ic: I, tip_k: &'static str, mode: FilesViewMode| {
        let act = move || store.files_view_mode.get() == mode;
        let b = ui_pressable(id, move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.files_view_mode.set(mode);
        })
        .w(px(bw))
        .h(px(bh))
        .rounded(px(R::XS))
        .border_1()
        .bg(move || [P::transparent(), P::surface()][act() as usize])
        .border_color(move || [P::transparent(), P::line()][act() as usize])
        .hover(move |s| s.bg(move || [P::paper2(), P::surface()][act() as usize]))
        .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(tip_k))))
        .child(tide_icon(ic, isz, move || {
            [P::ink3(), P::ink()][act() as usize]
        }));
        center_v(b)
    };
    ui_row(0.0)
        .flex_shrink_0()
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(mk(
            "files-view-list",
            I::ListBulleted,
            "filesViewList",
            FilesViewMode::List,
        ))
        .child(mk(
            "files-view-grid",
            I::LayoutGrid,
            "filesViewGrid",
            FilesViewMode::Grid,
        ))
}

fn render_files_header(
    store: ClientStore,
    view_data: Memo<Arc<FilesViewData>>,
    compact: bool,
    touch: bool,
) -> View {
    let close_files_mobile = move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        store.pop_mobile_screen(move || store.rail_view.set(RV::Home));
    };
    let btn_sz = if touch { 44.0 } else { 28.0 };
    let btn_rad = if touch { R::MD } else { R::SM };

    let leading = if compact {
        center_v(with_icon_btn_feedback_store(
            ui_pressable("rail-mobile-back", close_files_mobile)
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
            store,
        ))
        .child(tide_icon(I::ArrowLeft, 20.0, P::ink2()))
    } else {
        ui_row(6.0)
            .flex_shrink_0()
            .child(crate::workspace_chrome::render_sidebar_toggle_btn(store))
            .child(tide_icon(I::Folder, 16.0, P::ink2()))
    };

    let title_el = tb(
        move || SharedString::from(store.tr("filesTitle")),
        if compact { 16.0 } else { 15.0 },
        P::ink(),
    )
    .line_height(px(if compact { 20.0 } else { 19.0 }))
    .truncate();

    let count_lbl = move || {
        let d = view_data.get();
        if has_active_filters(store) {
            SharedString::from(format!("{} / {}", d.visible.len(), d.total_items))
        } else {
            SharedString::from(d.total_items.to_string())
        }
    };
    let count_pill = center_v(
        view()
            .test_id("files-count-pill")
            .flex_shrink_0()
            .h(px(20.0))
            .px(px(7.0))
            .rounded(px(R::FULL))
            .bg(P::subtle()),
    )
    .child(tc(count_lbl, T::MICRO, P::ink3()).tabular_nums());

    let bytes_extra = when(
        move || !compact && !view_data.with(|d| d.visible.is_empty()),
        move || {
            let lbl =
                move || SharedString::from(att::format_file_size(view_data.get().total_bytes));
            tc(lbl, 11.0, P::ink3()).flex_shrink_0().tabular_nums()
        },
    );

    let title_group = ui_row(7.0)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(view().min_w(px(0.0)).flex_shrink(1.0).child(title_el))
        .child(count_pill)
        .child(bytes_extra);
    let left = ui_row(if compact { 2.0 } else { 8.0 })
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(leading)
        .child(title_group);

    let mode_toggle = when(
        move || view_data.with(|d| d.total_items > 0),
        move || render_view_mode_toggle(store, touch),
    );

    let refresh_btn = when(
        move || !compact,
        move || {
            center_v(
                ui_pressable("files-refresh-button", move || {
                    if store.files_loading.get_untracked() {
                        return;
                    }
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    let ch = store.files_channel_filter.get_untracked();
                    let mine = store.files_only_mine.get_untracked();
                    live_api::fetch_workspace_files(store, ch, mine, false);
                })
                .flex_shrink_0()
                .w(px(btn_sz))
                .h(px(btn_sz))
                .rounded(px(btn_rad))
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.75))
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(store.tr("filesRefreshTooltip"))
                })),
            )
            .child(tide_icon(
                I::RefreshCw,
                if touch { 18.0 } else { 15.5 },
                move || {
                    if store.files_loading.get() {
                        P::accent()
                    } else {
                        P::ink3()
                    }
                },
            ))
        },
    );

    let right = ui_row(if compact { 4.0 } else { 6.0 })
        .flex_shrink_0()
        .child(mode_toggle)
        .child(refresh_btn);

    let hdr = ui_row(if compact { 4.0 } else { 8.0 })
        .test_id("files-pane-header")
        .flex_shrink_0()
        .w_full()
        .justify_between()
        .overflow_hidden()
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .child(left)
        .child(right);
    if compact {
        hdr.h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
            .pt(move || px(store.viewport_chrome_memo.get().safe_top))
            .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
    } else {
        hdr.h(px(52.0)).px(px(20.0)).window_drag(true)
    }
}

fn desktop_channel_menu_overlay(
    store: ClientStore,
    anchor: &ElementRef,
    channels: Vec<FileChannelOption>,
    open: Signal<bool>,
) -> Overlay {
    let active_cid = store.files_channel_filter.get_untracked();
    let mut col = ui_col(2.0).w_full();

    let mk_row = |id: &str, ic: I, label: String, selected: bool, target: Option<Uuid>| {
        ui_pressable(id, move || {
            open.set(false);
            let mine = store.files_only_mine.get_untracked();
            apply_scope_filter(store, target, mine);
        })
        .w_full()
        .min_h(px(34.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(R::XS))
        .bg(if selected {
            P::accent_soft()
        } else {
            P::transparent()
        })
        .hover(|s| s.bg(P::subtle()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(tide_icon(
                    ic,
                    14.0,
                    if selected { P::accent() } else { P::ink3() },
                ))
                .child(
                    tm(label, 13.0, if selected { P::accent() } else { P::ink() })
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                ),
        )
        .child(when(
            move || selected,
            move || tide_icon(I::Check, 13.5, P::accent()),
        ))
    };

    col = col.child(mk_row(
        "files-channel-opt-all",
        I::Sliders,
        store.tr("threadsAllChannels"),
        active_cid.is_none(),
        None,
    ));
    let (reg_chs, dm_chs): (Vec<FileChannelOption>, Vec<FileChannelOption>) =
        channels.into_iter().partition(|c| !c.is_direct);
    let mk_sec_hdr = |id: &str, title: String| {
        ui_col(0.0)
            .w_full()
            .child(view().w_full().px(px(6.0)).pt(px(3.0)).child(ui_divider()))
            .child(
                view()
                    .test_id(id)
                    .w_full()
                    .px(px(10.0))
                    .pt(px(6.0))
                    .pb(px(2.0))
                    .child(tsb(title, 11.0, P::ink3()).line_height(px(15.0))),
            )
    };
    if !reg_chs.is_empty() {
        col = col.child(mk_sec_hdr(
            "files-channel-sec-channels",
            store.tr("sectionChannels"),
        ));
        for ch in reg_chs {
            let sel = active_cid == Some(ch.id);
            let ic = file_channel_icon(false, ch.is_private);
            let clean = strip_leading_hash(&ch.label).to_string();
            col = col.child(mk_row(
                &format!("files-channel-opt-{}", ch.id),
                ic,
                clean,
                sel,
                Some(ch.id),
            ));
        }
    }
    if !dm_chs.is_empty() {
        col = col.child(mk_sec_hdr(
            "files-channel-sec-dms",
            store.tr("directMessages"),
        ));
        for ch in dm_chs {
            let sel = active_cid == Some(ch.id);
            let ic = file_channel_icon(true, false);
            let clean = strip_leading_hash(&ch.label).to_string();
            col = col.child(mk_row(
                &format!("files-channel-opt-{}", ch.id),
                ic,
                clean,
                sel,
                Some(ch.id),
            ));
        }
    }

    let menu = enter_popover(
        view()
            .test_id("files-channel-popover")
            .w(px(220.0))
            .max_h(px(300.0))
            .p(px(5.0))
            .rounded(px(R::MD))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(
                scroll()
                    .w_full()
                    .max_h(px(290.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(col),
            ),
        store.viewport.get_untracked().reduce_motion,
    );

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(4.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| open.set(false))
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            open.set(false);
        })
        .child(menu)
}

fn desktop_sort_menu_overlay(
    store: ClientStore,
    anchor: &ElementRef,
    open: Signal<bool>,
) -> Overlay {
    let active_sort = store.files_sort.get_untracked();
    let all_orders = [
        (FilesSortOrder::Newest, "newest"),
        (FilesSortOrder::Oldest, "oldest"),
        (FilesSortOrder::Largest, "largest"),
        (FilesSortOrder::NameAsc, "name"),
    ];
    let mut col = ui_col(2.0).w_full();
    for (order, slug) in all_orders {
        let sel = active_sort == order;
        let lbl = store.tr(sort_order_i18n_key(order));
        col = col.child(
            ui_pressable(&format!("files-sort-opt-{slug}"), move || {
                open.set(false);
                store.files_sort.set(order);
            })
            .w_full()
            .min_h(px(34.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(R::XS))
            .bg(if sel {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                ui_row(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(tide_icon(
                        I::ArrowUpDown,
                        13.5,
                        if sel { P::accent() } else { P::ink3() },
                    ))
                    .child(
                        tm(lbl, 13.0, if sel { P::accent() } else { P::ink() })
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    ),
            )
            .child(when(
                move || sel,
                move || tide_icon(I::Check, 13.5, P::accent()),
            )),
        );
    }
    let menu = enter_popover(
        view()
            .test_id("files-sort-popover")
            .w(px(184.0))
            .p(px(5.0))
            .rounded(px(R::MD))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(col),
        store.viewport.get_untracked().reduce_motion,
    );

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(4.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| open.set(false))
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            open.set(false);
        })
        .child(menu)
}

fn render_files_toolbar(
    store: ClientStore,
    view_data: Memo<Arc<FilesViewData>>,
    compact: bool,
    touch: bool,
) -> View {
    let hpad = if compact { 16.0 } else { 20.0 };
    let composing = signal(false);
    let ch_menu_open = signal(false);
    let ch_anchor = element_ref();
    let sort_menu_open = signal(false);
    let sort_anchor = element_ref();

    let inp_h = if touch { 44.0 } else { 32.0 };
    let inp_rad = if touch { R::MD } else { R::SM };
    let clear_sz = if touch { 44.0 } else { 28.0 };

    let search_input = input()
        .test_id("files-search-input")
        .flex_1()
        .min_w(px(0.0))
        .bg(P::transparent())
        .text_size(px(if touch { 13.0 } else { 12.0 }))
        .text_color(P::ink())
        .placeholder(store.tr("filesSearchHint"))
        .value(move || store.files_search_query.get())
        .on_composition_change(move |ev: &Composition| {
            composing.set(ev.composing);
            if !ev.composing {
                let q = store.files_search_query.get_untracked();
                if !q.trim().is_empty() {
                    live_api::search_workspace_files_remote(store, q);
                }
            }
        })
        .on_change(move |val: &str| {
            store.files_search_query.set(val.to_string());
            if !composing.get_untracked() {
                live_api::search_workspace_files_remote(store, val.to_string());
            }
        });

    let clear_btn = when(
        move || !store.files_search_query.get().is_empty(),
        move || {
            center_v(
                ui_pressable("files-search-clear", move || {
                    store.files_search_query.set(String::new());
                    store
                        .files_search_seq
                        .set(store.files_search_seq.get_untracked().wrapping_add(1));
                })
                .flex_shrink_0()
                .w(px(clear_sz))
                .h(px(clear_sz))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::paper2())),
            )
            .child(tide_icon(
                I::Close,
                if touch { 15.0 } else { 13.0 },
                P::ink3(),
            ))
        },
    );

    let mut search_box = ui_row(6.0)
        .min_h(px(inp_h))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(inp_rad))
        .bg(if compact { P::well() } else { P::subtle() })
        .border_1()
        .border_color(if compact { P::transparent() } else { P::line() })
        .child(tide_icon(
            I::Search,
            if touch { 16.0 } else { 14.0 },
            P::ink3(),
        ))
        .child(search_input)
        .child(clear_btn);
    if compact {
        search_box = search_box.w_full();
    } else {
        search_box = search_box.min_w(px(220.0)).max_w(px(300.0)).w(px(260.0));
    }

    // Channel filter pill
    let ch_pill = when(
        move || view_data.with(|d| !d.channels.is_empty()),
        move || {
            let lbl = move || {
                let Some(cid) = store.files_channel_filter.get() else {
                    return SharedString::from(store.tr("threadsAllChannels"));
                };
                let found = view_data.with(|d| {
                    d.channels
                        .iter()
                        .find(|c| c.id == cid)
                        .map(|c| strip_leading_hash(&c.label).to_string())
                });
                SharedString::from(found.unwrap_or_else(|| store.tr("filesCurrentChannelFallback")))
            };
            let ch_kind = move || -> Option<(bool, bool)> {
                let cid = store.files_channel_filter.get()?;
                view_data.with(|d| {
                    d.channels
                        .iter()
                        .find(|c| c.id == cid)
                        .map(|c| (c.is_direct, c.is_private))
                })
            };
            let ch_icon = dynamic(move || {
                let act = store.files_channel_filter.get().is_some();
                let ic = ch_kind().map_or(I::Hash, |(is_dm, is_priv)| {
                    file_channel_icon(is_dm, is_priv)
                });
                tide_icon(
                    ic,
                    if touch { 14.0 } else { 13.0 },
                    if act { P::accent() } else { P::ink3() },
                )
            });
            let act = move || store.files_channel_filter.get().is_some();
            let btn = ui_pressable("files-channel-filter", move || {
                sort_menu_open.set(false);
                if touch {
                    store.overlay.set(Some(Ov::FilesChannelPickerSheet));
                } else {
                    ch_menu_open.set(!ch_menu_open.get_untracked());
                }
            })
            .element_ref(&ch_anchor)
            .flex_shrink_0()
            .min_h(px(if touch { 44.0 } else { 30.0 }))
            .px(px(if touch { 12.0 } else { 10.0 }))
            .rounded(px(if touch { R::MD } else { R::SM }))
            .border_1()
            .bg(move || [P::surface(), P::accent_soft()][act() as usize])
            .border_color(move || [P::line(), P::accent_border()][act() as usize])
            .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][act() as usize]))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(ch_icon)
            .child(
                view().max_w(px(140.0)).min_w(px(0.0)).child(
                    tm(lbl, if touch { 13.0 } else { 12.0 }, P::ink2())
                        .text_color(move || [P::ink2(), P::accent()][act() as usize])
                        .truncate(),
                ),
            )
            .child(tide_icon(I::ChevronDown, 12.0, move || {
                [P::ink3(), P::accent()][act() as usize]
            }));

            let pop = when(
                move || !touch && ch_menu_open.get(),
                move || {
                    desktop_channel_menu_overlay(
                        store,
                        &ch_anchor,
                        view_data.get_untracked().channels.clone(),
                        ch_menu_open,
                    )
                },
            );
            view().child(btn).child(pop)
        },
    );

    // Uploaded by me toggle pill
    let mine_pill = when(
        move || store.effective_current_user_id().is_some(),
        move || {
            filter_chip_btn(
                "files-mine-filter",
                Some(I::User),
                move || SharedString::from(store.tr("filesUploadedByMe")),
                None,
                None,
                move || store.files_only_mine.get(),
                touch,
                move || {
                    let next = !store.files_only_mine.get_untracked();
                    let cid = store.files_channel_filter.get_untracked();
                    apply_scope_filter(store, cid, next);
                },
            )
        },
    );

    // Sort menu pill
    let sort_pill = {
        let act = move || store.files_sort.get() != FilesSortOrder::Newest;
        let btn = filter_chip_btn(
            "files-sort-menu",
            Some(I::ArrowUpDown),
            move || SharedString::from(store.tr(sort_order_i18n_key(store.files_sort.get()))),
            None,
            Some(I::ChevronDown),
            act,
            touch,
            move || {
                ch_menu_open.set(false);
                if touch {
                    store.overlay.set(Some(Ov::FilesSortPickerSheet));
                } else {
                    sort_menu_open.set(!sort_menu_open.get_untracked());
                }
            },
        )
        .element_ref(&sort_anchor);
        let pop = when(
            move || !touch && sort_menu_open.get(),
            move || desktop_sort_menu_overlay(store, &sort_anchor, sort_menu_open),
        );
        view().child(btn).child(pop)
    };

    // Reset filters ghost button
    let reset_btn = when(
        move || has_active_filters(store),
        move || {
            ui_pressable("files-reset-filters", move || reset_files_filters(store))
                .flex_shrink_0()
                .min_h(px(if touch { 44.0 } else { 30.0 }))
                .px(px(10.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::accent_soft()))
                .items_center()
                .justify_center()
                .child(tm(
                    move || SharedString::from(store.tr("filesResetShort")),
                    if touch { 13.0 } else { 12.0 },
                    P::accent(),
                ))
        },
    );

    let top_row = if compact {
        let filters_wrap = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .child(ch_pill)
            .child(mine_pill)
            .child(sort_pill)
            .child(reset_btn);
        ui_col(8.0).w_full().child(search_box).child(filters_wrap)
    } else {
        ui_row(8.0)
            .w_full()
            .flex_wrap()
            .child(search_box)
            .child(ch_pill)
            .child(mine_pill)
            .child(sort_pill)
            .child(reset_btn)
    };

    // Horizontal semantic category chip strip
    let cat_strip = dynamic(move || {
        let data = view_data.get();
        let active_cat = store.files_category.get();
        if data.category_counts.is_empty() && active_cat == WorkspaceFileCategory::All {
            return view();
        }
        let mut row = ui_row(6.0).py(px(1.0));
        row = row.child(filter_chip_btn(
            "files-cat-all",
            None,
            store.tr(WorkspaceFileCategory::All.i18n_key()),
            Some(data.base_category_count),
            None,
            move || store.files_category.get() == WorkspaceFileCategory::All,
            touch,
            move || store.files_category.set(WorkspaceFileCategory::All),
        ));
        for cat in WorkspaceFileCategory::ALL_VARIANTS {
            if cat == WorkspaceFileCategory::All {
                continue;
            }
            let cnt = data.category_counts.get(&cat).copied().unwrap_or(0);
            if cnt == 0 && active_cat != cat {
                continue;
            }
            let chip_id = format!("files-cat-{}", cat.key_suffix());
            row = row.child(filter_chip_btn(
                &chip_id,
                None,
                store.tr(cat.i18n_key()),
                Some(cnt),
                None,
                move || store.files_category.get() == cat,
                touch,
                move || store.files_category.set(cat),
            ));
        }
        view()
            .w_full()
            .pt(px(if compact { 6.0 } else { 8.0 }))
            .child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .w_full()
                    .child(row),
            )
    });

    let mut bar = ui_col(0.0)
        .test_id("files-toolbar")
        .flex_shrink_0()
        .w_full()
        .pl(move || {
            let sl = if compact {
                store.viewport_chrome_memo.get().safe_left
            } else {
                0.0
            };
            px(hpad + sl)
        })
        .pr(move || {
            let sr = if compact {
                store.viewport_chrome_memo.get().safe_right
            } else {
                0.0
            };
            px(hpad + sr)
        })
        .pt(px(if compact { 8.0 } else { 10.0 }))
        .pb(px(if compact { 6.0 } else { 10.0 }))
        .bg(if compact { P::canvas() } else { P::surface() })
        .child(top_row)
        .child(cat_strip);
    if !compact {
        bar = bar.border_b_1().border_color(P::line());
    }
    bar
}

pub(crate) fn render_file_thumbnail_square(
    store: ClientStore,
    file: &WorkspaceFileItem,
    badge: &FileBadgeStyle,
    size: f32,
) -> View {
    let fid = file.id;
    let is_raster = att::is_raster_image_attachment(&file.name, &file.mime);
    let is_video = !is_raster && att::is_video_attachment(&file.name, &file.mime);
    if is_raster || is_video {
        let req_mime = if is_video {
            att::effective_video_mime(&file.name, &file.mime).to_string()
        } else {
            file.mime.clone()
        };
        if store.is_live_connected_untracked() {
            live_api::resolve_file_media_url(store, fid, "thumbnail", &req_mime);
        }
        let m_src = computed(move || {
            let resolved = if is_video {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Thumbnail))
            } else {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Original))
                    .or_else(|| {
                        store
                            .resolved_file_urls
                            .watch((fid, MediaVariant::Thumbnail))
                    })
            };
            resolved
                .map(ImageSrc::from)
                .or_else(|| store.thumbhash_srcs.watch(fid))
        });
        let has_src = computed(move || m_src.with(Option::is_some));
        let bg = if is_video {
            P::video_poster_bg()
        } else {
            badge.bg
        };
        let fg = if is_video {
            P::lightbox_ink()
        } else {
            badge.fg
        };
        let ic = if is_video { I::Play } else { badge.icon };
        let border = if is_video { P::line() } else { badge.border };
        let play_circle_sz = (size * 0.5).clamp(16.0, 22.0);
        let play_ic_sz = (play_circle_sz * 0.5).clamp(8.5, 11.0);
        let mut tile = view()
            .relative()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .rounded(px(8.0))
            .overflow_hidden()
            .bg(bg)
            .border_1()
            .border_color(border)
            .child(dynamic(move || {
                if has_src.get() {
                    image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                        .w(px(size))
                        .h(px(size))
                        .object_fit(ResizeMode::Cover)
                        .into_element()
                } else {
                    center_v(view().w(px(size)).h(px(size)).bg(bg))
                        .child(tide_icon(ic, (size * 0.44).clamp(12.0, 17.0), fg))
                        .into_element()
                }
            }));
        if is_video {
            tile = tile.child(when(
                move || has_src.get(),
                move || {
                    center_v(
                        view()
                            .absolute()
                            .inset_0()
                            .pointer_events(PointerEvents::None),
                    )
                    .child(
                        center_v(
                            view()
                                .w(px(play_circle_sz))
                                .h(px(play_circle_sz))
                                .rounded(px(R::FULL))
                                .bg(P::media_play_circle_bg())
                                .border_1()
                                .border_color(P::media_play_circle_border())
                                .pl(px(1.0)),
                        )
                        .child(tide_icon(
                            I::Play,
                            play_ic_sz,
                            P::lightbox_ink(),
                        )),
                    )
                },
            ));
        }
        return tile;
    }

    let inner = if badge.is_code_glyph {
        tb("{ }", 11.0, badge.fg)
            .font_family(TideFontFamilies::MONO)
            .into_element()
    } else {
        tide_icon(badge.icon, 17.0, badge.fg).into_element()
    };
    center_v(
        view()
            .flex_shrink_0()
            .w(px(size))
            .h(px(size))
            .rounded(px(8.0))
            .bg(badge.bg)
            .border_1()
            .border_color(badge.border),
    )
    .child(inner)
}

fn render_grid_banner(
    store: ClientStore,
    file: &WorkspaceFileItem,
    badge: &FileBadgeStyle,
) -> View {
    let fid = file.id;
    let is_raster = att::is_raster_image_attachment(&file.name, &file.mime);
    let is_video = !is_raster && att::is_video_attachment(&file.name, &file.mime);
    if is_raster || is_video {
        let req_mime = if is_video {
            att::effective_video_mime(&file.name, &file.mime).to_string()
        } else {
            file.mime.clone()
        };
        if store.is_live_connected_untracked() {
            live_api::resolve_file_media_url(store, fid, "thumbnail", &req_mime);
        }
        let m_src = computed(move || {
            let resolved = if is_video {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Thumbnail))
            } else {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Original))
                    .or_else(|| {
                        store
                            .resolved_file_urls
                            .watch((fid, MediaVariant::Thumbnail))
                    })
            };
            resolved
                .map(ImageSrc::from)
                .or_else(|| store.thumbhash_srcs.watch(fid))
        });
        let has_src = computed(move || m_src.with(Option::is_some));
        let bg = badge.bg;
        let fg = badge.fg;
        let ic = badge.icon;
        let short_lbl = badge.short_label.clone();
        let border = badge.border;
        if is_video {
            let fmt_lbl = short_lbl.clone();
            return view()
                .relative()
                .size_full()
                .bg(P::video_poster_bg())
                .child(dynamic(move || {
                    if has_src.get() {
                        image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                            .size_full()
                            .object_fit(ResizeMode::Cover)
                            .into_element()
                    } else {
                        view()
                            .size_full()
                            .bg(P::video_poster_bg())
                            .child(
                                view()
                                    .size_full()
                                    .bg_radial()
                                    .gradient_from(P::video_poster_fallback_glow())
                                    .gradient_to(P::transparent()),
                            )
                            .into_element()
                    }
                }))
                .child(
                    view()
                        .pointer_events(PointerEvents::None)
                        .absolute()
                        .bottom(px(0.0))
                        .left(px(0.0))
                        .right(px(0.0))
                        .h(px(34.0))
                        .bg_linear_to_t()
                        .gradient_from(P::media_scrim_bottom())
                        .gradient_to(P::transparent()),
                )
                .child(
                    center_v(
                        view()
                            .absolute()
                            .inset_0()
                            .pointer_events(PointerEvents::None),
                    )
                    .child(
                        center_v(
                            view()
                                .w(px(38.0))
                                .h(px(38.0))
                                .rounded(px(R::FULL))
                                .bg(P::media_play_circle_bg())
                                .backdrop_blur(px(10.0))
                                .border_1()
                                .border_color(P::media_play_circle_border())
                                .pl(px(2.0)),
                        )
                        .child(tide_icon(I::Play, 15.0, P::lightbox_ink())),
                    ),
                )
                .child(
                    view()
                        .pointer_events(PointerEvents::None)
                        .absolute()
                        .left(px(7.0))
                        .bottom(px(7.0))
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(P::media_badge_bg())
                        .backdrop_blur(px(8.0))
                        .border_1()
                        .border_color(P::lightbox_border())
                        .child(
                            tsb(fmt_lbl, 11.0, P::lightbox_ink_soft())
                                .font_family(TideFontFamilies::MONO),
                        ),
                );
        }
        return view().size_full().child(dynamic(move || {
            if has_src.get() {
                image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                    .size_full()
                    .object_fit(ResizeMode::Cover)
                    .into_element()
            } else {
                center_v(view().size_full().bg(bg))
                    .child(
                        ui_col(6.0)
                            .items_center()
                            .child(tide_icon(ic, 26.0, fg))
                            .child(
                                view()
                                    .px(px(6.0))
                                    .py(px(2.0))
                                    .rounded(px(4.0))
                                    .bg(P::surface())
                                    .border_1()
                                    .border_color(border)
                                    .child(tsb(short_lbl.clone(), 11.0, fg)),
                            ),
                    )
                    .into_element()
            }
        }));
    }

    let glyph = if badge.is_code_glyph {
        tb("{ }", 20.0, badge.fg)
            .font_family(TideFontFamilies::MONO)
            .into_element()
    } else {
        tide_icon(badge.icon, 26.0, badge.fg).into_element()
    };
    let pill = view()
        .px(px(6.0))
        .py(px(2.0))
        .rounded(px(4.0))
        .bg(P::surface())
        .border_1()
        .border_color(badge.border)
        .child(tsb(badge.short_label.clone(), 10.0, badge.fg));
    center_v(view().size_full().bg(badge.bg))
        .child(ui_col(6.0).items_center().child(glyph).child(pill))
}

fn desktop_file_context_menu(
    store: ClientStore,
    anchor: &ElementRef,
    file: WorkspaceFileItem,
    close: impl Fn() + Copy + 'static,
) -> Overlay {
    let fid = file.id;
    let badge = att::file_badge_style(&file.name, &file.mime);
    let can_jump = can_jump_to_file(&file);
    let can_del = untracked(|| can_delete_file(store, &file));
    let referenced = is_file_referenced_by_message(&file);
    let ch_lbl = format_file_channel_label(store, &file);
    let mut sub_parts = vec![att::format_file_size(file.size_bytes)];
    if !ch_lbl.is_empty() {
        sub_parts.push(ch_lbl);
    }

    let f_prev = file.clone();
    let mut g1 = vec![
        ContextMenuRow::action(
            format!("files-ctx-preview-{fid}"),
            I::Eye,
            store.tr("filesPreviewAction"),
            move || {
                close();
                open_file_preview(store, &f_prev);
            },
        )
        .with_shortcut("Space"),
    ];
    if can_jump {
        let f_jump = file.clone();
        g1.push(ContextMenuRow::action(
            format!("files-ctx-jump-{fid}"),
            I::ArrowUpRight,
            store.tr("filesOpenInChannelAction"),
            move || {
                close();
                store.open_file_in_channel(&f_jump);
            },
        ));
    }

    let (fn_o, fm_o) = (file.name.clone(), file.mime.clone());
    let (fn_d, fm_d) = (file.name.clone(), file.mime.clone());
    let name_cp = file.name.clone();
    let allow_open_ext = if cfg!(target_arch = "wasm32") {
        live_api_ext::is_web_tab_previewable(&file.name, &file.mime)
    } else {
        live_api_ext::is_safe_system_open_file(&file.name, &file.mime)
    };
    let mut g2 = Vec::with_capacity(3);
    if allow_open_ext {
        g2.push(ContextMenuRow::action(
            format!("files-ctx-open-ext-{fid}"),
            I::ExternalLink,
            store.tr("mediaOpenWithSystemApp"),
            move || {
                close();
                live_api_ext::open_file_with_system_app(
                    store,
                    fid,
                    Some(fn_o.clone()),
                    Some(fm_o.clone()),
                );
            },
        ));
    }
    g2.push(
        ContextMenuRow::action(
            format!("files-ctx-download-{fid}"),
            I::Download,
            store.tr("downloadFile"),
            move || {
                close();
                live_api_ext::save_file_to_device(
                    store,
                    fid,
                    Some(fn_d.clone()),
                    Some(fm_d.clone()),
                );
            },
        )
        .with_shortcut("\u{2318}S"),
    );
    g2.push(ContextMenuRow::action(
        format!("files-ctx-copy-{fid}"),
        I::Copy,
        store.tr("copyFileName"),
        move || {
            close();
            copy_file_name(store, name_cp.clone());
        },
    ));

    let mut spec = ContextMenuSpec::new(format!("files-ctx-menu-{fid}"), 252.0)
        .header(ContextMenuHeader {
            thumb: Some(render_file_thumbnail_square(store, &file, &badge, 28.0).into_element()),
            icon: None,
            title: file.name.clone(),
            subtitle: Some(sub_parts.join(" \u{00B7} ")),
        })
        .group(ContextMenuGroup::unnamed(g1))
        .group(ContextMenuGroup::unnamed(g2));

    if can_del {
        let del_row = if referenced {
            ContextMenuRow::action(
                format!("files-ctx-delete-blocked-{fid}"),
                I::Trash,
                store.tr("filesDeleteBlockedHint"),
                move || {
                    close();
                    store.toast_info("filesDeleteReferencedToast");
                },
            )
            .with_muted(true)
        } else {
            let f_del = file;
            ContextMenuRow::danger(
                format!("files-ctx-delete-{fid}"),
                I::Trash,
                store.tr("filesDeleteAction"),
                move || {
                    close();
                    request_delete_file(store, &f_del);
                },
            )
            .with_shortcut("\u{232B}")
        };
        spec = spec.group(ContextMenuGroup::unnamed(vec![del_row]));
    }

    let menu = oarchat_context_menu_card(spec, store.viewport.get_untracked().reduce_motion, false);

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(Points(4.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| {
            store.mark_escape_consumed();
            close();
        })
        .child(menu)
}

fn render_file_list_row(
    store: ClientStore,
    file: WorkspaceFileItem,
    compact: bool,
    touch: bool,
    hover_gate: crate::message_stream::StreamHoverGate,
) -> View {
    let fid = file.id;
    let badge = att::file_badge_style(&file.name, &file.mime);
    let ext = att::file_extension_lower(&file.name);
    let channel_label = format_file_channel_label(store, &file);
    let unattached = channel_label.is_empty() && file.channel_id.is_none();
    let can_jump = can_jump_to_file(&file);
    let can_del = can_delete_file(store, &file);

    let hovered = signal(false);
    let menu_open = signal(false);
    let more_anchor = element_ref();
    let row_anchor = element_ref();

    let mut meta_parts = Vec::with_capacity(4);
    if !file.uploader.trim().is_empty() {
        meta_parts.push(file.uploader.clone());
    }
    if !channel_label.is_empty() {
        meta_parts.push(channel_label.clone());
    }
    meta_parts.push(att::format_file_size(file.size_bytes));
    meta_parts.push(format_relative_day(store, file.created_at, Utc::now()));
    let meta_text = meta_parts.join(" \u{00B7} ");

    let thumb = render_file_thumbnail_square(store, &file, &badge, 38.0);

    let mut title_row =
        ui_row(6.0)
            .w_full()
            .min_w(px(0.0))
            .child(view().min_w(px(0.0)).flex_shrink(1.0).child(
                att::extension_preserving_filename(&file.name, if compact { 14.0 } else { 13.0 }),
            ));
    if !ext.is_empty() {
        title_row = title_row.child(
            view()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(R::XS))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tsb(badge.short_label.clone(), 9.5, P::ink3())),
        );
    }
    if unattached {
        title_row = title_row.child(
            view()
                .test_id(&format!("files-unattached-{fid}"))
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.0))
                .rounded(px(R::XS))
                .bg(P::paper2())
                .child(tc(store.tr("filesUnattachedBadge"), 11.0, P::ink3())),
        );
    }

    let info_col = ui_col(3.0)
        .flex_1()
        .min_w(px(0.0))
        .child(title_row)
        .child(tc(meta_text, 11.0, P::ink3()).truncate().tabular_nums());

    let f_tap = file.clone();
    let main_tap_base = ui_pressable(&format!("files-row-{fid}"), move || {
        open_file_preview(store, &f_tap);
    });
    let main_tap = if touch {
        with_row_press_feedback_touch(
            main_tap_base
                .w_full()
                .pl(px(if compact { 14.0 } else { 6.0 }))
                .pr(px(102.0))
                .py(px(if compact { 11.0 } else { 10.0 })),
            true,
        )
    } else {
        main_tap_base.flex_1().min_w(px(0.0))
    }
    .flex_row()
    .items_center()
    .gap(px(11.0))
    .child(thumb)
    .child(info_col);

    let act_sz = if touch { 44.0 } else { 30.0 };
    let ic_sz = if touch { 17.0 } else { 15.0 };

    let mk_act = move |id: String, ic: I, tip_k: &'static str, cb: Box<dyn Fn()>| {
        center_v(
            with_icon_btn_feedback(
                ui_pressable(&id, cb)
                    .flex_shrink_0()
                    .w(px(act_sz))
                    .h(px(act_sz))
                    .rounded(px(if touch { R::FULL } else { R::SM })),
                touch,
            )
            .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(tip_k)))),
        )
        .child(tide_icon(ic, ic_sz, P::ink3()))
    };

    let f_prev = file.clone();
    let f_jump = file.clone();
    let hover_actions = when(
        move || !touch && (hovered.get() || menu_open.get()),
        move || {
            let f_p = f_prev.clone();
            let mut r = ui_row(2.0).child(mk_act(
                format!("files-row-preview-{fid}"),
                I::Eye,
                "filesPreviewAction",
                Box::new(move || open_file_preview(store, &f_p)),
            ));
            if can_jump {
                let f_j = f_jump.clone();
                r = r.child(mk_act(
                    format!("files-row-jump-{fid}"),
                    I::ArrowUpRight,
                    "filesOpenInChannelAction",
                    Box::new(move || store.open_file_in_channel(&f_j)),
                ));
            }
            r
        },
    );

    let downloading = move || store.files_downloading_ids.with(|set| set.contains(&fid));
    let dl_btn = center_v(
        with_icon_btn_feedback(
            ui_pressable(&format!("files-row-download-{fid}"), move || {
                store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Light));
                live_api_ext::open_file_download(store, fid);
            })
            .flex_shrink_0()
            .w(px(act_sz))
            .h(px(act_sz))
            .rounded(px(if touch { R::FULL } else { R::SM })),
            touch,
        )
        .tooltip(oarchat_tooltip(move || {
            SharedString::from(store.tr("downloadFile"))
        })),
    )
    .child(dynamic(move || {
        if downloading() {
            tide_icon(I::RefreshCw, ic_sz, P::accent())
        } else {
            tide_icon(I::Download, ic_sz, P::ink3())
        }
    }));

    let more_visible = move || touch || hovered.get() || menu_open.get() || can_del;
    let more_btn = when(more_visible, move || {
        center_v(
            with_icon_btn_feedback(
                ui_pressable(&format!("files-row-more-{fid}"), move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    if touch {
                        store.overlay.set(Some(Ov::FileActionSheet(fid)));
                    } else {
                        menu_open.set(!menu_open.get_untracked());
                    }
                })
                .element_ref(&more_anchor)
                .flex_shrink_0()
                .w(px(act_sz))
                .h(px(act_sz))
                .rounded(px(if touch { R::FULL } else { R::SM })),
                touch,
            )
            .tooltip(oarchat_tooltip(move || {
                SharedString::from(store.tr("settingsMembersMoreActions"))
            })),
        )
        .child(tide_icon(I::MoreHoriz, ic_sz, P::ink3()))
    });

    let actions = ui_row(2.0)
        .flex_shrink_0()
        .child(hover_actions)
        .child(dl_btn)
        .child(more_btn);

    let f_ctx = file.clone();
    let ctx_ov = when(
        move || !touch && menu_open.get(),
        move || {
            desktop_file_context_menu(store, &more_anchor, f_ctx.clone(), move || {
                menu_open.set(false);
                hovered.set(false);
            })
        },
    );

    let mut row = if touch {
        let acts_wrap = view()
            .absolute()
            .top(px(0.0))
            .bottom(px(0.0))
            .right(px(6.0))
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::BoxNone)
            .child(actions);
        view()
            .element_ref(&row_anchor)
            .relative()
            .w_full()
            .child(main_tap)
            .child(acts_wrap)
            .child(ctx_ov)
    } else {
        #[allow(unused_mut)]
        let mut r = ui_row(8.0)
            .element_ref(&row_anchor)
            .w_full()
            .px(px(if compact { 14.0 } else { 6.0 }))
            .py(px(if compact { 11.0 } else { 10.0 }))
            .bg(move || {
                if hovered.get() || menu_open.get() {
                    P::subtle()
                } else {
                    P::transparent()
                }
            })
            .on_mouse_enter(move |_: &MouseEvent| {
                hover_gate.enter_item(fid, hovered);
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if !menu_open.get_untracked() {
                    hover_gate.leave_item(fid, hovered);
                }
            })
            .child(main_tap)
            .child(actions)
            .child(ctx_ov);
        #[cfg(target_arch = "wasm32")]
        {
            r = r.pointer_events(move || {
                if hover_gate.suppress_pointer_active() && !menu_open.get() {
                    PointerEvents::None
                } else {
                    PointerEvents::Auto
                }
            });
        }
        r
    };

    if !touch {
        row = row.on_context_menu(move |_: &ContextMenuEvent| {
            menu_open.set(true);
        });
    } else {
        row = row
            .on_long_press(move |_: &()| {
                store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                store.overlay.set(Some(Ov::FileActionSheet(fid)));
            })
            .on_context_menu(move |_: &ContextMenuEvent| {
                store.overlay.set(Some(Ov::FileActionSheet(fid)));
            });
    }
    row
}

fn render_grid_overlay_btn(
    id: String,
    icon: I,
    tip_k: &'static str,
    store: ClientStore,
    touch: bool,
    cb: impl Fn() + 'static,
) -> View {
    let sz = if touch { 44.0 } else { 28.0 };
    let isz = if touch { 16.0 } else { 14.0 };
    center_v(
        ui_pressable(&id, cb)
            .w(px(sz))
            .h(px(sz))
            .rounded(px(if touch { 8.0 } else { 7.0 }))
            .bg(P::lightbox_scrim())
            .hover(|s| s.opacity(0.90))
            .active(|s| s.opacity(0.76))
            .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(tip_k)))),
    )
    .child(tide_icon(icon, isz, P::on_brand()))
}

fn render_file_grid_card(
    store: ClientStore,
    file: WorkspaceFileItem,
    touch: bool,
    hover_gate: crate::message_stream::StreamHoverGate,
) -> View {
    let fid = file.id;
    let badge = att::file_badge_style(&file.name, &file.mime);
    let channel_label = format_file_channel_label(store, &file);
    let can_jump = can_jump_to_file(&file);

    let hovered = signal(false);
    let menu_open = signal(false);
    let card_anchor = element_ref();

    let banner = render_grid_banner(store, &file, &badge);
    let f_jump = file.clone();
    let downloading = move || store.files_downloading_ids.with(|s| s.contains(&fid));

    let overlay_actions = when(
        move || touch || hovered.get() || menu_open.get() || downloading(),
        move || {
            let mut r = ui_row(4.0).absolute().top(px(6.0)).right(px(6.0));
            if !touch && can_jump {
                let fj = f_jump.clone();
                r = r.child(render_grid_overlay_btn(
                    format!("files-grid-jump-{fid}"),
                    I::ArrowUpRight,
                    "filesOpenInChannelAction",
                    store,
                    false,
                    move || store.open_file_in_channel(&fj),
                ));
            }
            if !touch || downloading() {
                r = r.child(render_grid_overlay_btn(
                    format!("files-grid-download-{fid}"),
                    if downloading() {
                        I::RefreshCw
                    } else {
                        I::Download
                    },
                    "downloadFile",
                    store,
                    touch,
                    move || live_api_ext::open_file_download(store, fid),
                ));
            }
            if touch {
                r = r.child(render_grid_overlay_btn(
                    format!("files-grid-more-{fid}"),
                    I::MoreHoriz,
                    "settingsMembersMoreActions",
                    store,
                    true,
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.overlay.set(Some(Ov::FileActionSheet(fid)));
                    },
                ));
            }
            r
        },
    );

    let f_tap_stage = file.clone();
    let f_tap_footer = file.clone();
    let preview_stage = view()
        .relative()
        .flex_1()
        .w_full()
        .min_h(px(0.0))
        .overflow_hidden()
        .child(
            ui_pressable(&format!("files-grid-card-{fid}"), move || {
                open_file_preview(store, &f_tap_stage);
            })
            .size_full()
            .child(banner),
        )
        .child(overlay_actions);

    let mut sub1_parts = Vec::with_capacity(2);
    if !file.uploader.trim().is_empty() {
        sub1_parts.push(file.uploader.clone());
    }
    if !channel_label.is_empty() {
        sub1_parts.push(channel_label.clone());
    }
    let sub1 = sub1_parts.join(" \u{00B7} ");
    let sub2 = format!(
        "{} \u{00B7} {}",
        att::format_file_size(file.size_bytes),
        format_relative_day(store, file.created_at, Utc::now())
    );

    let footer = ui_pressable("", move || open_file_preview(store, &f_tap_footer))
        .w_full()
        .px(px(10.0))
        .pt(px(8.0))
        .pb(px(9.0))
        .border_t_1()
        .border_color(P::line())
        .flex_col()
        .gap(px(2.5))
        .child(att::extension_preserving_filename(&file.name, 12.5))
        .child(tc(sub1, 11.0, P::ink3()).truncate())
        .child(tc(sub2, 11.0, P::ink3()).truncate().tabular_nums());

    let f_ctx = file.clone();
    let ctx_ov = when(
        move || !touch && menu_open.get(),
        move || {
            desktop_file_context_menu(store, &card_anchor, f_ctx.clone(), move || {
                menu_open.set(false);
                hovered.set(false);
            })
        },
    );

    let mut card = view()
        .element_ref(&card_anchor)
        .flex_1()
        .min_w(px(0.0))
        .h(px(if touch { 216.0 } else { 202.0 }))
        .rounded(px(R::LG))
        .border_1()
        .bg(move || {
            if !touch && (hovered.get() || menu_open.get()) {
                P::subtle()
            } else {
                P::surface()
            }
        })
        .border_color(move || {
            if !touch && (hovered.get() || menu_open.get()) {
                P::line_strong()
            } else {
                P::line()
            }
        })
        .overflow_hidden()
        .flex_col()
        .on_mouse_enter(move |_: &MouseEvent| {
            if !touch {
                hover_gate.enter_item(fid, hovered);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if !menu_open.get_untracked() {
                hover_gate.leave_item(fid, hovered);
            }
        })
        .child(preview_stage)
        .child(footer)
        .child(ctx_ov);

    #[cfg(target_arch = "wasm32")]
    if !touch {
        card = card.pointer_events(move || {
            if hover_gate.suppress_pointer_active() && !menu_open.get() {
                PointerEvents::None
            } else {
                PointerEvents::Auto
            }
        });
    }

    if !touch {
        card = card.on_context_menu(move |_: &ContextMenuEvent| menu_open.set(true));
    } else {
        card = card
            .on_long_press(move |_: &()| {
                store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                store.overlay.set(Some(Ov::FileActionSheet(fid)));
            })
            .on_context_menu(move |_: &ContextMenuEvent| {
                store.overlay.set(Some(Ov::FileActionSheet(fid)));
            });
    }
    card
}

fn render_files_skeleton(grid: bool, compact: bool, hpad: f32) -> View {
    if grid {
        let cols = if compact { 1usize } else { 3usize };
        let mut col = ui_col(12.0)
            .test_id("files-loading-skeleton")
            .w_full()
            .p(px(hpad));
        for _ in 0..2 {
            let mut r = ui_row(12.0).w_full();
            for _ in 0..cols {
                r = r.child(
                    view()
                        .flex_1()
                        .h(px(202.0))
                        .rounded(px(R::LG))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .overflow_hidden()
                        .flex_col()
                        .child(view().flex_1().w_full().bg(P::subtle()))
                        .child(
                            ui_col(6.0)
                                .p(px(10.0))
                                .child(
                                    view()
                                        .w(px(120.0))
                                        .h(px(11.0))
                                        .rounded(px(4.0))
                                        .bg(P::well()),
                                )
                                .child(
                                    view()
                                        .w(px(84.0))
                                        .h(px(9.0))
                                        .rounded(px(4.0))
                                        .bg(P::subtle()),
                                ),
                        ),
                );
            }
            col = col.child(r);
        }
        return skeleton_pulse(col, false);
    }

    let mut rows = ui_col(0.0).w_full();
    for i in 0..6 {
        if i > 0 {
            rows = rows.child(if compact {
                view()
                    .w_full()
                    .pl(px(62.0))
                    .pr(px(14.0))
                    .child(ui_divider())
            } else {
                ui_divider()
            });
        }
        rows = rows.child(
            ui_row(11.0)
                .w_full()
                .px(px(if compact { 14.0 } else { 6.0 }))
                .py(px(11.0))
                .child(
                    view()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded(px(8.0))
                        .bg(P::well()),
                )
                .child(
                    ui_col(6.0)
                        .flex_1()
                        .child(
                            view()
                                .w(px(160.0))
                                .h(px(12.0))
                                .rounded(px(4.0))
                                .bg(P::well()),
                        )
                        .child(
                            view()
                                .w(px(110.0))
                                .h(px(10.0))
                                .rounded(px(4.0))
                                .bg(P::subtle()),
                        ),
                )
                .child(
                    view()
                        .w(px(26.0))
                        .h(px(26.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle()),
                ),
        );
    }

    let sk = if compact {
        view()
            .test_id("files-loading-skeleton")
            .w_full()
            .px(px(hpad))
            .pt(px(6.0))
            .child(
                view()
                    .w_full()
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(rows),
            )
    } else {
        view()
            .test_id("files-loading-skeleton")
            .w_full()
            .px(px(hpad))
            .pt(px(8.0))
            .child(rows)
    };
    skeleton_pulse(sk, false)
}

type EmptyAction = (&'static str, &'static str, Box<dyn Fn()>);

fn render_files_empty_state(
    store: ClientStore,
    id: &str,
    icon: I,
    title_key: &'static str,
    hint_key: &'static str,
    action: Option<EmptyAction>,
    touch: bool,
) -> View {
    let icon_card = center_v(
        view()
            .w(px(48.0))
            .h(px(48.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(icon, 20.0, P::ink3()));

    let mut col = ui_col(0.0)
        .max_w(px(300.0))
        .items_center()
        .child(icon_card)
        .child(
            view().pt(px(12.0)).child(
                tsb(store.tr(title_key), 14.0, P::ink2())
                    .text_center()
                    .line_height(px(20.0)),
            ),
        )
        .child(
            view().pt(px(4.0)).child(
                tc(store.tr(hint_key), 12.0, P::ink3())
                    .text_center()
                    .line_height(px(18.0)),
            ),
        );

    if let Some((btn_id, btn_key, cb)) = action {
        let p = store.viewport.get_untracked();
        let vp = ViewportProfile {
            is_touch: touch,
            ..p
        };
        col = col.child(view().pt(px(14.0)).child(oarchat_button(
            btn_id,
            store.t(btn_key),
            BVar::Secondary,
            vp,
            cb,
        )));
    }

    center_v(
        view()
            .test_id(id)
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(40.0)),
    )
    .child(col)
}

fn render_load_more_footer(store: ClientStore, touch: bool) -> View {
    view().w_full().child(when(
        move || store.files_has_more.get(),
        move || {
            center_v(view().w_full().py(px(12.0))).child(dynamic(move || {
                let p = store.viewport.get_untracked();
                let vp = ViewportProfile {
                    is_touch: touch,
                    ..p
                };
                let loading_more = store.files_loading_more.get();
                let lbl = if loading_more {
                    store.t("nshLoading")
                } else {
                    store.t("auditLoadMore")
                };
                oarchat_action_button(
                    "files-load-more-btn",
                    None,
                    lbl,
                    BVar::Secondary,
                    vp,
                    !loading_more,
                    false,
                    false,
                    move || {
                        if !store.files_loading_more.get_untracked() {
                            live_api::load_more_workspace_files(store);
                        }
                    },
                )
            }))
        },
    ))
}

/// Unified Desktop & Mobile Files Center (`RailView::Files`).
pub fn files_pane_view(store: ClientStore) -> View {
    let view_data = computed(move || Arc::new(compute_files_view_data(store)));
    let shell_mode = computed(move || {
        let vf = store.viewport_flags_memo.get();
        let loc = store.locale.get();
        (vf.is_compact_shell, vf.is_touch_or_compact, loc)
    });

    let shell = dynamic(move || {
        let (compact, touch, _loc) = shell_mode.get();
        let hpad = if compact { 16.0 } else { 20.0 };
        let grid_cols_memo = computed(move || {
            let w = store.viewport.get().width;
            let avail = if compact {
                (w - hpad * 2.0).max(200.0)
            } else {
                (w - 320.0 - hpad * 2.0).max(240.0)
            };
            if w <= 340.0 {
                1usize
            } else {
                ((avail / 244.0).ceil() as usize).clamp(1, 5)
            }
        });

        let retry_fetch = move || {
            if store.files_loading.get_untracked() {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let ch = store.files_channel_filter.get_untracked();
            let mine = store.files_only_mine.get_untracked();
            live_api::fetch_workspace_files(store, ch, mine, false);
        };

        let inline_error_banner = when(
            move || {
                store.files_load_error.with(Option::is_some)
                    && view_data.with(|d| d.total_items > 0)
            },
            move || {
                let p = store.viewport.get_untracked();
                let vp = ViewportProfile {
                    is_touch: touch,
                    ..p
                };
                view().w_full().px(px(hpad)).pt(px(8.0)).child(
                    ui_row(10.0)
                        .test_id("files-inline-error")
                        .w_full()
                        .flex_wrap()
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded(px(R::MD))
                        .bg(P::red_soft())
                        .border_1()
                        .border_color(P::danger_border())
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(140.0))
                                .child(view().flex_shrink_0().child(tide_icon(
                                    I::AlertCircle,
                                    15.0,
                                    P::red_text(),
                                )))
                                .child(
                                    tc(
                                        move || {
                                            store
                                                .files_load_error
                                                .get()
                                                .filter(|s| !s.trim().is_empty())
                                                .unwrap_or_else(|| store.tr("errFilesLoadFailed"))
                                        },
                                        12.0,
                                        P::red_text(),
                                    )
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .line_height(px(18.0)),
                                ),
                        )
                        .child(oarchat_action_button(
                            "files-error-retry-btn",
                            Some(I::RefreshCw),
                            store.t("settingsBillingRetry"),
                            BVar::Secondary,
                            vp,
                            true,
                            false,
                            false,
                            retry_fetch,
                        )),
                )
            },
        );

        let content_area = dynamic(move || {
            let data = view_data.get();
            let loading = store.files_loading.get();
            let load_err = store.files_load_error.get();
            let view_mode = store.files_view_mode.get();
            let filtered = has_active_filters(store);

            if loading && data.total_items == 0 {
                scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(render_files_skeleton(
                        view_mode == FilesViewMode::Grid,
                        compact,
                        hpad,
                    ))
                    .into_element()
            } else if data.total_items == 0
                && let Some(ref err_msg) = load_err
            {
                let p = store.viewport.get_untracked();
                let vp = ViewportProfile {
                    is_touch: touch,
                    ..p
                };
                let title_str = store.tr("errFilesLoadFailed");
                let detail_str = if !err_msg.trim().is_empty() && err_msg.trim() != title_str {
                    err_msg.clone()
                } else {
                    store.tr("errNetwork")
                };
                let icon_card = center_v(
                    view()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded(px(R::LG))
                        .bg(P::red_soft())
                        .border_1()
                        .border_color(P::danger_border()),
                )
                .child(tide_icon(I::AlertCircle, 20.0, P::red_text()));
                let err_box = center_v(
                    view()
                        .test_id("files-error-state")
                        .w_full()
                        .flex_1()
                        .px(px(24.0))
                        .py(px(40.0)),
                )
                .child(
                    ui_col(0.0)
                        .max_w(px(300.0))
                        .items_center()
                        .child(icon_card)
                        .child(
                            view().pt(px(12.0)).child(
                                tsb(title_str, 14.0, P::ink2())
                                    .text_center()
                                    .line_height(px(20.0)),
                            ),
                        )
                        .child(
                            view().pt(px(4.0)).child(
                                tc(detail_str, 12.0, P::ink3())
                                    .text_center()
                                    .line_height(px(18.0)),
                            ),
                        )
                        .child(view().pt(px(14.0)).child(oarchat_action_button(
                            "files-error-retry-btn",
                            Some(I::RefreshCw),
                            store.t("settingsBillingRetry"),
                            BVar::Secondary,
                            vp,
                            true,
                            false,
                            false,
                            retry_fetch,
                        ))),
                );
                scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(err_box)
                    .into_element()
            } else if data.total_items == 0 && !filtered {
                scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(render_files_empty_state(
                        store,
                        "files-empty-all",
                        I::Folder,
                        "noFiles",
                        "filesHint",
                        None,
                        touch,
                    ))
                    .into_element()
            } else if data.visible.is_empty() {
                scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(
                        ui_col(0.0)
                            .w_full()
                            .child(render_files_empty_state(
                                store,
                                "files-empty-filtered",
                                I::Search,
                                "filesNoMatchingTitle",
                                "filesNoMatchingHint",
                                Some((
                                    "files-empty-clear-btn",
                                    "filesClearFilters",
                                    Box::new(move || reset_files_filters(store)),
                                )),
                                touch,
                            ))
                            .child(render_load_more_footer(store, touch)),
                    )
                    .into_element()
            } else if view_mode == FilesViewMode::List {
                let hover_gate = crate::message_stream::StreamHoverGate::new(
                    nsh_core::prelude::Owner::current(),
                );
                let safe_bottom = if compact {
                    store.viewport_chrome_memo.get_untracked().safe_bottom
                } else {
                    0.0
                };
                let visible_files: Arc<Vec<WorkspaceFileItem>> = Arc::new(data.visible.clone());
                let total_len = visible_files.len();
                let files_for_rows = visible_files.clone();
                let files_for_keys = visible_files;
                let lst = list(total_len + 1, move |pos: Position| {
                    let i = pos.index();
                    if i == total_len {
                        return view()
                            .w_full()
                            .px(px(hpad))
                            .pb(px(16.0 + safe_bottom))
                            .child(render_load_more_footer(store, touch));
                    }
                    let Some(file) = files_for_rows.get(i).cloned() else {
                        return view();
                    };
                    let row = render_file_list_row(store, file, compact, touch, hover_gate);
                    if compact {
                        let is_first = i == 0;
                        let is_last = i + 1 == total_len;
                        let mut card = ui_col(0.0)
                            .w_full()
                            .bg(P::surface())
                            .border_l_1()
                            .border_r_1()
                            .border_color(P::line())
                            .overflow_hidden();
                        if is_first {
                            card = card.border_t_1().rounded_t(px(R::LG));
                        } else {
                            card = card.child(
                                view()
                                    .w_full()
                                    .pl(px(62.0))
                                    .pr(px(14.0))
                                    .child(ui_divider()),
                            );
                        }
                        if is_last {
                            card = card.border_b_1().rounded_b(px(R::LG));
                        }
                        let mut cell = view().w_full().px(px(hpad)).child(card.child(row));
                        if is_first {
                            cell = cell.pt(px(6.0));
                        }
                        cell
                    } else {
                        let mut cell = ui_col(0.0).w_full().px(px(hpad));
                        if i == 0 {
                            cell = cell.pt(px(8.0));
                        } else {
                            cell = cell.child(ui_divider());
                        }
                        cell.child(row)
                    }
                })
                .test_id("files-list-view")
                .key_at(move |i| {
                    if i == total_len {
                        "files-list-footer".to_string()
                    } else {
                        files_for_keys
                            .get(i)
                            .map_or_else(|| i.to_string(), |f| f.id.to_string())
                    }
                })
                .estimated_item_size(px(if compact { 64.0 } else { 60.0 }))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                .on_scroll(move |ev: &ScrollEvent| {
                    hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .size_full();
                lst.into_element()
            } else {
                let hover_gate = crate::message_stream::StreamHoverGate::new(
                    nsh_core::prelude::Owner::current(),
                );
                let safe_bottom = if compact {
                    store.viewport_chrome_memo.get().safe_bottom
                } else {
                    0.0
                };
                let cols = grid_cols_memo.get();
                let mut grid_col = ui_col(12.0)
                    .test_id("files-grid-view")
                    .w_full()
                    .px(px(hpad))
                    .pt(px(hpad))
                    .pb(px(hpad + safe_bottom));
                for chunk in data.visible.chunks(cols) {
                    let mut row = ui_row(12.0).w_full();
                    for file in chunk {
                        row = row.child(render_file_grid_card(
                            store,
                            file.clone(),
                            touch,
                            hover_gate,
                        ));
                    }
                    for _ in chunk.len()..cols {
                        row = row.child(view().flex_1().min_w(px(0.0)));
                    }
                    grid_col = grid_col.child(row);
                }
                grid_col = grid_col.child(render_load_more_footer(store, touch));
                scroll()
                    .key("files-grid-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .on_scroll(move |ev: &ScrollEvent| {
                        hover_gate.on_scroll_offset(ev.offset.y.0);
                    })
                    .child(grid_col)
                    .into_element()
            }
        });

        view()
            .test_id("files-pane-root")
            .flex_1()
            .size_full()
            .min_w(px(0.0))
            .min_h(px(0.0))
            .pb(move || {
                if compact {
                    px(keyboard_height().0.max(0.0))
                } else {
                    px(0.0)
                }
            })
            .flex_col()
            .bg(if compact { P::canvas() } else { P::surface() })
            .child(render_files_header(store, view_data, compact, touch))
            .child(render_files_toolbar(store, view_data, compact, touch))
            .child(
                view()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .flex_col()
                    .pl(move || {
                        if compact {
                            px(store.viewport_chrome_memo.get().safe_left)
                        } else {
                            px(0.0)
                        }
                    })
                    .pr(move || {
                        if compact {
                            px(store.viewport_chrome_memo.get().safe_right)
                        } else {
                            px(0.0)
                        }
                    })
                    .child(inline_error_banner)
                    .child(view().flex_1().min_h(px(0.0)).w_full().child(content_area)),
            )
    });

    view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .child(shell)
}

fn render_sheet_shell(store: ClientStore, test_id: &str, content: View) -> View {
    let handle = center_v(view().w_full().pt(px(8.0)).pb(px(4.0))).child(
        view()
            .w(px(36.0))
            .h(px(4.0))
            .rounded(px(R::FULL))
            .bg(P::line_strong()),
    );
    let rm = store.viewport.get_untracked().reduce_motion;
    let sheet_body = view()
        .w_full()
        .flex_col()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .overflow_hidden()
        .child(content);
    let sheet = enter_modal_sheet(
        view()
            .test_id(test_id)
            .relative()
            .w_full()
            .max_w(px(520.0))
            .max_h(nsh_core::geometry::relative(0.88))
            .overflow_hidden()
            .rounded_t(px(16.0))
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .shadow_xl()
            .pb(move || {
                let sb = if keyboard_height().0 > 0.5 {
                    0.0
                } else {
                    store.viewport_chrome_memo.get().safe_bottom
                };
                px(16.0 + sb)
            })
            .flex_col()
            .on_press(|_: &()| {})
            .child(handle)
            .child(sheet_body),
        rm,
    );
    let scrim = fade_backdrop(
        view()
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .pointer_events(PointerEvents::None),
        rm,
    );

    view()
        .absolute()
        .inset_0()
        .pt(move || px(store.viewport_chrome_memo.get().safe_top.max(0.0)))
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .justify_end()
        .items_center()
        .on_press(move |_: &()| store.overlay.set(None))
        .child(scrim)
        .child(sheet)
}

fn sheet_action_row(
    id: &str,
    icon: I,
    label: String,
    danger: bool,
    muted: bool,
    selected: bool,
    on_press: impl Fn() + 'static,
) -> View {
    let (fg, icc, bg, hbg) = if danger {
        (P::red(), P::red(), P::transparent(), P::red_soft())
    } else if muted {
        (P::ink4(), P::ink4(), P::transparent(), P::transparent())
    } else if selected {
        (P::accent(), P::accent(), P::accent_soft(), P::accent_soft())
    } else {
        (P::ink(), P::ink2(), P::transparent(), P::subtle())
    };
    ui_pressable(id, on_press)
        .w_full()
        .min_h(px(48.0))
        .px(px(16.0))
        .py(px(10.0))
        .bg(bg)
        .hover(move |s| s.bg(hbg))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            ui_row(12.0)
                .flex_1()
                .min_w(px(0.0))
                .child(tide_icon(icon, 18.0, icc))
                .child(tm(label, 15.0, fg).truncate()),
        )
        .child(when(
            move || selected,
            move || tide_icon(I::Check, 16.0, P::accent()),
        ))
}

/// Mobile bottom action sheet for a workspace file (`ActiveOverlay::FileActionSheet`).
pub fn overlay_file_action_sheet(store: ClientStore, file_id: Uuid) -> View {
    let Some(file) = store
        .workspace_files
        .with_untracked(|fs| fs.iter().find(|f| f.id == file_id).cloned())
    else {
        if store.overlay.get_untracked()
            == Some(crate::state::ActiveOverlay::FileActionSheet(file_id))
        {
            store.overlay.set(None);
        }
        return view();
    };
    let vp = store.viewport.get_untracked();
    let badge = att::file_badge_style(&file.name, &file.mime);
    let can_jump = can_jump_to_file(&file);
    let can_del = untracked(|| can_delete_file(store, &file));
    let referenced = is_file_referenced_by_message(&file);
    let ch_lbl = format_file_channel_label(store, &file);
    let mut sub_parts = Vec::with_capacity(3);
    if !file.uploader.trim().is_empty() {
        sub_parts.push(file.uploader.clone());
    }
    if !ch_lbl.is_empty() {
        sub_parts.push(ch_lbl.clone());
    }
    sub_parts.push(att::format_file_size(file.size_bytes));
    let sub = sub_parts.join(" \u{00B7} ");

    let f_prev = file.clone();
    let (f_name_f, f_mime_f, f_sz_f) = (file.name.clone(), file.mime.clone(), file.size_bytes);
    let (f_name_s, f_mime_s) = (file.name.clone(), file.mime.clone());
    let (f_name_d, f_mime_d) = (file.name.clone(), file.mime.clone());
    let quick_tiles = vec![
        SheetQuickTile::new(
            "file-sheet-preview",
            I::Eye,
            store.tr("sheetQuickPreview"),
            true,
            move || {
                store.overlay.set(None);
                open_file_preview(store, &f_prev);
            },
        ),
        SheetQuickTile::new(
            "file-sheet-forward",
            I::ArrowUpRight,
            store.tr("mediaForwardShortLabel"),
            false,
            move || {
                let (_, _, _, rw, rh, rth) = store.resolve_known_file_meta(
                    file_id,
                    Some(f_name_f.as_str()),
                    Some(f_mime_f.as_str()),
                );
                let dims = store.resolved_media_dimensions.get_untracked(&file_id);
                store.overlay.set(Some(Ov::ForwardAttachment {
                    file_id,
                    name: f_name_f.clone(),
                    mime: f_mime_f.clone(),
                    size_bytes: f_sz_f,
                    width: rw.or(dims.map(|(w, _)| w)),
                    height: rh.or(dims.map(|(_, h)| h)),
                    thumbhash: rth,
                }));
            },
        ),
        SheetQuickTile::new(
            "file-sheet-share",
            I::Share,
            store.tr("mediaShareAction"),
            false,
            move || {
                store.overlay.set(None);
                live_api_ext::share_file_native(
                    store,
                    file_id,
                    Some(f_name_s.clone()),
                    Some(f_mime_s.clone()),
                );
            },
        ),
        SheetQuickTile::new(
            "file-sheet-download",
            I::Download,
            store.tr("mediaSaveShortLabel"),
            false,
            move || {
                store.overlay.set(None);
                live_api_ext::save_file_to_device(
                    store,
                    file_id,
                    Some(f_name_d.clone()),
                    Some(f_mime_d.clone()),
                );
            },
        ),
    ];

    let mut rows = Vec::with_capacity(3);
    if can_jump {
        let f_jump = file.clone();
        let mut r = SheetRow::action(
            "file-sheet-jump",
            I::Chat,
            store.tr("filesOpenInChannelAction"),
            move || store.open_file_in_channel(&f_jump),
        );
        if !ch_lbl.is_empty() {
            r = r.with_trailing(format!("{ch_lbl} \u{203A}"));
        }
        rows.push(r);
    }
    let allow_open_ext = if cfg!(target_arch = "wasm32") {
        live_api_ext::is_web_tab_previewable(&file.name, &file.mime)
    } else {
        live_api_ext::is_safe_system_open_file(&file.name, &file.mime)
    };
    if allow_open_ext {
        let (f_name_o, f_mime_o) = (file.name.clone(), file.mime.clone());
        rows.push(SheetRow::action(
            "file-sheet-open-external",
            I::ExternalLink,
            store.tr("mediaOpenWithSystemApp"),
            move || {
                store.overlay.set(None);
                live_api_ext::open_file_with_system_app(
                    store,
                    file_id,
                    Some(f_name_o.clone()),
                    Some(f_mime_o.clone()),
                );
            },
        ));
    }
    let name_cp = file.name.clone();
    rows.push(SheetRow::action(
        "file-sheet-copy-name",
        I::Copy,
        store.tr("copyFileName"),
        move || {
            store.overlay.set(None);
            copy_file_name(store, name_cp.clone());
        },
    ));

    let mut spec = BottomSheetSpec::new("file-action-sheet")
        .header(SheetHeader::with_thumb(
            render_file_thumbnail_square(store, &file, &badge, 40.0),
            file.name.clone(),
            Some(sub),
            Some("file-action-sheet-close".to_string()),
            store.tr("close"),
        ))
        .quick_tiles(quick_tiles)
        .group(rows);

    if can_del {
        let del_row = if referenced {
            SheetRow::action(
                "file-sheet-delete-blocked",
                I::Trash,
                store.tr("filesDeleteBlockedHint"),
                move || {
                    store.overlay.set(None);
                    store.toast_info("filesDeleteReferencedToast");
                },
            )
            .with_muted(true)
        } else {
            let f_del = file;
            SheetRow::danger(
                "file-sheet-delete",
                I::Trash,
                store.tr("filesDeleteAction"),
                move || request_delete_file(store, &f_del),
            )
        };
        spec = spec.group(vec![del_row]);
    }

    oarchat_bottom_sheet_overlay(
        None,
        Some("file-action-sheet-scrim"),
        spec,
        vp,
        move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        move || store.overlay.set(None),
    )
}

/// Centered destructive confirm dialog (`ActiveOverlay::ConfirmDeleteFile`).
pub fn overlay_confirm_delete_file(
    store: ClientStore,
    file_id: Uuid,
    name: String,
    p: ViewportProfile,
) -> View {
    let body = store.tr_args("filesDeleteConfirmBody", &[("name", &name)]);
    oarchat_confirm_dialog(
        "confirm-delete-file",
        store.t("filesDeleteAction"),
        &body,
        store.t("cancel"),
        store.t("delete"),
        true,
        p,
        move || store.overlay.set(None),
        move || {
            store.overlay.set(None);
            live_api::delete_workspace_file(store, file_id);
        },
    )
}

/// Mobile channel filter bottom sheet (`ActiveOverlay::FilesChannelPickerSheet`).
pub fn overlay_files_channel_picker_sheet(store: ClientStore) -> View {
    let items = store.workspace_files.get_untracked();
    let active_cid = store.files_channel_filter.get_untracked();
    let channels = untracked(|| available_file_channels(store, &items, active_cid));

    let hdr = view()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(P::line())
        .child(tsb(store.tr("filesChannelFilterTitle"), 15.0, P::ink()));

    let mut list_col = ui_col(0.0).w_full().child(sheet_action_row(
        "files-channel-sheet-all",
        I::Sliders,
        store.tr("threadsAllChannels"),
        false,
        false,
        active_cid.is_none(),
        move || {
            store.overlay.set(None);
            let mine = store.files_only_mine.get_untracked();
            apply_scope_filter(store, None, mine);
        },
    ));
    let (reg_chs, dm_chs): (Vec<FileChannelOption>, Vec<FileChannelOption>) =
        channels.into_iter().partition(|c| !c.is_direct);
    let mk_sheet_hdr = |id: &str, title: String| {
        view()
            .test_id(id)
            .w_full()
            .px(px(16.0))
            .pt(px(10.0))
            .pb(px(6.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_b_1()
            .border_color(P::line())
            .child(tsb(title, 12.0, P::ink3()).line_height(px(16.0)))
    };
    if !reg_chs.is_empty() {
        list_col = list_col.child(mk_sheet_hdr(
            "files-channel-sheet-sec-channels",
            store.tr("sectionChannels"),
        ));
        for ch in reg_chs {
            let sel = active_cid == Some(ch.id);
            let ic = file_channel_icon(false, ch.is_private);
            let clean = strip_leading_hash(&ch.label).to_string();
            let cid = ch.id;
            list_col = list_col.child(sheet_action_row(
                &format!("files-channel-sheet-{cid}"),
                ic,
                clean,
                false,
                false,
                sel,
                move || {
                    store.overlay.set(None);
                    let mine = store.files_only_mine.get_untracked();
                    apply_scope_filter(store, Some(cid), mine);
                },
            ));
        }
    }
    if !dm_chs.is_empty() {
        list_col = list_col.child(mk_sheet_hdr(
            "files-channel-sheet-sec-dms",
            store.tr("directMessages"),
        ));
        for ch in dm_chs {
            let sel = active_cid == Some(ch.id);
            let ic = file_channel_icon(true, false);
            let clean = strip_leading_hash(&ch.label).to_string();
            let cid = ch.id;
            list_col = list_col.child(sheet_action_row(
                &format!("files-channel-sheet-{cid}"),
                ic,
                clean,
                false,
                false,
                sel,
                move || {
                    store.overlay.set(None);
                    let mine = store.files_only_mine.get_untracked();
                    apply_scope_filter(store, Some(cid), mine);
                },
            ));
        }
    }

    let content = ui_col(0.0)
        .w_full()
        .flex_shrink(1.0)
        .min_h(px(0.0))
        .child(hdr.flex_shrink_0())
        .child(
            scroll()
                .w_full()
                .flex_shrink(1.0)
                .min_h(px(0.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(list_col),
        );
    render_sheet_shell(store, "files-channel-picker-sheet", content)
}

/// Mobile sort order bottom sheet (`ActiveOverlay::FilesSortPickerSheet`).
pub fn overlay_files_sort_picker_sheet(store: ClientStore) -> View {
    let active_sort = store.files_sort.get_untracked();
    let hdr = view()
        .w_full()
        .px(px(16.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(P::line())
        .child(tsb(store.tr("filesSortSheetTitle"), 15.0, P::ink()));

    let orders = [
        (FilesSortOrder::Newest, "newest"),
        (FilesSortOrder::Oldest, "oldest"),
        (FilesSortOrder::Largest, "largest"),
        (FilesSortOrder::NameAsc, "name"),
    ];
    let mut col = ui_col(0.0).w_full().child(hdr);
    for (order, slug) in orders {
        col = col.child(sheet_action_row(
            &format!("files-sort-sheet-{slug}"),
            I::ArrowUpDown,
            store.tr(sort_order_i18n_key(order)),
            false,
            false,
            active_sort == order,
            move || {
                store.overlay.set(None);
                store.files_sort.set(order);
            },
        ));
    }
    render_sheet_shell(store, "files-sort-picker-sheet", col)
}
