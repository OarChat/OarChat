//! Shared Pure Rust Pre-Send Media Review & Compression (`MediaStaging`),
//! Mobile Camera Mode Picker, and Camera Permission Dialog.
//!
//! Strictly follows Quiet Precision v5.0 (`docs/brand/DESIGN_SYSTEM.md`):
//! - Zero hardcoded hex/rgba colors (uses `TideAdaptivePalette` exclusively)
//! - Single primary CTA (`P::brand_surface()`) per modal/viewport
//! - Mobile: pure borderless obsidian stage (`P::video_stage_bg()`), crisp white OS status bar
//!   via `mobile_hub_shell`, destination-aware top bar, on-demand `···` menu (spoiler, telemetry,
//!   divider-isolated remove), dark-backed Tide Slate filmstrip selection ring, tap-to-clean view
//! - Desktop: centered Quiet Precision ceramic modal (`748px`) over backdrop preserving channel
//!   context, inset dark matte stage, segmented Standard/Original control, `←`/`→` + `⌘↵`/`Ctrl+↵`
//!   shortcuts, and a "Keep in composer" fallback
//! - All disk I/O, rotation, compression, thumbnailing, and video poster extraction off UI thread

use crate::attachments::{
    apply_spoiler_attachment_name, format_file_size, is_raster_image_attachment,
    is_video_attachment,
};
use crate::live_api_ext::{AttachmentUploadTarget, PendingUploadCandidate};
use crate::state::{
    ActiveOverlay, ClientStore, ComposerScope, MAX_ATTACHMENTS_PER_MSG, ThemePreference,
};
use nsh_core::element::input;
use nsh_core::keymap::When;
use nsh_core::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use oarchat_nshm::NativeCameraOutcome;
use oarchat_nshm::{NativeCameraMode, NativePickedMedia};
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    GALLERY_SLIDE_GAP, GallerySwipeRelease, GallerySwipeState, OarChatButtonVariant as V,
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_dialog,
    enter_modal_sheet, enter_popover, enter_surface_fade, fade_backdrop, oarchat_button,
    oarchat_dialog_dismissible, oarchat_progress_ring, oarchat_tooltip, tide_icon, ui_col,
    ui_divider, ui_pressable, ui_row, ui_txt,
};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub const STANDARD_PHOTO_MAX_DIM: u32 = 2048;
pub const STANDARD_PHOTO_JPEG_QUALITY: f32 = 0.82;
const MEANINGFUL_SAVINGS_MIN_PCT: u32 = 15;
const MEANINGFUL_SAVINGS_MIN_BYTES: u64 = 30 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedMediaSource {
    FilePath(PathBuf),
    Bytes(Arc<Vec<u8>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct StagedMediaDraft {
    pub id: Uuid,
    pub name: String,
    pub mime: String,
    pub is_video: bool,
    pub original_size_bytes: u64,
    pub estimated_std_bytes: u64,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_secs: Option<f64>,
    pub rotation_quarter_turns: u8,
    pub is_spoiler: bool,
    pub source: StagedMediaSource,
    pub preview_uri: Option<SharedString>,
}

impl StagedMediaDraft {
    pub fn display_dimensions(&self) -> Option<(u32, u32)> {
        let (w, h) = (self.width?, self.height?);
        if self.rotation_quarter_turns % 2 == 1 {
            Some((h, w))
        } else {
            Some((w, h))
        }
    }
}

/// Returns `true` when the active platform's codec can actually bake a 90° clockwise
/// rotation for `draft` on send (videos and animated GIFs are never rotated; formats
/// unsupported by the active platform's decoder are also excluded).
pub fn can_rotate_staged_media(draft: &StagedMediaDraft) -> bool {
    if draft.is_video {
        return false;
    }
    let low_mime = draft
        .mime
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let low_name = draft.name.trim().to_ascii_lowercase();
    if low_mime == "image/gif" || low_name.ends_with(".gif") {
        return false;
    }
    #[cfg(not(any(target_os = "macos", target_os = "ios", target_os = "android")))]
    {
        if matches!(
            low_mime.as_str(),
            "image/heic" | "image/heif" | "image/avif" | "image/tiff"
        ) || low_name.ends_with(".heic")
            || low_name.ends_with(".heif")
            || low_name.ends_with(".avif")
            || low_name.ends_with(".tif")
            || low_name.ends_with(".tiff")
        {
            return false;
        }
        if (low_mime == "image/bmp" || low_name.ends_with(".bmp"))
            && let StagedMediaSource::Bytes(ref b) = draft.source
            && !crate::media::is_decodable_bmp_header(b)
        {
            return false;
        }
    }
    true
}

/// Matches a `MediaStagingState` against the active composer target (`Main` matches
/// `active_channel_id`; `Thread` matches `active_thread_root_id`, allowing replies inside
/// `RailView::Threads` where `active_channel_id` stays on the last Home channel).
pub(crate) fn stashed_matches_active_scope(
    st: &MediaStagingState,
    scope: ComposerScope,
    active_ch: Uuid,
    active_thread: Option<Uuid>,
) -> bool {
    if st.scope != scope {
        return false;
    }
    match scope {
        ComposerScope::Main => st.channel_id == active_ch,
        ComposerScope::Thread => st.thread_root_id.is_some() && st.thread_root_id == active_thread,
    }
}

/// Returns the active `media_staging` session ID ONLY when it is not currently sending and
/// targets the exact same `(scope, channel_id, thread_root_id)` as `target`.
pub fn matching_append_session_id(
    store: ClientStore,
    target: AttachmentUploadTarget,
) -> Option<Uuid> {
    store.media_staging.with_untracked(|opt| {
        opt.as_ref()
            .filter(|st| {
                !st.sending
                    && st.scope == target.scope
                    && st.channel_id == target.channel_id
                    && st.thread_root_id == target.thread_root_id
            })
            .map(|st| st.session_id)
    })
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaPrepareProgress {
    pub completed: usize,
    pub total: usize,
    pub current_name: String,
    pub fraction: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaStagingState {
    pub session_id: Uuid,
    pub scope: ComposerScope,
    pub channel_id: Uuid,
    pub thread_root_id: Option<Uuid>,
    pub items: Vec<StagedMediaDraft>,
    pub active_index: usize,
    pub original_quality: bool,
    pub preparing: Option<MediaPrepareProgress>,
    pub sending: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingMediaAutoSend {
    pub scope: ComposerScope,
    pub channel_id: Uuid,
    pub thread_root_id: Option<Uuid>,
}

/// Estimates compressed standard-quality transfer size for display in the Pre-Send
/// Staging UI before encoding runs.
pub fn estimate_standard_bytes(
    original_bytes: u64,
    mime: &str,
    name: &str,
    is_video: bool,
    width: Option<u32>,
    height: Option<u32>,
) -> u64 {
    if original_bytes == 0 {
        return 0;
    }
    let low_mime = mime.trim().to_ascii_lowercase();
    let low_name = name.trim().to_ascii_lowercase();
    if !is_video && (low_mime == "image/gif" || low_name.ends_with(".gif")) {
        return original_bytes;
    }
    if is_video {
        if cfg!(target_os = "ios")
            && (original_bytes >= 8 * 1024 * 1024 || low_name.ends_with(".mov"))
        {
            let ratio = if original_bytes > 60 * 1024 * 1024 {
                0.22
            } else {
                0.35
            };
            return ((original_bytes as f64 * ratio).round() as u64)
                .max(512 * 1024)
                .min(original_bytes);
        }
        return original_bytes;
    }
    let longer = width.unwrap_or(0).max(height.unwrap_or(0));
    let is_png = low_mime == "image/png" || low_name.ends_with(".png");
    if original_bytes <= 180 * 1024 && longer <= STANDARD_PHOTO_MAX_DIM && !is_png {
        return original_bytes;
    }
    if original_bytes <= 96 * 1024 && longer <= STANDARD_PHOTO_MAX_DIM {
        return original_bytes;
    }
    let scale_factor = if longer > STANDARD_PHOTO_MAX_DIM {
        let r = STANDARD_PHOTO_MAX_DIM as f64 / longer as f64;
        (r * r).clamp(0.18, 0.72)
    } else {
        0.54
    };
    let factor = if is_png {
        (scale_factor * 0.62).clamp(0.16, 0.58)
    } else {
        (scale_factor * 0.58).clamp(0.15, 0.65)
    };
    let floor = (original_bytes / 4).clamp(16 * 1024, 48 * 1024);
    ((original_bytes as f64 * factor).round() as u64)
        .max(floor)
        .min(original_bytes)
}

pub fn format_media_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Resolves a human-friendly destination label (`(show_hash_prefix, label)`) for the staged
/// target channel/DM/thread so users always know where their media is going.
fn resolve_staging_destination(s: ClientStore, st: &MediaStagingState) -> (bool, String) {
    let ch_info = s.channels.with(|chs| {
        chs.iter()
            .find(|c| c.id == st.channel_id)
            .map(|c| (c.is_direct(), c.name.clone()))
    });
    let (is_dm, raw_name) = match ch_info {
        Some((dm, nm)) if !nm.trim().is_empty() => (dm, nm),
        _ => (false, s.tr("channel")),
    };
    if st.scope == ComposerScope::Thread {
        let dest = if is_dm {
            raw_name
        } else {
            format!("#{raw_name}")
        };
        (
            false,
            s.tr_args("mediaStagingDestinationThread", &[("dest", &dest)]),
        )
    } else {
        (!is_dm, raw_name)
    }
}

fn format_savings_pct(orig_total: u64, std_total: u64) -> Option<u32> {
    if orig_total <= std_total || orig_total == 0 {
        return None;
    }
    let saved_bytes = orig_total - std_total;
    let pct = (((saved_bytes as f64 / orig_total as f64) * 100.0).round() as u32).clamp(1, 99);
    if pct >= MEANINGFUL_SAVINGS_MIN_PCT && saved_bytes >= MEANINGFUL_SAVINGS_MIN_BYTES {
        Some(pct)
    } else {
        None
    }
}

fn cleanup_staging_paths_async(paths: Vec<PathBuf>) {
    if paths.is_empty() {
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    crate::live_api::spawn_app(async move {
        let _ = nsh_core::prelude::blocking(move || {
            for p in paths {
                oarchat_nshm::cleanup_staging_file(&p);
            }
        })
        .await;
    });
    #[cfg(target_arch = "wasm32")]
    let _ = paths;
}

fn cleanup_draft_resources(draft: &StagedMediaDraft) {
    if let Some(ref uri) = draft.preview_uri {
        crate::state::revoke_blob_url_if_needed(uri.as_str());
    }
    if let StagedMediaSource::FilePath(ref p) = draft.source {
        cleanup_staging_paths_async(vec![p.clone()]);
    }
}

pub fn dismiss_media_staging_and_cleanup(store: ClientStore) {
    let prev = store.media_staging.get_untracked();
    if let Some(ref st) = prev {
        store.cancelled_media_staging_sessions.with(|set| {
            set.insert(st.session_id);
        });
    }
    batch(|| {
        store.media_staging.set(None);
        store.media_staging_caption.set(String::new());
        if matches!(
            store.overlay.get_untracked(),
            Some(ActiveOverlay::MediaStaging)
        ) {
            store.overlay.set(None);
        }
    });
    if let Some(st) = prev {
        let mut to_remove = Vec::new();
        for item in &st.items {
            if let Some(ref uri) = item.preview_uri {
                crate::state::revoke_blob_url_if_needed(uri.as_str());
            }
            // If `st.sending` is true, the background compression worker owns the
            // on-disk staging file lifecycle and will clean it up right after reading.
            if !st.sending
                && let StagedMediaSource::FilePath(ref p) = item.source
            {
                to_remove.push(p.clone());
            }
        }
        cleanup_staging_paths_async(to_remove);
    }
}

fn effective_is_dark(store: ClientStore) -> Option<bool> {
    match store.theme.get_untracked() {
        ThemePreference::Dark => Some(true),
        ThemePreference::Light => Some(false),
        ThemePreference::System => None,
    }
}

/// Checks if a completed upload finished the last active upload of a MediaStaging
/// auto-send batch, and automatically sends the message if zero uploads failed.
pub fn maybe_auto_send_after_upload_settled(
    store: ClientStore,
    scope: ComposerScope,
    channel_id: Uuid,
    thread_root_id: Option<Uuid>,
) {
    let Some(auto) = store.pending_media_auto_send.get_untracked() else {
        return;
    };
    if auto.scope != scope || auto.channel_id != channel_id || auto.thread_root_id != thread_root_id
    {
        return;
    }
    if scope == ComposerScope::Main && store.active_channel_id.get_untracked() != channel_id {
        store.pending_media_auto_send.set(None);
        return;
    }
    if scope == ComposerScope::Thread
        && store.active_thread_root_id.get_untracked() != thread_root_id
    {
        store.pending_media_auto_send.set(None);
        return;
    }
    let in_edit = match scope {
        ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
        ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
    };
    if in_edit {
        store.pending_media_auto_send.set(None);
        return;
    }
    let (has_active, has_failed) = store.upload_items_signal(scope).with_untracked(|items| {
        let act = items
            .iter()
            .any(|u| u.phase != crate::state::ComposerUploadPhase::Failed);
        let fail = items
            .iter()
            .any(|u| u.phase == crate::state::ComposerUploadPhase::Failed);
        (act, fail)
    });
    if has_failed {
        // Keep failed items + caption visible in composer tray for one-tap retry.
        store.pending_media_auto_send.set(None);
        return;
    }
    if has_active {
        return;
    }
    store.pending_media_auto_send.set(None);
    let has_pending = store
        .pending_attachments_signal(scope)
        .with_untracked(|v| !v.is_empty());
    if !has_pending {
        return;
    }
    match scope {
        ComposerScope::Main => {
            let _ = store.try_send_composer(true);
        }
        ComposerScope::Thread => {
            let _ = store.send_thread_reply();
        }
    }
}

/// Cancels any pending auto-send for `scope` when an upload fails or is cancelled.
pub fn cancel_pending_media_auto_send(store: ClientStore, scope: ComposerScope) {
    if store
        .pending_media_auto_send
        .with_untracked(|p| p.as_ref().is_some_and(|a| a.scope == scope))
    {
        store.pending_media_auto_send.set(None);
    }
}

fn spawn_preview_generation(store: ClientStore, session_id: Uuid, drafts: Vec<StagedMediaDraft>) {
    for draft in drafts {
        let item_id = draft.id;
        let is_video = draft.is_video;
        let mime = draft.mime.clone();
        let name = draft.name.clone();
        let source = draft.source.clone();
        crate::live_api::spawn_app(async move {
            let preview_uri: Option<SharedString> = if is_video {
                match source {
                    #[cfg(not(target_arch = "wasm32"))]
                    StagedMediaSource::FilePath(path) => {
                        crate::media::extract_video_poster_from_path_async(path, 720)
                            .await
                            .map(|p| {
                                SharedString::from(crate::media::bytes_to_data_uri(
                                    p.mime, &p.bytes,
                                ))
                            })
                    }
                    #[cfg(target_arch = "wasm32")]
                    StagedMediaSource::FilePath(_) => None,
                    StagedMediaSource::Bytes(bytes) => {
                        crate::media::extract_video_poster_from_bytes_async(bytes, name, mime, 720)
                            .await
                            .map(|p| {
                                SharedString::from(crate::media::bytes_to_data_uri(
                                    p.mime, &p.bytes,
                                ))
                            })
                    }
                }
            } else {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    nsh_core::prelude::blocking(move || {
                        let bytes = match source {
                            StagedMediaSource::FilePath(ref p) => {
                                // Fast hardware thumbnail for preview (also handles HEIC on iOS/Android)
                                if let Some((_, c_mime, c_bytes)) =
                                    oarchat_nshm::compress_staged_media_standard(
                                        p, &name, &mime, false, 960, 0.78, 0,
                                    )
                                {
                                    return Some(SharedString::from(
                                        crate::media::bytes_to_data_uri(&c_mime, &c_bytes),
                                    ));
                                }
                                std::fs::read(p).ok()?
                            }
                            StagedMediaSource::Bytes(ref b) => {
                                // On macOS/iOS, handle HEIC/HEIF or very large images cleanly via ImageIO
                                let low = name.to_ascii_lowercase();
                                if (low.ends_with(".heic")
                                    || low.ends_with(".heif")
                                    || b.len() > 2 * 1024 * 1024)
                                    && let Some((_, c_mime, c_bytes)) =
                                        oarchat_nshm::compress_image_bytes_standard(
                                            b, &name, &mime, 1200, 0.80, 0,
                                        )
                                {
                                    return Some(SharedString::from(
                                        crate::media::bytes_to_data_uri(&c_mime, &c_bytes),
                                    ));
                                }
                                (**b).clone()
                            }
                        };
                        crate::media::make_thumbnail_data_uri(&mime, &bytes, 1200)
                            .map(SharedString::from)
                    })
                    .await
                    .ok()
                    .flatten()
                }
                #[cfg(target_arch = "wasm32")]
                {
                    match source {
                        StagedMediaSource::Bytes(ref b) => {
                            let _ = name;
                            crate::media::make_thumbnail_data_uri_wasm_async(&mime, b, 960)
                                .await
                                .map(SharedString::from)
                        }
                        StagedMediaSource::FilePath(_) => None,
                    }
                }
            };
            let Some(uri) = preview_uri else {
                return;
            };
            let mut applied = false;
            store.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut()
                    && st.session_id == session_id
                    && let Some(it) = st.items.iter_mut().find(|x| x.id == item_id)
                {
                    it.preview_uri = Some(uri.clone());
                    applied = true;
                }
            });
            if !applied {
                store.stashed_media_staging.update(|opt| {
                    if let Some(st) = opt.as_mut()
                        && let Some(it) = st.items.iter_mut().find(|x| x.id == item_id)
                    {
                        it.preview_uri = Some(uri.clone());
                        applied = true;
                    }
                });
            }
            if !applied {
                crate::state::revoke_blob_url_if_needed(uri.as_str());
            }
        });
    }
}

/// Returns `true` when an attachment candidate is a safe raster image or video eligible
/// for the Pre-Send Media Staging review experience.
pub fn is_stageable_media_item(name: &str, mime: &str) -> bool {
    is_raster_image_attachment(name, mime) || is_video_attachment(name, mime)
}

/// Converts OS-picked desktop/web `PickedFile` items into `NativePickedMedia` and opens
/// (or appends to) the shared Pre-Send Media Staging overlay.
pub fn ingest_picked_files_into_staging(
    store: ClientStore,
    target: AttachmentUploadTarget,
    max_bytes: u64,
    append_session_id: Option<Uuid>,
    picked: Vec<nsh_core::picker::PickedFile>,
) {
    let items: Vec<NativePickedMedia> = picked
        .into_iter()
        .map(|f| match f.status {
            nsh_core::picker::PickedStatus::TooLarge => NativePickedMedia::TooLarge {
                name: f.name,
                size: f.len,
            },
            nsh_core::picker::PickedStatus::Read => {
                let bytes = f.data.bytes().to_vec();
                if bytes.len() as u64 > max_bytes {
                    return NativePickedMedia::TooLarge {
                        name: f.name,
                        size: bytes.len() as u64,
                    };
                }
                let mime = crate::media::normalize_upload_mime(&f.mime, &f.name, &bytes);
                let name = if f.name.trim().is_empty() {
                    let ext = crate::media::extension_for_mime(&mime).unwrap_or("bin");
                    format!("media.{ext}")
                } else {
                    f.name
                };
                NativePickedMedia::Read { name, mime, bytes }
            }
            _ => NativePickedMedia::Read {
                name: f.name,
                mime: f.mime,
                bytes: Vec::new(),
            },
        })
        .collect();
    ingest_native_picked_into_staging(store, target, max_bytes, append_session_id, items);
}

/// Converts freshly picked native media items into staging drafts and opens (or appends to)
/// the Pre-Send Media Staging overlay. Surfaces any `TooLarge` or `Failed` items cleanly.
pub fn ingest_native_picked_into_staging(
    store: ClientStore,
    target: AttachmentUploadTarget,
    max_bytes: u64,
    append_session_id: Option<Uuid>,
    items: Vec<NativePickedMedia>,
) {
    if !target.matches_store(store) {
        let to_remove: Vec<PathBuf> = items
            .into_iter()
            .filter_map(|item| match item {
                NativePickedMedia::StagedFile { path, .. } => Some(path),
                _ => None,
            })
            .collect();
        cleanup_staging_paths_async(to_remove);
        return;
    }

    let mut drafts = Vec::new();
    let mut too_large = Vec::new();
    let mut empty_paths = Vec::new();

    for item in items {
        match item {
            NativePickedMedia::StagedFile {
                path,
                name,
                mime,
                size_bytes,
                is_video,
                width,
                height,
                duration_secs,
            } => {
                if size_bytes == 0 {
                    empty_paths.push(path);
                    store.show_toast(
                        store.tr_args("uploadIssueEmptyNamed", &[("name", &name)]),
                        OpsToastTone::Error,
                    );
                    continue;
                }
                let est =
                    estimate_standard_bytes(size_bytes, &mime, &name, is_video, width, height);
                drafts.push(StagedMediaDraft {
                    id: Uuid::new_v4(),
                    name,
                    mime,
                    is_video,
                    original_size_bytes: size_bytes,
                    estimated_std_bytes: est,
                    width,
                    height,
                    duration_secs,
                    rotation_quarter_turns: 0,
                    is_spoiler: false,
                    source: StagedMediaSource::FilePath(path),
                    preview_uri: None,
                });
            }
            NativePickedMedia::Read { name, mime, bytes } => {
                if bytes.is_empty() {
                    store.show_toast(
                        store.tr_args("uploadIssueEmptyNamed", &[("name", &name)]),
                        OpsToastTone::Error,
                    );
                    continue;
                }
                let sz = bytes.len() as u64;
                let is_video = mime.trim().to_ascii_lowercase().starts_with("video/")
                    || is_video_attachment(&name, &mime);
                let (w, h) = if !is_video {
                    crate::media::probe_image_dimensions(&bytes)
                        .map(|(w, h)| (u32::try_from(w).ok(), u32::try_from(h).ok()))
                        .unwrap_or((None, None))
                } else {
                    (None, None)
                };
                let est = estimate_standard_bytes(sz, &mime, &name, is_video, w, h);
                drafts.push(StagedMediaDraft {
                    id: Uuid::new_v4(),
                    name,
                    mime,
                    is_video,
                    original_size_bytes: sz,
                    estimated_std_bytes: est,
                    width: w,
                    height: h,
                    duration_secs: None,
                    rotation_quarter_turns: 0,
                    is_spoiler: false,
                    source: StagedMediaSource::Bytes(Arc::new(bytes)),
                    preview_uri: None,
                });
            }
            NativePickedMedia::TooLarge { name, size } => {
                too_large.push(crate::state::RejectedUploadFile {
                    name,
                    size_bytes: (size > 0).then_some(size),
                    reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                });
            }
            NativePickedMedia::Failed { name, reason } => {
                store.show_toast(
                    store.tr_args(
                        "mediaStagingLoadFailedToast",
                        &[("name", &name), ("reason", &reason)],
                    ),
                    OpsToastTone::Error,
                );
            }
        }
    }

    cleanup_staging_paths_async(empty_paths);

    // Truncate to available attachment slots BEFORE opening/updating MediaStaging or showing
    // quota dialogs so overflow files are cleaned up immediately and empty staging is never stranded.
    let remaining_slots = store.remaining_attachment_slots_untracked(target.scope);
    let can_append_existing = append_session_id.is_some_and(|existing_sid| {
        store.media_staging.with_untracked(|opt| {
            opt.as_ref().is_some_and(|st| {
                st.session_id == existing_sid
                    && !st.sending
                    && st.scope == target.scope
                    && st.channel_id == target.channel_id
                    && st.thread_root_id == target.thread_root_id
            })
        })
    });
    let existing_count = if can_append_existing {
        store
            .media_staging
            .with_untracked(|opt| opt.as_ref().map(|st| st.items.len()).unwrap_or(0))
    } else {
        0
    };
    let allow_more = remaining_slots.saturating_sub(existing_count);
    let mut overflow = Vec::new();
    if drafts.len() > allow_more {
        overflow = drafts.split_off(allow_more);
    }
    if !overflow.is_empty() {
        let mut overflow_paths = Vec::new();
        for dropped in &overflow {
            if let Some(ref uri) = dropped.preview_uri {
                crate::state::revoke_blob_url_if_needed(uri.as_str());
            }
            if let StagedMediaSource::FilePath(ref p) = dropped.source {
                overflow_paths.push(p.clone());
            }
        }
        cleanup_staging_paths_async(overflow_paths);
        let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
        store.show_toast(
            store.tr_args("composerMaxAttachmentsError", &[("count", &max_s)]),
            OpsToastTone::Error,
        );
    }

    if drafts.is_empty() {
        let should_close = store
            .media_staging
            .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.items.is_empty()));
        if should_close {
            dismiss_media_staging_and_cleanup(store);
        } else {
            store.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut() {
                    st.preparing = None;
                }
            });
        }
        if !too_large.is_empty() {
            let staging_still_open = store.media_staging.with_untracked(Option::is_some);
            if staging_still_open {
                let limit_label = format_file_size(max_bytes);
                let msg = if too_large.len() == 1 {
                    store.tr_args(
                        "uploadIssueTooLargeNamed",
                        &[("name", &too_large[0].name), ("limit", &limit_label)],
                    )
                } else {
                    store.tr_args("uploadIssueTooLarge", &[("limit", &limit_label)])
                };
                store.show_toast(msg, OpsToastTone::Warning);
            } else {
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::ChatAttachment,
                    crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                    too_large,
                    0,
                    max_bytes,
                    None,
                );
            }
        }
        return;
    }

    let spawned_drafts = drafts.clone();
    let session_id = if can_append_existing && let Some(existing_sid) = append_session_id {
        batch(|| {
            store.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut() {
                    let first_new = st.items.len();
                    st.items.extend(drafts);
                    st.active_index = first_new.min(st.items.len().saturating_sub(1));
                    st.preparing = None;
                }
            });
            store.overlay.set(Some(ActiveOverlay::MediaStaging));
        });
        existing_sid
    } else {
        // Clean up any stale prior staging state before opening fresh session.
        if let Some(prev) = store.media_staging.get_untracked() {
            let mut prev_paths = Vec::new();
            for item in &prev.items {
                if let Some(ref uri) = item.preview_uri {
                    crate::state::revoke_blob_url_if_needed(uri.as_str());
                }
                if !prev.sending
                    && let StagedMediaSource::FilePath(ref p) = item.source
                {
                    prev_paths.push(p.clone());
                }
            }
            cleanup_staging_paths_async(prev_paths);
        }
        let sid = append_session_id.unwrap_or_else(Uuid::new_v4);
        batch(|| {
            store.media_staging_caption.set(String::new());
            store.media_staging.set(Some(MediaStagingState {
                session_id: sid,
                scope: target.scope,
                channel_id: target.channel_id,
                thread_root_id: target.thread_root_id,
                items: drafts,
                active_index: 0,
                original_quality: false,
                preparing: None,
                sending: false,
            }));
            store.overlay.set(Some(ActiveOverlay::MediaStaging));
        });
        sid
    };

    if !too_large.is_empty() {
        let limit_label = format_file_size(max_bytes);
        let msg = if too_large.len() == 1 {
            store.tr_args(
                "uploadIssueTooLargeNamed",
                &[("name", &too_large[0].name), ("limit", &limit_label)],
            )
        } else {
            store.tr_args("uploadIssueTooLarge", &[("limit", &limit_label)])
        };
        store.show_toast(msg, OpsToastTone::Warning);
    }

    spawn_preview_generation(store, session_id, spawned_drafts);
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) enum NativePickerEvent {
    Progress(oarchat_nshm::NativeMediaProgress),
    Done(Option<Vec<NativePickedMedia>>),
}

/// Processes one sequential event from the unified native picker stream.
/// Exposed `pub(crate)` so unit tests can deterministically exercise out-of-order,
/// cancellation, and post-completion progress edge cases.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn handle_native_picker_event(
    store: ClientStore,
    scope: ComposerScope,
    target: AttachmentUploadTarget,
    max_bytes: u64,
    session_id: Uuid,
    is_append: bool,
    ev: NativePickerEvent,
) -> bool {
    let in_edit_now = match scope {
        ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
        ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
    };
    let cancelled = store
        .cancelled_media_staging_sessions
        .with(|set| set.contains(&session_id));

    match ev {
        NativePickerEvent::Progress(p) => {
            if cancelled || in_edit_now || !target.matches_store(store) {
                return true;
            }
            let progress = MediaPrepareProgress {
                completed: p.completed,
                total: p.total,
                current_name: p.current_name,
                fraction: p.fraction,
            };
            let exists = store
                .media_staging
                .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.session_id == session_id));
            if exists {
                store.media_staging.update(|opt| {
                    if let Some(st) = opt.as_mut()
                        && st.session_id == session_id
                    {
                        st.preparing = Some(progress);
                    }
                });
            } else if !is_append {
                batch(|| {
                    store.media_staging_caption.set(String::new());
                    store.media_staging.set(Some(MediaStagingState {
                        session_id,
                        scope,
                        channel_id: target.channel_id,
                        thread_root_id: target.thread_root_id,
                        items: Vec::new(),
                        active_index: 0,
                        original_quality: false,
                        preparing: Some(progress),
                        sending: false,
                    }));
                    store.overlay.set(Some(ActiveOverlay::MediaStaging));
                });
            }
            true
        }
        NativePickerEvent::Done(res) => {
            store.cancelled_media_staging_sessions.with(|set| {
                set.remove(&session_id);
            });
            match res {
                Some(native_items) => {
                    if cancelled || in_edit_now || !target.matches_store(store) {
                        let paths: Vec<PathBuf> = native_items
                            .into_iter()
                            .filter_map(|it| match it {
                                NativePickedMedia::StagedFile { path, .. } => Some(path),
                                _ => None,
                            })
                            .collect();
                        cleanup_staging_paths_async(paths);
                        if !cancelled && !is_append {
                            dismiss_media_staging_and_cleanup(store);
                        }
                        return false;
                    }
                    if native_items.is_empty() {
                        let is_empty = store.media_staging.with_untracked(|opt| {
                            opt.as_ref().is_none_or(|st| st.items.is_empty())
                        });
                        if is_empty {
                            dismiss_media_staging_and_cleanup(store);
                        } else {
                            store.media_staging.update(|opt| {
                                if let Some(st) = opt.as_mut()
                                    && st.session_id == session_id
                                {
                                    st.preparing = None;
                                }
                            });
                        }
                        return false;
                    }
                    ingest_native_picked_into_staging(
                        store,
                        target,
                        max_bytes,
                        Some(session_id),
                        native_items,
                    );
                }
                None => {
                    let is_empty = store
                        .media_staging
                        .with_untracked(|opt| opt.as_ref().is_none_or(|st| st.items.is_empty()));
                    if is_empty {
                        dismiss_media_staging_and_cleanup(store);
                    } else {
                        store.media_staging.update(|opt| {
                            if let Some(st) = opt.as_mut()
                                && st.session_id == session_id
                            {
                                st.preparing = None;
                            }
                        });
                    }
                    if !cancelled && !in_edit_now && target.matches_store(store) {
                        crate::composer::trigger_composer_pick_files_for_scope(store, scope);
                    }
                }
            }
            false
        }
    }
}

/// Triggers the native combined Photos & Videos picker (iOS `PHPickerViewController`,
/// Android `MediaStore.ACTION_PICK_IMAGES`) with live preparing progress and Pre-Send
/// Staging Sheet handoff. Returns `true` when handled natively; `false` on desktop/web
/// so caller falls back to `nsh_core::prelude::pick_files`.
pub fn trigger_native_mobile_media_picker(
    store: ClientStore,
    scope: ComposerScope,
    target: AttachmentUploadTarget,
    remaining_slots: usize,
    max_bytes: u64,
    append_session_id: Option<Uuid>,
) -> bool {
    if !oarchat_nshm::is_native_media_picker_supported() {
        return false;
    }
    let session_id = append_session_id.unwrap_or_else(Uuid::new_v4);
    let is_append = append_session_id.is_some();
    store.cancelled_media_staging_sessions.with(|set| {
        set.remove(&session_id);
    });
    let is_dark = effective_is_dark(store);
    // Allow picking larger raw videos on iOS so Standard-mode hardware compression
    // can bring them safely under the workspace upload limit.
    let picker_read_cap = if cfg!(target_os = "ios") {
        max_bytes.saturating_mul(3).min(450 * 1024 * 1024)
    } else {
        max_bytes
    };

    #[cfg(not(target_arch = "wasm32"))]
    {
        // Single ordered mpsc channel guarantees `Progress` events can NEVER overtake
        // `Done` or re-stick `st.preparing = Some(...)` after completion.
        let (ev_tx, mut ev_rx) = tokio::sync::mpsc::unbounded_channel::<NativePickerEvent>();
        let prog_tx = ev_tx.clone();
        let options = oarchat_nshm::NativeMediaPickerOptions {
            limit: remaining_slots.clamp(1, MAX_ATTACHMENTS_PER_MSG) as u32,
            max_bytes: picker_read_cap,
            is_dark,
            stage_to_disk: true,
        };
        oarchat_nshm::pick_native_media_with_progress(
            options,
            move |p| {
                let _ = prog_tx.send(NativePickerEvent::Progress(p));
            },
            move |res| {
                let _ = ev_tx.send(NativePickerEvent::Done(res));
            },
        );

        crate::live_api::spawn_app(async move {
            while let Some(ev) = ev_rx.recv().await {
                if !handle_native_picker_event(
                    store, scope, target, max_bytes, session_id, is_append, ev,
                ) {
                    break;
                }
            }
        });
        true
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (
            store,
            scope,
            target,
            remaining_slots,
            max_bytes,
            append_session_id,
            session_id,
            is_append,
            is_dark,
            picker_read_cap,
        );
        false
    }
}

/// Triggers adding more media into an active staging session across Mobile (native picker)
/// and Desktop/Web (`pick_files` filtered to photos & videos).
fn trigger_add_more_for_staging(
    store: ClientStore,
    scope: ComposerScope,
    session_id: Uuid,
    remaining_slots: usize,
) {
    if remaining_slots == 0 {
        return;
    }
    let Some(target) = AttachmentUploadTarget::capture_for_scope(store, scope) else {
        return;
    };
    let max_bytes = store.effective_max_upload_bytes_untracked();
    if trigger_native_mobile_media_picker(
        store,
        scope,
        target,
        remaining_slots,
        max_bytes,
        Some(session_id),
    ) {
        return;
    }
    crate::composer::trigger_desktop_pick_more_media_for_staging(
        store,
        scope,
        target,
        session_id,
        remaining_slots,
        max_bytes,
    );
}

/// Entrypoint for the `+` tray "Camera" action (`mobile-plus-camera-tile`).
/// On Android (where Photo & Video are distinct system intents), opens the 2-row
/// `MobileCameraModeSheet` when `explicit_mode` is `None`. On iOS (where
/// `UIImagePickerController` exposes an in-camera photo/video switcher), launches
/// immediately.
pub fn trigger_mobile_camera_for_scope(
    store: ClientStore,
    scope: ComposerScope,
    explicit_mode: Option<NativeCameraMode>,
) {
    let in_edit = match scope {
        ComposerScope::Main => store.editing_message_id.get_untracked().is_some(),
        ComposerScope::Thread => store.thread_editing_message_id.get_untracked().is_some(),
    };
    if in_edit {
        return;
    }
    if !store.is_live_connected_untracked() {
        store.show_toast(store.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
        return;
    }
    let Some(max_bytes) = crate::composer::check_workspace_upload_preconditions(store) else {
        return;
    };
    let remaining = store.remaining_attachment_slots_untracked(scope);
    if remaining == 0 {
        let max_s = MAX_ATTACHMENTS_PER_MSG.to_string();
        store.show_toast(
            store.tr_args("composerMaxAttachmentsError", &[("count", &max_s)]),
            OpsToastTone::Error,
        );
        return;
    }
    if explicit_mode.is_none() && oarchat_nshm::native_camera_requires_mode_choice() {
        store
            .overlay
            .set(Some(ActiveOverlay::MobileCameraModeSheet(scope)));
        return;
    }
    if !oarchat_nshm::is_native_camera_supported() {
        store
            .overlay
            .set(Some(ActiveOverlay::CameraPermissionDenied {
                is_ios: false,
                scope,
            }));
        return;
    }
    let Some(target) = AttachmentUploadTarget::capture_for_scope(store, scope) else {
        return;
    };
    let capture_read_cap = if cfg!(target_os = "ios") {
        max_bytes.saturating_mul(3).min(450 * 1024 * 1024)
    } else {
        max_bytes
    };
    let is_dark = effective_is_dark(store);
    let mode = explicit_mode.unwrap_or(NativeCameraMode::Photo);

    #[cfg(not(target_arch = "wasm32"))]
    {
        let (tx, rx) = tokio::sync::oneshot::channel();
        oarchat_nshm::capture_native_camera(mode, capture_read_cap, is_dark, move |outcome| {
            let _ = tx.send(outcome);
        });
        crate::live_api::spawn_app(async move {
            let Ok(outcome) = rx.await else { return };
            match outcome {
                NativeCameraOutcome::Captured(item) => {
                    ingest_native_picked_into_staging(store, target, max_bytes, None, vec![item]);
                }
                NativeCameraOutcome::Cancelled => {}
                NativeCameraOutcome::PermissionDenied => {
                    store
                        .overlay
                        .set(Some(ActiveOverlay::CameraPermissionDenied {
                            is_ios: cfg!(target_os = "ios"),
                            scope,
                        }));
                }
                NativeCameraOutcome::Unavailable(_) => {
                    store
                        .overlay
                        .set(Some(ActiveOverlay::CameraPermissionDenied {
                            is_ios: false,
                            scope,
                        }));
                }
            }
        });
    }
    #[cfg(target_arch = "wasm32")]
    {
        let _ = (target, max_bytes, capture_read_cap, is_dark, mode);
    }
}

fn original_prefers_jpeg_fallback(name: &str, mime: &str) -> bool {
    let m = mime.trim().to_ascii_lowercase();
    let low = name.to_ascii_lowercase();
    matches!(
        m.as_str(),
        "image/jpeg" | "image/jpg" | "image/heic" | "image/heif"
    ) || low.ends_with(".jpg")
        || low.ends_with(".jpeg")
        || low.ends_with(".heic")
        || low.ends_with(".heif")
}

#[cfg(not(target_arch = "wasm32"))]
fn prepare_single_staged_item_sync(
    item: StagedMediaDraft,
    original_quality: bool,
    max_bytes: u64,
) -> PendingUploadCandidate {
    let turns = if can_rotate_staged_media(&item) {
        item.rotation_quarter_turns % 4
    } else {
        0
    };
    let spoiler = item.is_spoiler;
    let finalize = |name: String, mime: String, bytes: Vec<u8>| -> PendingUploadCandidate {
        let final_name = apply_spoiler_attachment_name(&name, spoiler);
        if bytes.is_empty() {
            PendingUploadCandidate::Empty { name: final_name }
        } else if bytes.len() as u64 > max_bytes {
            PendingUploadCandidate::TooLarge {
                name: final_name,
                size_bytes: Some(bytes.len() as u64),
                limit_bytes: max_bytes,
            }
        } else {
            PendingUploadCandidate::Valid {
                name: final_name,
                mime,
                bytes,
            }
        }
    };

    match item.source {
        StagedMediaSource::FilePath(ref path) => {
            // Single-pass hardware rotation + compression on iOS / macOS / Android.
            // Note: staging file deletion is deferred to the caller on commit/discard so
            // switching channels mid-compression for stashed media never destroys files.
            let native_out = if !original_quality {
                oarchat_nshm::compress_staged_media_standard(
                    path,
                    &item.name,
                    &item.mime,
                    item.is_video,
                    STANDARD_PHOTO_MAX_DIM,
                    STANDARD_PHOTO_JPEG_QUALITY,
                    turns,
                )
            } else if !item.is_video && turns != 0 {
                oarchat_nshm::rotate_staged_image_original(path, &item.name, &item.mime, turns)
            } else {
                None
            };
            if let Some((cname, cmime, cbytes)) = native_out {
                finalize(cname, cmime, cbytes)
            } else {
                match std::fs::metadata(path) {
                    Ok(meta) if meta.len() > max_bytes && turns == 0 => {
                        PendingUploadCandidate::TooLarge {
                            name: apply_spoiler_attachment_name(&item.name, spoiler),
                            size_bytes: Some(meta.len()),
                            limit_bytes: max_bytes,
                        }
                    }
                    Ok(_) => match std::fs::read(path) {
                        Ok(raw) => {
                            let (mut out_name, mut out_mime, mut out_bytes) =
                                (item.name.clone(), item.mime.clone(), raw);
                            if !item.is_video && (turns != 0 || !original_quality) {
                                let target_dim =
                                    (!original_quality).then_some(STANDARD_PHOTO_MAX_DIM);
                                let jq = if !original_quality {
                                    Some(STANDARD_PHOTO_JPEG_QUALITY)
                                } else if original_prefers_jpeg_fallback(&out_name, &out_mime) {
                                    Some(0.94)
                                } else {
                                    None
                                };
                                if let Some((rname, rmime, rbytes)) =
                                    crate::media::transform_staged_image_bytes(
                                        &out_bytes, &out_name, &out_mime, target_dim, turns, jq,
                                    )
                                {
                                    out_name = rname;
                                    out_mime = rmime;
                                    out_bytes = rbytes;
                                }
                            }
                            finalize(out_name, out_mime, out_bytes)
                        }
                        Err(_) => PendingUploadCandidate::Empty {
                            name: apply_spoiler_attachment_name(&item.name, spoiler),
                        },
                    },
                    Err(_) => PendingUploadCandidate::Empty {
                        name: apply_spoiler_attachment_name(&item.name, spoiler),
                    },
                }
            }
        }
        StagedMediaSource::Bytes(arc_bytes) => {
            let mut out_name = item.name.clone();
            let mut out_mime = item.mime.clone();
            let mut out_bytes = (*arc_bytes).clone();

            if !item.is_video {
                // Single-pass hardware codec on Apple (macOS/iOS), single-pass Pure Rust JPEG/PNG fallback elsewhere.
                let native_out = if !original_quality {
                    oarchat_nshm::compress_image_bytes_standard(
                        &out_bytes,
                        &out_name,
                        &out_mime,
                        STANDARD_PHOTO_MAX_DIM,
                        STANDARD_PHOTO_JPEG_QUALITY,
                        turns,
                    )
                } else if turns != 0 {
                    oarchat_nshm::rotate_image_bytes_original(
                        &out_bytes, &out_name, &out_mime, turns,
                    )
                } else {
                    None
                };
                if let Some((nname, nmime, nbytes)) = native_out {
                    out_name = nname;
                    out_mime = nmime;
                    out_bytes = nbytes;
                } else if turns != 0 || !original_quality {
                    let target_dim = (!original_quality).then_some(STANDARD_PHOTO_MAX_DIM);
                    let jq = if !original_quality {
                        Some(STANDARD_PHOTO_JPEG_QUALITY)
                    } else if original_prefers_jpeg_fallback(&out_name, &out_mime) {
                        Some(0.94)
                    } else {
                        None
                    };
                    if let Some((rname, rmime, rbytes)) = crate::media::transform_staged_image_bytes(
                        &out_bytes, &out_name, &out_mime, target_dim, turns, jq,
                    ) {
                        out_name = rname;
                        out_mime = rmime;
                        out_bytes = rbytes;
                    }
                }
            }
            finalize(out_name, out_mime, out_bytes)
        }
    }
}

#[cfg(target_arch = "wasm32")]
async fn prepare_single_staged_item_wasm_async(
    item: StagedMediaDraft,
    original_quality: bool,
    max_bytes: u64,
) -> PendingUploadCandidate {
    let turns = if can_rotate_staged_media(&item) {
        item.rotation_quarter_turns % 4
    } else {
        0
    };
    let spoiler = item.is_spoiler;
    let finalize = |name: String, mime: String, bytes: Vec<u8>| -> PendingUploadCandidate {
        let final_name = apply_spoiler_attachment_name(&name, spoiler);
        if bytes.is_empty() {
            PendingUploadCandidate::Empty { name: final_name }
        } else if bytes.len() as u64 > max_bytes {
            PendingUploadCandidate::TooLarge {
                name: final_name,
                size_bytes: Some(bytes.len() as u64),
                limit_bytes: max_bytes,
            }
        } else {
            PendingUploadCandidate::Valid {
                name: final_name,
                mime,
                bytes,
            }
        }
    };

    match item.source {
        StagedMediaSource::FilePath(_) => PendingUploadCandidate::Empty {
            name: apply_spoiler_attachment_name(&item.name, spoiler),
        },
        StagedMediaSource::Bytes(arc_bytes) => {
            let mut out_name = item.name.clone();
            let mut out_mime = item.mime.clone();
            let mut out_bytes = (*arc_bytes).clone();

            if !item.is_video && (turns != 0 || !original_quality) {
                let target_dim = (!original_quality).then_some(STANDARD_PHOTO_MAX_DIM);
                let jq = if !original_quality {
                    Some(STANDARD_PHOTO_JPEG_QUALITY)
                } else if original_prefers_jpeg_fallback(&out_name, &out_mime) {
                    Some(0.94)
                } else {
                    None
                };
                if let Some((rname, rmime, rbytes)) =
                    crate::media::transform_staged_image_bytes_wasm_async(
                        &out_bytes, &out_name, &out_mime, target_dim, turns, jq,
                    )
                    .await
                {
                    out_name = rname;
                    out_mime = rmime;
                    out_bytes = rbytes;
                }
            }
            finalize(out_name, out_mime, out_bytes)
        }
    }
}

fn collect_staging_file_paths(items: &[StagedMediaDraft]) -> Vec<PathBuf> {
    items
        .iter()
        .filter_map(|item| match item.source {
            StagedMediaSource::FilePath(ref p) => Some(p.clone()),
            StagedMediaSource::Bytes(_) => None,
        })
        .collect()
}

fn cleanup_staging_state_resources(st: &MediaStagingState) {
    let mut to_remove = Vec::new();
    for item in &st.items {
        if let Some(ref uri) = item.preview_uri {
            crate::state::revoke_blob_url_if_needed(uri.as_str());
        }
        if !st.sending
            && let StagedMediaSource::FilePath(ref p) = item.source
        {
            to_remove.push(p.clone());
        }
    }
    cleanup_staging_paths_async(to_remove);
}

fn over_limit_message(s: ClientStore, st: &MediaStagingState, max_bytes: u64) -> Option<String> {
    if !st.original_quality {
        return None;
    }
    let offending = st
        .items
        .iter()
        .find(|i| i.original_size_bytes > max_bytes)?;
    let lim = crate::billing_view::format_upload_limit_label(max_bytes as i64);
    let sz = format_file_size(offending.original_size_bytes);
    Some(s.tr_args(
        "mediaStagingOverLimitNamed",
        &[("limit", &lim), ("name", &offending.name), ("size", &sz)],
    ))
}

fn merge_caption_into_composer_draft(store: ClientStore, scope: ComposerScope, caption: String) {
    if caption.is_empty() {
        return;
    }
    match scope {
        ComposerScope::Main => {
            store.composer_draft.update(|d| {
                if d.trim().is_empty() {
                    *d = caption.clone();
                } else {
                    d.push('\n');
                    d.push_str(&caption);
                }
            });
        }
        ComposerScope::Thread => {
            store.thread_reply_draft.update(|d| {
                if d.trim().is_empty() {
                    *d = caption.clone();
                } else {
                    d.push('\n');
                    d.push_str(&caption);
                }
            });
        }
    }
}

fn commit_media_staging_state_async(
    store: ClientStore,
    st: MediaStagingState,
    target: AttachmentUploadTarget,
    caption: String,
    from_active_overlay: bool,
) {
    let max_bytes = store.effective_max_upload_bytes_untracked();
    let original_quality = st.original_quality;
    let scope = st.scope;
    let items = st.items.clone();
    let session_id = st.session_id;
    let staging_paths = collect_staging_file_paths(&st.items);

    crate::live_api::spawn_app(async move {
        #[cfg(not(target_arch = "wasm32"))]
        let prepared_candidates: Vec<PendingUploadCandidate> =
            nsh_core::prelude::blocking(move || {
                items
                    .into_iter()
                    .map(|item| prepare_single_staged_item_sync(item, original_quality, max_bytes))
                    .collect()
            })
            .await
            .unwrap_or_default();

        #[cfg(target_arch = "wasm32")]
        let prepared_candidates: Vec<PendingUploadCandidate> = {
            // Yield first so `st.sending = true` ("Sending...") paints immediately on Web.
            nsh_core::prelude::next_frame().await;
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(
                    prepare_single_staged_item_wasm_async(item, original_quality, max_bytes).await,
                );
                nsh_core::prelude::next_frame().await;
            }
            out
        };

        if from_active_overlay {
            let still_same = store
                .media_staging
                .with_untracked(|opt| opt.as_ref().is_some_and(|s| s.session_id == session_id));
            if !still_same {
                cleanup_staging_paths_async(staging_paths);
                return;
            }
            if !target.matches_store(store) {
                dismiss_media_staging_and_cleanup(store);
                cleanup_staging_paths_async(staging_paths);
                return;
            }
            if let Some(cur) = store.media_staging.get_untracked() {
                for item in &cur.items {
                    if let Some(ref uri) = item.preview_uri {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                }
            }
        } else {
            let still_same_stashed = store
                .stashed_media_staging
                .with_untracked(|opt| opt.as_ref().is_some_and(|s| s.session_id == session_id));
            if !still_same_stashed {
                cleanup_staging_paths_async(staging_paths);
                return;
            }
            if !target.matches_store(store) {
                if target.matches_workspace_session(store) {
                    // User switched to another channel/thread while compressing: restore
                    // `sending = false` so stashed items + temp files stay intact on return.
                    store.stashed_media_staging.update(|opt| {
                        if let Some(cur) = opt.as_mut()
                            && cur.session_id == session_id
                        {
                            cur.sending = false;
                        }
                    });
                } else {
                    if let Some(cur) = store.stashed_media_staging.get_untracked()
                        && cur.session_id == session_id
                    {
                        store.stashed_media_staging.set(None);
                        for item in &cur.items {
                            if let Some(ref uri) = item.preview_uri {
                                crate::state::revoke_blob_url_if_needed(uri.as_str());
                            }
                        }
                    }
                    cleanup_staging_paths_async(staging_paths);
                }
                return;
            }
            if let Some(cur) = store.stashed_media_staging.get_untracked() {
                for item in &cur.items {
                    if let Some(ref uri) = item.preview_uri {
                        crate::state::revoke_blob_url_if_needed(uri.as_str());
                    }
                }
            }
        }

        let expected_valid = prepared_candidates
            .iter()
            .filter(|c| matches!(c, PendingUploadCandidate::Valid { .. }))
            .count();
        let all_candidates_valid =
            expected_valid > 0 && expected_valid == prepared_candidates.len();
        batch(|| {
            if from_active_overlay {
                store.media_staging.set(None);
                store.media_staging_caption.set(String::new());
                if matches!(
                    store.overlay.get_untracked(),
                    Some(ActiveOverlay::MediaStaging)
                ) {
                    store.overlay.set(None);
                }
            } else {
                store.stashed_media_staging.set(None);
            }
            merge_caption_into_composer_draft(store, scope, caption);
        });
        cleanup_staging_paths_async(staging_paths);

        let summary = crate::live_api_ext::ingest_composer_upload_candidates_detailed(
            store,
            target,
            prepared_candidates,
        );
        if all_candidates_valid
            && summary.accepted_count == expected_valid
            && !summary.rejected_or_truncated
        {
            store
                .pending_media_auto_send
                .set(Some(PendingMediaAutoSend {
                    scope,
                    channel_id: target.channel_id,
                    thread_root_id: target.thread_root_id,
                }));
            if !store.has_active_uploads_untracked(scope) {
                maybe_auto_send_after_upload_settled(
                    store,
                    scope,
                    target.channel_id,
                    target.thread_root_id,
                );
            }
        }
    });
}

/// Runs Standard compression (when `!original_quality`), single-pass rotation, and spoiler
/// naming off the UI thread, cleans up staging files, applies the caption, and triggers
/// composer upload + auto-send once all items finish uploading.
pub fn commit_media_staging_send(store: ClientStore) {
    let Some(st) = store.media_staging.get_untracked() else {
        return;
    };
    if st.sending || st.preparing.is_some() || st.items.is_empty() {
        return;
    }
    let Some(target) = AttachmentUploadTarget::capture_for_scope(store, st.scope) else {
        dismiss_media_staging_and_cleanup(store);
        return;
    };
    if target.channel_id != st.channel_id || target.thread_root_id != st.thread_root_id {
        dismiss_media_staging_and_cleanup(store);
        return;
    }
    let max_bytes = store.effective_max_upload_bytes_untracked();
    if let Some(msg) = over_limit_message(store, &st, max_bytes) {
        store.show_toast(msg, OpsToastTone::Warning);
        return;
    }
    store.media_staging.update(|opt| {
        if let Some(s) = opt.as_mut() {
            s.sending = true;
        }
    });
    let caption = store
        .media_staging_caption
        .get_untracked()
        .trim()
        .to_string();
    commit_media_staging_state_async(store, st, target, caption, true);
}

/// Non-destructively stashes the active `MediaStagingState` into the composer attachment tray
/// so desktop users can continue writing a longer message and click "Back to preview" at any
/// time without losing rotation, spoiler, or Standard/Original settings.
pub fn stash_media_staging_to_composer(store: ClientStore) {
    let Some(mut st) = store.media_staging.get_untracked() else {
        return;
    };
    if st.sending || st.preparing.is_some() || st.items.is_empty() {
        return;
    }
    let caption = store
        .media_staging_caption
        .get_untracked()
        .trim()
        .to_string();
    let scope = st.scope;
    let prev_stashed = store.stashed_media_staging.get_untracked();
    if let Some(mut prev) = prev_stashed {
        if prev.sending {
            store.show_uploading_wait_toast();
            return;
        }
        if prev.scope == st.scope
            && prev.channel_id == st.channel_id
            && prev.thread_root_id == st.thread_root_id
            && prev.session_id != st.session_id
        {
            let slots = MAX_ATTACHMENTS_PER_MSG.saturating_sub(prev.items.len());
            let take = st.items.len().min(slots);
            let mut overflow = st.items.split_off(take);
            prev.items.extend(st.items);
            prev.original_quality = st.original_quality;
            for drop_it in overflow.drain(..) {
                cleanup_draft_resources(&drop_it);
            }
            st = prev;
        } else {
            cleanup_staging_state_resources(&prev);
        }
    }
    batch(|| {
        store.media_staging.set(None);
        store.media_staging_caption.set(String::new());
        store.stashed_media_staging.set(Some(st));
        if matches!(
            store.overlay.get_untracked(),
            Some(ActiveOverlay::MediaStaging)
        ) {
            store.overlay.set(None);
        }
        merge_caption_into_composer_draft(store, scope, caption);
    });
}

/// Reopens the stashed desktop media staging session directly in the centered preview modal.
pub fn reopen_stashed_media_staging(
    store: ClientStore,
    scope: ComposerScope,
    focus_index: Option<usize>,
) {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    let Some(mut st) = store.stashed_media_staging.get_untracked() else {
        return;
    };
    if st.sending
        || !stashed_matches_active_scope(&st, scope, active_ch, active_thread)
        || st.items.is_empty()
    {
        return;
    }
    if let Some(idx) = focus_index {
        st.active_index = idx.min(st.items.len().saturating_sub(1));
    }
    batch(|| {
        store.stashed_media_staging.set(None);
        store.media_staging_caption.set(String::new());
        store.media_staging.set(Some(st));
        store.overlay.set(Some(ActiveOverlay::MediaStaging));
    });
}

pub fn remove_stashed_media_item(store: ClientStore, scope: ComposerScope, idx: usize) {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    let mut removed = None;
    let mut empty = false;
    store.stashed_media_staging.update(|opt| {
        if let Some(st) = opt.as_mut()
            && !st.sending
            && stashed_matches_active_scope(st, scope, active_ch, active_thread)
            && idx < st.items.len()
        {
            removed = Some(st.items.remove(idx));
            if st.items.is_empty() {
                empty = true;
            } else {
                st.active_index = st.active_index.min(st.items.len() - 1);
            }
        }
    });
    if let Some(r) = removed {
        cleanup_draft_resources(&r);
    }
    if empty {
        store.stashed_media_staging.set(None);
    }
}

pub fn discard_stashed_media_staging_for_scope(store: ClientStore, scope: ComposerScope) {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    let matches = store.stashed_media_staging.with_untracked(|opt| {
        opt.as_ref()
            .is_some_and(|st| stashed_matches_active_scope(st, scope, active_ch, active_thread))
    });
    if matches && let Some(prev) = store.stashed_media_staging.get_untracked() {
        store.stashed_media_staging.set(None);
        cleanup_staging_state_resources(&prev);
    }
}

pub fn discard_stashed_media_staging_for_channel(store: ClientStore, channel_id: Uuid) {
    let matches = store
        .stashed_media_staging
        .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.channel_id == channel_id));
    if matches && let Some(prev) = store.stashed_media_staging.get_untracked() {
        store.stashed_media_staging.set(None);
        cleanup_staging_state_resources(&prev);
    }
}

pub fn discard_stashed_media_staging_for_channel_or_roots(
    store: ClientStore,
    channel_id: Option<Uuid>,
    root_ids: &std::collections::HashSet<Uuid>,
) {
    if channel_id.is_none() && root_ids.is_empty() {
        return;
    }
    let matches = store.stashed_media_staging.with_untracked(|opt| {
        opt.as_ref().is_some_and(|st| {
            channel_id.is_some_and(|cid| st.channel_id == cid)
                || st.thread_root_id.is_some_and(|rid| root_ids.contains(&rid))
        })
    });
    if matches && let Some(prev) = store.stashed_media_staging.get_untracked() {
        store.stashed_media_staging.set(None);
        cleanup_staging_state_resources(&prev);
    }
}

pub fn discard_all_stashed_media_staging(store: ClientStore) {
    if let Some(prev) = store.stashed_media_staging.get_untracked() {
        store.stashed_media_staging.set(None);
        cleanup_staging_state_resources(&prev);
    }
}

pub fn has_stashed_media_for_scope(store: ClientStore, scope: ComposerScope) -> bool {
    let active_ch = store.active_channel_id.get();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get())
        .flatten();
    store.stashed_media_staging.with(|opt| {
        opt.as_ref().is_some_and(|st| {
            stashed_matches_active_scope(st, scope, active_ch, active_thread)
                && !st.items.is_empty()
        })
    })
}

pub fn is_stashed_media_sending_for_scope(store: ClientStore, scope: ComposerScope) -> bool {
    let active_ch = store.active_channel_id.get();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get())
        .flatten();
    store.stashed_media_staging.with(|opt| {
        opt.as_ref().is_some_and(|st| {
            st.sending
                && stashed_matches_active_scope(st, scope, active_ch, active_thread)
                && !st.items.is_empty()
        })
    })
}

pub fn is_stashed_media_sending_for_scope_untracked(
    store: ClientStore,
    scope: ComposerScope,
) -> bool {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    store.stashed_media_staging.with_untracked(|opt| {
        opt.as_ref().is_some_and(|st| {
            st.sending
                && stashed_matches_active_scope(st, scope, active_ch, active_thread)
                && !st.items.is_empty()
        })
    })
}

pub fn stashed_media_count_untracked(store: ClientStore, scope: ComposerScope) -> usize {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    store.stashed_media_staging.with_untracked(|opt| {
        opt.as_ref()
            .filter(|st| stashed_matches_active_scope(st, scope, active_ch, active_thread))
            .map_or(0, |st| st.items.len())
    })
}

/// Invoked from `try_send_composer` / `send_thread_reply` when the composer sends while
/// stashed desktop media items are waiting in the tray.
pub fn try_commit_stashed_media_for_scope(store: ClientStore, scope: ComposerScope) -> bool {
    let active_ch = store.active_channel_id.get_untracked();
    let active_thread = (scope == ComposerScope::Thread)
        .then(|| store.active_thread_root_id.get_untracked())
        .flatten();
    let Some(mut st) = store.stashed_media_staging.get_untracked() else {
        return false;
    };
    if !stashed_matches_active_scope(&st, scope, active_ch, active_thread) || st.items.is_empty() {
        return false;
    }
    if st.sending {
        store.show_uploading_wait_toast();
        return true;
    }
    if store.is_live_restoring_untracked() {
        store.toast_warn("errOfflineCached");
        return true;
    }
    if store.live_mode.get_untracked() && !store.is_live_connected_untracked() {
        store.show_toast(store.tr("toastCannotUploadOffline"), OpsToastTone::Warning);
        return true;
    }
    let Some(target) = AttachmentUploadTarget::capture_for_scope(store, scope) else {
        return false;
    };
    let max_bytes = store.effective_max_upload_bytes_untracked();
    if let Some(msg) = over_limit_message(store, &st, max_bytes) {
        store.show_toast(msg, OpsToastTone::Warning);
        reopen_stashed_media_staging(store, scope, None);
        return true;
    }
    st.sending = true;
    store.stashed_media_staging.update(|opt| {
        if let Some(cur) = opt.as_mut()
            && cur.session_id == st.session_id
        {
            cur.sending = true;
        }
    });
    commit_media_staging_state_async(store, st, target, String::new(), false);
    true
}

fn handle_staging_caption_paste(s: ClientStore, ev: &PasteEvent) {
    if ev.files.is_empty() && ev.uris.is_empty() && ev.too_large.is_empty() {
        return;
    }
    let Some((scope, busy)) = s
        .media_staging
        .with_untracked(|opt| opt.as_ref().map(|st| (st.scope, st.sending)))
    else {
        return;
    };
    if busy {
        return;
    }
    let pasted: Vec<crate::composer::PastedAttachmentInput<'_>> = ev
        .files
        .iter()
        .map(|f| crate::composer::PastedAttachmentInput {
            name: &f.name,
            mime: &f.mime,
            data: &f.data,
        })
        .collect();
    let too_large: Vec<(String, Option<u64>)> = ev
        .too_large
        .iter()
        .map(|f| (f.name.clone(), (f.len > 0).then_some(f.len)))
        .collect();
    crate::composer::handle_pasted_attachments_with_too_large(
        s, scope, &pasted, &ev.uris, &too_large,
    );
}

fn mutate_active_rotate_cw(s: ClientStore) {
    s.media_staging.update(|opt| {
        if let Some(st) = opt.as_mut()
            && !st.sending
            && !st.items.is_empty()
        {
            let i = st.active_index.min(st.items.len() - 1);
            if can_rotate_staged_media(&st.items[i]) {
                st.items[i].rotation_quarter_turns = (st.items[i].rotation_quarter_turns + 1) % 4;
            }
        }
    });
}

fn mutate_active_toggle_spoiler(s: ClientStore) {
    s.media_staging.update(|opt| {
        if let Some(st) = opt.as_mut()
            && !st.sending
            && !st.items.is_empty()
        {
            let i = st.active_index.min(st.items.len() - 1);
            st.items[i].is_spoiler = !st.items[i].is_spoiler;
        }
    });
}

fn mutate_remove_item_at(s: ClientStore, index: Option<usize>) {
    let mut removed = None;
    let mut became_empty = false;
    s.media_staging.update(|opt| {
        if let Some(st) = opt.as_mut()
            && !st.sending
            && !st.items.is_empty()
        {
            let i = index
                .unwrap_or(st.active_index)
                .min(st.items.len().saturating_sub(1));
            removed = Some(st.items.remove(i));
            if st.items.is_empty() {
                became_empty = true;
            } else {
                st.active_index = i.min(st.items.len() - 1);
            }
        }
    });
    if let Some(r) = removed {
        cleanup_draft_resources(&r);
    }
    if became_empty {
        dismiss_media_staging_and_cleanup(s);
    }
}

fn mutate_step_index(s: ClientStore, delta: isize) {
    s.media_staging.update(|opt| {
        if let Some(st) = opt.as_mut()
            && st.items.len() > 1
        {
            let len = st.items.len() as isize;
            st.active_index = ((st.active_index as isize + delta).rem_euclid(len)) as usize;
        }
    });
}

fn item_ext_upper(cur: &StagedMediaDraft) -> String {
    let ext = crate::attachments::file_extension_lower(&cur.name).to_ascii_uppercase();
    if ext.is_empty() {
        if cur.is_video {
            "MP4".into()
        } else {
            "IMG".into()
        }
    } else {
        ext
    }
}

fn item_format_and_dims(s: ClientStore, cur: &StagedMediaDraft) -> String {
    let ext = item_ext_upper(cur);
    if cur.is_video {
        let dur = cur
            .duration_secs
            .map(format_media_duration)
            .unwrap_or_else(|| s.tr("mediaStagingVideoBadge"));
        if let Some((w, h)) = cur.display_dimensions() {
            format!("{ext} · {dur} · {w}×{h}")
        } else {
            format!("{ext} · {dur}")
        }
    } else if let Some((w, h)) = cur.display_dimensions() {
        format!("{ext} · {w}×{h}")
    } else {
        ext
    }
}

// ============================================================================
// UI Overlays: MediaStaging (Mobile + Desktop), Camera Mode Sheet & Permission
// ============================================================================

pub fn overlay_media_staging(s: ClientStore, p: ViewportProfile) -> View {
    if s.viewport_flags_memo.get_untracked().is_compact_shell {
        overlay_media_staging_mobile(s, p)
    } else {
        overlay_media_staging_desktop(s, p)
    }
}

/// Mobile Pre-Send Media Review & Compression Sheet:
/// - Pure borderless obsidian stage (`P::video_stage_bg()`) paired with white OS status bar
/// - Destination-aware top bar (zero redundant `1 / 1` or duplicated size pill on single item)
/// - Balanced right actions (`Rotate 90°` + `···` more menu with Spoiler, Details, Remove)
/// - Dark-backed Tide Slate filmstrip selection ring (never blinding white on black)
/// - Compact `32px` Original capsule wrapped in `>= 44pt` hit target + one-tap over-limit recovery
fn overlay_media_staging_mobile(s: ClientStore, p: ViewportProfile) -> View {
    let caption_ref = element_ref();
    let caption_composing = signal(false);
    let clean_view = signal(false);
    let more_menu_open = signal(false);
    let mobile_drag_x_anim = animated_value(0.0_f32);
    let mobile_stage_bounds: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));
    let swipe_state: Stored<GallerySwipeState> = stored(GallerySwipeState::default());
    let pan_active: Stored<bool> = stored(false);
    let last_pan_end_ms: Stored<i64> = stored(0);
    let in_post_pan_guard = move || {
        let last = last_pan_end_ms.get();
        last > 0 && chrono::Utc::now().timestamp_millis().saturating_sub(last) < 260
    };

    let stage = view()
        .test_id("media-staging-overlay")
        .absolute()
        .inset_0()
        .bg(P::video_stage_bg())
        .flex_col()
        .pt(move || px(s.viewport_chrome_memo.get().safe_top.max(8.0)))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            let sb = s.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(if kb > 0.0 { kb } else { sb })
        });

    let top_bar = dynamic(move || {
        let _loc = s.locale.get();
        if clean_view.get() {
            return view().h(px(0.0)).into_element();
        }
        let st = s.media_staging.get();
        let (idx, total, sending, can_rotate, is_spoiler, dest_has_hash, dest_label) = match st {
            Some(ref st) if !st.items.is_empty() => {
                let i = st.active_index.min(st.items.len() - 1);
                let cur = &st.items[i];
                let (has_hash, dest) = resolve_staging_destination(s, st);
                (
                    i + 1,
                    st.items.len(),
                    st.sending,
                    can_rotate_staged_media(cur),
                    cur.is_spoiler,
                    has_hash,
                    dest,
                )
            }
            Some(ref st) => {
                let (has_hash, dest) = resolve_staging_destination(s, st);
                (0, 0, st.sending, false, false, has_hash, dest)
            }
            None => (0, 0, false, false, false, false, String::new()),
        };

        let back_btn = ui_pressable("media-staging-close-btn", move || {
            if !sending {
                more_menu_open.set(false);
                dismiss_media_staging_and_cleanup(s);
            }
        })
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::FULL))
        .bg(P::lightbox_circle_bg())
        .border_1()
        .border_color(P::lightbox_border())
        .items_center()
        .justify_center()
        .child(tide_icon(I::ChevronLeft, 19.0, P::lightbox_ink()));

        let center = if total == 0 {
            ui_col(2.0).flex_1().min_w(px(0.0)).items_center().child(
                ui_txt(
                    s.tr("mediaStagingPreparingTitle"),
                    14.0,
                    FontWeight::BOLD,
                    P::lightbox_ink(),
                )
                .truncate(),
            )
        } else if total == 1 {
            let pill_content = if dest_has_hash {
                ui_row(4.0)
                    .items_center()
                    .max_w_full()
                    .child(tide_icon(I::Hash, 12.5, P::lightbox_ink_muted()))
                    .child(
                        ui_txt(dest_label, 12.0, FontWeight::SEMIBOLD, P::lightbox_ink())
                            .truncate(),
                    )
            } else {
                ui_row(4.0).items_center().max_w_full().child(
                    ui_txt(dest_label, 12.0, FontWeight::SEMIBOLD, P::lightbox_ink()).truncate(),
                )
            };
            view()
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .justify_center()
                .child(
                    view()
                        .test_id("media-staging-dest-pill")
                        .max_w_full()
                        .px(px(10.0))
                        .py(px(5.0))
                        .rounded(px(R::FULL))
                        .bg(P::obsidian_sheet_card())
                        .border_1()
                        .border_color(P::obsidian_sheet_border())
                        .child(pill_content),
                )
        } else {
            let sub_dest = if dest_has_hash {
                format!("#{dest_label}")
            } else {
                dest_label
            };
            ui_col(1.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(
                    ui_txt(
                        format!("{idx} / {total}"),
                        14.0,
                        FontWeight::BOLD,
                        P::lightbox_ink(),
                    )
                    .tabular_nums(),
                )
                .child(
                    ui_txt(
                        s.tr_args("mediaStagingSendTo", &[("dest", &sub_dest)]),
                        11.0,
                        FontWeight::MEDIUM,
                        P::lightbox_ink_muted(),
                    )
                    .truncate(),
                )
        };

        let mut right_actions = ui_row(6.0).items_center().flex_shrink_0();
        if total > 0 && can_rotate {
            right_actions = right_actions.child(
                ui_pressable("media-staging-rotate-btn", move || {
                    more_menu_open.set(false);
                    mutate_active_rotate_cw(s);
                })
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::FULL))
                .bg(P::lightbox_circle_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::RotateCw, 16.5, P::lightbox_ink())),
            );
        }
        if total > 0 {
            let more_active = more_menu_open.get() || is_spoiler;
            right_actions = right_actions.child(
                ui_pressable("media-staging-more-btn", move || {
                    if !sending {
                        more_menu_open.update(|v| *v = !*v);
                    }
                })
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::FULL))
                .bg(if more_active {
                    P::obsidian_sheet_accent_bg()
                } else {
                    P::lightbox_circle_bg()
                })
                .border_1()
                .border_color(if more_active {
                    P::accent_border()
                } else {
                    P::lightbox_border()
                })
                .items_center()
                .justify_center()
                .child(tide_icon(
                    I::MoreHoriz,
                    17.0,
                    if more_active {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::lightbox_ink()
                    },
                )),
            );
        } else {
            right_actions = right_actions.child(view().w(px(44.0)).h(px(44.0)));
        }

        ui_row(8.0)
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .items_center()
            .justify_between()
            .child(back_btn)
            .child(center)
            .child(right_actions)
            .into_element()
    });

    // Anchored obsidian more-actions + on-demand telemetry popover (destructive item isolated)
    let more_popover = dynamic(move || {
        let _loc = s.locale.get();
        if !more_menu_open.get() || clean_view.get() {
            return view().into_element();
        }
        let Some(st) = s.media_staging.get() else {
            return view().into_element();
        };
        let Some(cur) = st
            .items
            .get(st.active_index.min(st.items.len().saturating_sub(1)))
        else {
            return view().into_element();
        };
        let is_spoiler = cur.is_spoiler;
        let file_name = cur.name.clone();
        let fmt_dims = item_format_and_dims(s, cur);
        let size_pair = format!(
            "{} -> {}",
            format_file_size(cur.original_size_bytes),
            format_file_size(cur.estimated_std_bytes)
        );

        let spoiler_row = ui_pressable("media-staging-spoiler-btn", move || {
            mutate_active_toggle_spoiler(s);
        })
        .w_full()
        .min_h(px(44.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .items_center()
                .child(tide_icon(I::EyeOff, 15.0, P::lightbox_ink()))
                .child(ui_txt(
                    s.tr("mediaStagingSpoilerAction"),
                    13.0,
                    FontWeight::MEDIUM,
                    P::lightbox_ink(),
                )),
        )
        .child(
            view()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(R::FULL))
                .bg(if is_spoiler {
                    P::obsidian_sheet_accent_bg()
                } else {
                    P::obsidian_sheet_card()
                })
                .child(ui_txt(
                    s.tr(if is_spoiler {
                        "mediaStagingSpoilerOn"
                    } else {
                        "mediaStagingSpoilerOff"
                    }),
                    11.0,
                    FontWeight::SEMIBOLD,
                    if is_spoiler {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::lightbox_ink_muted()
                    },
                )),
        );

        let meta_row = |k: String, v: String, mono: bool| {
            let mut val_txt = ui_txt(v, 11.0, FontWeight::MEDIUM, P::lightbox_ink_soft())
                .tabular_nums()
                .truncate();
            if mono {
                val_txt = val_txt.font_family(F::MONO);
            }
            ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(ui_txt(k, 11.0, FontWeight::NORMAL, P::lightbox_ink_muted()))
                .child(view().flex_1().min_w(px(0.0)).items_end().child(val_txt))
        };

        let meta_box = ui_col(5.0)
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .child(meta_row(s.tr("mediaStagingInfoFile"), file_name, true))
            .child(meta_row(s.tr("mediaStagingInfoFormat"), fmt_dims, true))
            .child(meta_row(s.tr("mediaStagingInfoSize"), size_pair, true));

        let remove_row = ui_pressable("media-staging-remove-btn", move || {
            more_menu_open.set(false);
            mutate_remove_item_at(s, None);
        })
        .w_full()
        .min_h(px(44.0))
        .px(px(10.0))
        .py(px(6.0))
        .rounded(px(8.0))
        .hover(|h| h.bg(P::obsidian_sheet_danger_bg()))
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .child(tide_icon(I::Trash, 15.0, P::obsidian_sheet_danger_fg()))
        .child(ui_txt(
            s.tr("mediaStagingRemoveTooltip"),
            13.0,
            FontWeight::SEMIBOLD,
            P::obsidian_sheet_danger_fg(),
        ));

        let sep = || {
            view()
                .w_full()
                .h(px(1.0))
                .my(px(4.0))
                .bg(P::obsidian_sheet_line())
        };

        let menu = ui_col(2.0)
            .test_id("media-staging-more-menu")
            .w(px(262.0))
            .p(px(6.0))
            .rounded(px(13.0))
            .bg(P::obsidian_sheet_bg())
            .border_1()
            .border_color(P::lightbox_border_strong())
            .shadow_lg()
            .on_press(|_: &()| {})
            .child(spoiler_row)
            .child(sep())
            .child(meta_box)
            .child(sep())
            .child(remove_row);

        view()
            .absolute()
            .inset_0()
            .on_press(move |_: &()| more_menu_open.set(false))
            .child(
                view()
                    .absolute()
                    .top(move || px(s.viewport_chrome_memo.get().safe_top.max(8.0) + 54.0))
                    .right(px(12.0))
                    .child(enter_popover(menu, p.reduce_motion)),
            )
            .into_element()
    });

    // Edge-to-edge pure obsidian preview canvas (NO heavy `#181E27` box or white frame!)
    let stage_w_untracked = move || -> f32 {
        let (bw, _) = mobile_stage_bounds.get_untracked();
        if bw > 1.0 {
            bw
        } else {
            s.viewport.with_untracked(|v| v.width.max(320.0))
        }
    };
    let slide_stride = move || -> f32 {
        let (bw, _) = mobile_stage_bounds.get();
        let w = if bw > 1.0 {
            bw
        } else {
            s.viewport.get().width.max(320.0)
        };
        w + GALLERY_SLIDE_GAP
    };
    let slide_stride_untracked = move || -> f32 { stage_w_untracked() + GALLERY_SLIDE_GAP };
    let render_staged_media_node = move |cur: &StagedMediaDraft, is_active: bool| -> View {
        let turns = cur.rotation_quarter_turns % 4;
        let rot_deg = (turns as f32) * 90.0;
        let mut media_box = view()
            .key(format!("staging-slide-{}-{}", cur.id, is_active as u8))
            .w_full()
            .h_full()
            .rounded(px(8.0))
            .overflow_hidden()
            .relative()
            .items_center()
            .justify_center();

        if let Some(ref uri) = cur.preview_uri {
            let rotated_wrap = if turns % 2 == 1 {
                // Swap inner (w, h) to (stage_h, stage_w) before 90°/270° rotation so
                // non-square portraits/landscapes fill the canvas with zero clipping.
                view()
                    .w(move || -> Length {
                        let (_, bh) = mobile_stage_bounds.get();
                        if bh > 16.0 {
                            Length::from(px((bh - 8.0).max(40.0)))
                        } else {
                            Length::from(relative(1.0))
                        }
                    })
                    .h(move || -> Length {
                        let (bw, _) = mobile_stage_bounds.get();
                        if bw > 16.0 {
                            Length::from(px((bw - 16.0).max(40.0)))
                        } else {
                            Length::from(relative(1.0))
                        }
                    })
                    .rotate(deg(rot_deg))
                    .items_center()
                    .justify_center()
                    .child(
                        image(uri.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Contain),
                    )
            } else {
                view()
                    .w_full()
                    .h_full()
                    .rotate(deg(rot_deg))
                    .items_center()
                    .justify_center()
                    .child(
                        image(uri.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Contain),
                    )
            };
            media_box = media_box.child(rotated_wrap);
        } else {
            let placeholder = ui_col(10.0)
                .items_center()
                .justify_center()
                .px(px(20.0))
                .child(tide_icon(
                    if cur.is_video { I::Video } else { I::Image },
                    36.0,
                    P::lightbox_ink_muted(),
                ))
                .child(
                    ui_txt(
                        cur.name.clone(),
                        13.0,
                        FontWeight::MEDIUM,
                        P::lightbox_ink_soft(),
                    )
                    .truncate(),
                );
            media_box = media_box.child(placeholder);
        }

        if cur.is_spoiler {
            let mut veil = view()
                .absolute()
                .inset_0()
                .bg(P::media_scrim_top())
                .backdrop_blur(px(22.0))
                .items_center()
                .justify_center()
                .child(
                    view()
                        .px(px(12.0))
                        .py(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(P::obsidian_sheet_bg())
                        .border_1()
                        .border_color(P::lightbox_border_strong())
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(tide_icon(I::EyeOff, 13.5, P::lightbox_ink()))
                                .child(ui_txt(
                                    s.tr("mediaStagingSpoilerPreviewBadge"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::lightbox_ink(),
                                )),
                        ),
                );
            if is_active {
                veil = veil.test_id("media-staging-spoiler-veil");
            }
            media_box = media_box.child(veil);
        }

        if cur.is_video && !cur.is_spoiler {
            let dur_lbl = cur
                .duration_secs
                .map(format_media_duration)
                .unwrap_or_else(|| s.tr("mediaStagingVideoBadge"));
            let play_badge = view()
                .absolute()
                .w(px(56.0))
                .h(px(56.0))
                .rounded(px(R::FULL))
                .bg(P::media_play_circle_bg())
                .border_1()
                .border_color(P::media_play_circle_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Play, 22.0, P::lightbox_ink()));
            let dur_chip = view()
                .absolute()
                .left(px(10.0))
                .bottom(px(10.0))
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .bg(P::media_badge_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .child(
                    ui_row(5.0)
                        .items_center()
                        .child(tide_icon(I::Video, 12.5, P::lightbox_ink()))
                        .child(
                            ui_txt(dur_lbl, 11.0, FontWeight::SEMIBOLD, P::lightbox_ink())
                                .font_family(F::MONO)
                                .tabular_nums(),
                        ),
                );
            media_box = media_box.child(play_badge).child(dur_chip);
        }

        media_box
    };

    let carousel_slides = dynamic(move || {
        let _loc = s.locale.get();
        let Some(st) = s.media_staging.get() else {
            return view().w_full().h_full().into_element();
        };
        if st.items.is_empty() {
            return view().w_full().h_full().into_element();
        }
        let active_i = st.active_index.min(st.items.len() - 1);
        let mut track = view()
            .w_full()
            .h_full()
            .relative()
            .items_center()
            .justify_center()
            .child(render_staged_media_node(&st.items[active_i], true));

        if let Some(prev_idx) = active_i.checked_sub(1) {
            track = track.child(
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .translate_x(move || px(-slide_stride()))
                    .child(render_staged_media_node(&st.items[prev_idx], false)),
            );
        }
        if active_i + 1 < st.items.len() {
            track = track.child(
                view()
                    .absolute()
                    .inset_0()
                    .pointer_events(PointerEvents::None)
                    .translate_x(move || px(slide_stride()))
                    .child(render_staged_media_node(&st.items[active_i + 1], false)),
            );
        }
        track.into_element()
    });

    let stage_chrome = dynamic(move || {
        let _loc = s.locale.get();
        let st = s.media_staging.get();
        let is_clean = clean_view.get();
        let mut layer = view()
            .absolute()
            .inset_0()
            .items_center()
            .justify_center()
            .pointer_events(PointerEvents::BoxNone);

        if let Some(ref st) = st {
            if !st.items.is_empty() {
                if st.items.len() > 1 && !is_clean {
                    let prev_btn = ui_pressable("media-staging-prev-btn", move || {
                        more_menu_open.set(false);
                        mobile_drag_x_anim.set(0.0);
                        mutate_step_index(s, -1);
                    })
                    .absolute()
                    .left(px(12.0))
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::FULL))
                    .bg(P::lightbox_circle_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ChevronLeft, 18.0, P::lightbox_ink()));

                    let next_btn = ui_pressable("media-staging-next-btn", move || {
                        more_menu_open.set(false);
                        mobile_drag_x_anim.set(0.0);
                        mutate_step_index(s, 1);
                    })
                    .absolute()
                    .right(px(12.0))
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::FULL))
                    .bg(P::lightbox_circle_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(
                        I::ChevronRight,
                        18.0,
                        P::lightbox_ink(),
                    ));

                    let active_i = st.active_index.min(st.items.len() - 1);
                    let mut dots_row = ui_row(5.0).items_center();
                    for i in 0..st.items.len() {
                        let act = i == active_i;
                        dots_row = dots_row.child(
                            view()
                                .w(px(if act { 14.0 } else { 5.0 }))
                                .h(px(5.0))
                                .rounded(px(R::FULL))
                                .bg(if act {
                                    P::lightbox_ink()
                                } else {
                                    P::lightbox_ink_disabled()
                                }),
                        );
                    }
                    let dots_pill = view()
                        .absolute()
                        .bottom(px(8.0))
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(R::FULL))
                        .bg(P::media_badge_bg())
                        .pointer_events(PointerEvents::None)
                        .child(dots_row);

                    layer = layer.child(prev_btn).child(next_btn).child(dots_pill);
                }

                if is_clean {
                    layer = layer.child(
                        view()
                            .absolute()
                            .bottom(px(24.0))
                            .px(px(12.0))
                            .py(px(5.0))
                            .rounded(px(R::FULL))
                            .bg(P::obsidian_sheet_bg())
                            .border_1()
                            .border_color(P::lightbox_border())
                            .pointer_events(PointerEvents::None)
                            .child(ui_txt(
                                s.tr("mediaStagingCleanViewHint"),
                                11.0,
                                FontWeight::MEDIUM,
                                P::lightbox_ink_soft(),
                            )),
                    );
                }
            }

            if let Some(ref prog) = st.preparing {
                let done_s = prog.completed.to_string();
                let total_s = prog.total.max(1).to_string();
                let sub_txt = if prog.current_name.is_empty() {
                    s.tr_args(
                        "mediaStagingPreparingProgress",
                        &[("done", &done_s), ("total", &total_s)],
                    )
                } else {
                    format!(
                        "{} · {}",
                        prog.current_name,
                        s.tr_args(
                            "mediaStagingPreparingProgress",
                            &[("done", &done_s), ("total", &total_s)],
                        )
                    )
                };
                let pct = (prog.fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
                let banner = view()
                    .test_id("media-staging-preparing-banner")
                    .absolute()
                    .top(px(10.0))
                    .left(px(16.0))
                    .right(px(16.0))
                    .px(px(12.0))
                    .py(px(9.0))
                    .rounded(px(R::FULL))
                    .bg(P::obsidian_sheet_bg())
                    .border_1()
                    .border_color(P::accent_border())
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .items_center()
                            .child(oarchat_progress_ring(
                                pct,
                                24.0,
                                P::accent(),
                                P::lightbox_border(),
                            ))
                            .child(
                                ui_col(1.5)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        ui_txt(
                                            s.tr("mediaStagingPreparingTitle"),
                                            12.0,
                                            FontWeight::SEMIBOLD,
                                            P::lightbox_ink(),
                                        )
                                        .truncate(),
                                    )
                                    .child(
                                        ui_txt(
                                            sub_txt,
                                            11.0,
                                            FontWeight::NORMAL,
                                            P::lightbox_ink_muted(),
                                        )
                                        .font_family(F::MONO)
                                        .tabular_nums()
                                        .truncate(),
                                    ),
                            ),
                    );
                layer = layer.child(banner);
            }
        }

        layer.into_element()
    });

    let gesture_stage = view()
        .test_id("media-staging-mobile-stage")
        .w_full()
        .h_full()
        .px(px(8.0))
        .py(px(4.0))
        .relative()
        .overflow_hidden()
        .items_center()
        .justify_center()
        .on_layout(move |b: &Bounds<Points>| {
            let (w, h) = (b.size.width.0, b.size.height.0);
            if w > 1.0 && h > 1.0 {
                let (pw, ph) = mobile_stage_bounds.get_untracked();
                if (pw - w).abs() > 0.5 || (ph - h).abs() > 0.5 {
                    mobile_stage_bounds.set((w, h));
                }
            }
        })
        .claim_touches(nsh_core::element::TouchClaim::on_pan(
            nsh_core::PanActivation::default(),
        ))
        .on_responder_grant(move |_: &nsh_core::element::ResponderEvent| {
            pan_active.replace(true);
            swipe_state.with(GallerySwipeState::reset);
            mobile_drag_x_anim.set(0.0);
        })
        .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
            pan_active.replace(true);
            if ev.gesture.active_touches >= 2 {
                swipe_state.with(GallerySwipeState::reset);
                mobile_drag_x_anim.set(0.0);
                return;
            }
            let (cur_idx, item_count) = s.media_staging.with_untracked(|opt| {
                opt.as_ref().map_or((0, 0), |st| {
                    let len = st.items.len();
                    (st.active_index.min(len.saturating_sub(1)), len)
                })
            });
            if item_count <= 1 {
                mobile_drag_x_anim.set(0.0);
                return;
            }
            let (dx, _) = swipe_state.with(|sw| {
                sw.update(
                    ev.gesture.delta.x.0,
                    ev.gesture.delta.y.0,
                    cur_idx,
                    item_count,
                    stage_w_untracked(),
                    false,
                )
            });
            mobile_drag_x_anim.set(dx);
        })
        .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
            pan_active.replace(false);
            last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
            let (cur_idx, item_count) = s.media_staging.with_untracked(|opt| {
                opt.as_ref().map_or((0, 0), |st| {
                    let len = st.items.len();
                    (st.active_index.min(len.saturating_sub(1)), len)
                })
            });
            let (release, final_drag_x) = swipe_state.with(|sw| {
                sw.finish(
                    ev.gesture.vx,
                    ev.gesture.vy,
                    cur_idx,
                    item_count,
                    stage_w_untracked(),
                    false,
                )
            });
            match release {
                GallerySwipeRelease::Step(delta) => {
                    more_menu_open.set(false);
                    mutate_step_index(s, delta);
                    if !s.reduce_motion_memo.get_untracked() {
                        let stride = slide_stride_untracked();
                        let start_x = final_drag_x + (delta as f32) * stride;
                        let vel = (start_x * ev.gesture.vx < 0.0)
                            .then(|| ev.gesture.vx.clamp(-2400.0, 2400.0));
                        mobile_drag_x_anim.set(start_x);
                        drop(mobile_drag_x_anim.spring(
                            0.0,
                            nsh_core::element::Spring {
                                velocity: vel,
                                ..nsh_core::element::Spring::new(260.0)
                            },
                        ));
                    } else {
                        mobile_drag_x_anim.set(0.0);
                    }
                }
                _ => {
                    if final_drag_x.abs() > 0.5 && !s.reduce_motion_memo.get_untracked() {
                        drop(mobile_drag_x_anim.spring(0.0, nsh_core::element::Spring::new(240.0)));
                    } else {
                        mobile_drag_x_anim.set(0.0);
                    }
                }
            }
        })
        .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
            pan_active.replace(false);
            last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
            swipe_state.with(GallerySwipeState::reset);
            mobile_drag_x_anim.set(0.0);
        })
        .child(
            view()
                .w_full()
                .h_full()
                .relative()
                .bind_translate_x(&mobile_drag_x_anim)
                .child(carousel_slides),
        )
        .child(stage_chrome);

    // Outer tap wrapper around child pan-gate stage so iOS `PanGate` / `set_js_responder`
    // and Android `Box::forwardTap` / `SetJsResponder` natively cancel tap when swiping.
    let canvas = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .relative()
        .on_press(move |_: &()| {
            if pan_active.get() || in_post_pan_guard() {
                return;
            }
            if more_menu_open.get_untracked() {
                more_menu_open.set(false);
            } else {
                clean_view.update(|v| *v = !*v);
            }
        })
        .child(gesture_stage);

    let dock = dynamic(move || {
        let _loc = s.locale.get();
        if clean_view.get() {
            return view().into_element();
        }
        let Some(st) = s.media_staging.get() else {
            return view().into_element();
        };
        let total = st.items.len();
        let remaining_slots = s.remaining_attachment_slots_untracked(st.scope);
        let can_add_more = total < remaining_slots && !st.sending;
        let orig_total: u64 = st.items.iter().map(|i| i.original_size_bytes).sum();
        let std_total: u64 = st.items.iter().map(|i| i.estimated_std_bytes).sum();
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let kb_open = keyboard_height().0 > 40.0;

        let mut col = ui_col(8.0).w_full();

        if !kb_open {
            let mut film_row = ui_row(8.0).items_center();
            for (idx, item) in st.items.iter().enumerate() {
                let is_active = idx == st.active_index.min(total.saturating_sub(1));
                let order_lbl = (idx + 1).to_string();
                let rot_deg = (item.rotation_quarter_turns as f32) * 90.0;
                let thumb_inner = if let Some(ref uri) = item.preview_uri {
                    view()
                        .w_full()
                        .h_full()
                        .rounded(px(6.0))
                        .overflow_hidden()
                        .relative()
                        .child(
                            view().w_full().h_full().rotate(deg(rot_deg)).child(
                                image(uri.clone())
                                    .w_full()
                                    .h_full()
                                    .object_fit(ResizeMode::Cover),
                            ),
                        )
                } else {
                    view()
                        .w_full()
                        .h_full()
                        .rounded(px(6.0))
                        .bg(P::video_poster_bg())
                        .items_center()
                        .justify_center()
                        .relative()
                        .child(tide_icon(
                            if item.is_video { I::Video } else { I::Image },
                            16.0,
                            P::lightbox_ink_muted(),
                        ))
                };
                let mut tile_inner = thumb_inner;
                if total > 1 {
                    let order_pill = view()
                        .absolute()
                        .left(px(3.0))
                        .top(px(3.0))
                        .w(px(15.0))
                        .h(px(15.0))
                        .rounded(px(R::FULL))
                        .bg(P::media_badge_bg())
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(order_lbl, 9.0, FontWeight::BOLD, P::lightbox_ink())
                                .tabular_nums(),
                        );
                    tile_inner = tile_inner.child(order_pill);
                }
                if item.is_video {
                    tile_inner = tile_inner.child(
                        view()
                            .absolute()
                            .right(px(3.0))
                            .bottom(px(3.0))
                            .px(px(3.0))
                            .py(px(1.0))
                            .rounded(px(4.0))
                            .bg(P::media_badge_bg())
                            .child(tide_icon(I::Play, 8.5, P::lightbox_ink())),
                    );
                }
                // Dark obsidian backing + crisp 2px Tide Slate ring (never blinding white on black!)
                let tile = ui_pressable(&format!("media-staging-film-{idx}"), move || {
                    more_menu_open.set(false);
                    s.media_staging.update(|opt| {
                        if let Some(st) = opt.as_mut() {
                            st.active_index = idx;
                        }
                    });
                })
                .key(format!("media-staging-item-{}", item.id))
                .w(px(46.0))
                .h(px(46.0))
                .p(px(2.0))
                .rounded(px(9.0))
                .bg(if is_active {
                    P::video_stage_bg()
                } else {
                    P::obsidian_sheet_card()
                })
                .border(px(if is_active { 2.0 } else { 1.0 }))
                .border_color(if is_active {
                    P::obsidian_sheet_accent_fg()
                } else {
                    P::obsidian_sheet_border()
                })
                .child(tile_inner);
                film_row = film_row.child(tile);
            }

            if can_add_more {
                let sid = st.session_id;
                let scope = st.scope;
                let rem = remaining_slots.saturating_sub(total);
                let add_btn = ui_pressable("media-staging-add-more-btn", move || {
                    more_menu_open.set(false);
                    trigger_add_more_for_staging(s, scope, sid, rem);
                })
                .key("media-staging-add-more")
                .w(px(46.0))
                .h(px(46.0))
                .rounded(px(9.0))
                .bg(P::obsidian_sheet_card())
                .border_1()
                .border_color(P::lightbox_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Plus, 18.0, P::lightbox_ink_soft()));
                film_row = film_row.child(add_btn);
            }

            let filmstrip = scroll()
                .horizontal()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .test_id("media-staging-filmstrip")
                .w_full()
                .child(film_row);
            col = col.child(filmstrip);
        }

        let is_orig = st.original_quality;
        // Slim 32px visual capsule wrapped inside a >= 44pt transparent touch hit area
        let orig_visual_pill = view()
            .h(px(32.0))
            .px(px(11.0))
            .rounded(px(R::FULL))
            .bg(if is_orig {
                P::obsidian_sheet_accent_bg()
            } else {
                P::obsidian_sheet_card()
            })
            .border_1()
            .border_color(if is_orig {
                P::accent_border()
            } else {
                P::obsidian_sheet_border()
            })
            .items_center()
            .justify_center()
            .child(
                ui_row(6.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(14.0))
                            .h(px(14.0))
                            .rounded(px(R::FULL))
                            .bg(if is_orig {
                                P::brand_surface()
                            } else {
                                P::transparent()
                            })
                            .border_1()
                            .border_color(if is_orig {
                                P::obsidian_sheet_accent_fg()
                            } else {
                                P::lightbox_ink_muted()
                            })
                            .items_center()
                            .justify_center()
                            .child(when(
                                move || is_orig,
                                move || tide_icon(I::Check, 9.5, P::on_brand()),
                            )),
                    )
                    .child(ui_txt(
                        s.tr("mediaStagingOriginalToggle"),
                        12.0,
                        FontWeight::SEMIBOLD,
                        if is_orig {
                            P::obsidian_sheet_accent_fg()
                        } else {
                            P::lightbox_ink()
                        },
                    )),
            );

        let orig_toggle = ui_pressable("media-staging-original-toggle", move || {
            s.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut()
                    && !st.sending
                {
                    st.original_quality = !st.original_quality;
                }
            });
        })
        .min_h(px(44.0))
        .items_center()
        .justify_center()
        .child(orig_visual_pill);

        let size_summary = if is_orig {
            let sz = format_file_size(orig_total);
            s.tr_args("mediaStagingOriginalSummary", &[("size", &sz)])
        } else {
            let sz = format_file_size(std_total);
            if let Some(pct) = format_savings_pct(orig_total, std_total) {
                let pct_s = pct.to_string();
                s.tr_args(
                    "mediaStagingStandardEstimate",
                    &[("size", &sz), ("pct", &pct_s)],
                )
            } else {
                s.tr_args("mediaStagingStandardCompact", &[("size", &sz)])
            }
        };

        let quality_row = ui_row(8.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(orig_toggle)
            .child(
                ui_txt(
                    size_summary,
                    11.0,
                    FontWeight::MEDIUM,
                    P::lightbox_ink_soft(),
                )
                .test_id("media-staging-size-summary")
                .tabular_nums()
                .truncate(),
            );

        let over_limit_msg = over_limit_message(s, &st, max_bytes);
        let has_over_limit = over_limit_msg.is_some();
        let over_limit_warn = when(
            move || has_over_limit,
            move || {
                let msg = over_limit_msg.clone().unwrap_or_default();
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(9.0))
                    .bg(P::obsidian_sheet_amber_bg())
                    .border_1()
                    .border_color(P::amber_border())
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(
                                ui_txt(msg, 11.0, FontWeight::MEDIUM, P::obsidian_sheet_amber_fg())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .line_height(px(16.0)),
                            )
                            .child(
                                ui_pressable("media-staging-switch-standard-btn", move || {
                                    s.media_staging.update(|opt| {
                                        if let Some(st) = opt.as_mut()
                                            && !st.sending
                                        {
                                            st.original_quality = false;
                                        }
                                    });
                                })
                                .flex_shrink_0()
                                .min_h(px(44.0))
                                .px(px(10.0))
                                .items_center()
                                .justify_center()
                                .rounded(px(7.0))
                                .bg(P::obsidian_sheet_card())
                                .border_1()
                                .border_color(P::amber_border())
                                .child(ui_txt(
                                    s.tr("mediaStagingSwitchToStandard"),
                                    11.0,
                                    FontWeight::SEMIBOLD,
                                    P::obsidian_sheet_amber_fg(),
                                )),
                            ),
                    )
            },
        );

        col.child(quality_row).child(over_limit_warn).into_element()
    });

    // Statically mounted caption `input()` OUTSIDE `dynamic(...)` so typing, CJK IME preedit,
    // toggling Original/Standard, or async preview loads NEVER remount the text field.
    let cap_ref = caption_ref;
    let cap_comp = caption_composing;
    let caption_input = view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(44.0))
        .px(px(14.0))
        .rounded(px(22.0))
        .bg(P::obsidian_sheet_card())
        .border_1()
        .border_color(P::lightbox_border())
        .items_center()
        .child(
            input()
                .test_id("media-staging-caption-input")
                .element_ref(&cap_ref)
                .w_full()
                .paste_max_size(move || s.effective_max_upload_bytes())
                .value(move || s.media_staging_caption.get())
                .text_size(px(14.0))
                .text_color(P::lightbox_ink())
                .placeholder(s.tr("mediaStagingCaptionPlaceholder"))
                .placeholder_color(P::lightbox_ink_muted().dark)
                .on_paste(move |ev: &PasteEvent| handle_staging_caption_paste(s, ev))
                .on_composition_change(move |c: &Composition| cap_comp.set(c.composing))
                .on_change(move |v: &str| {
                    s.media_staging_caption.set(v.to_string());
                })
                .on_submit(move |_: &str| {
                    if !cap_comp.get_untracked() {
                        cap_ref.commit_composition();
                        cap_comp.set(false);
                        commit_media_staging_send(s);
                    }
                }),
        );

    let cap_ref_btn = caption_ref;
    let send_btn = dynamic(move || {
        let _loc = s.locale.get();
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let (total, sending, preparing_active, over_limit) =
            s.media_staging.with(|opt| match opt {
                Some(st) => (
                    st.items.len(),
                    st.sending,
                    st.preparing.is_some(),
                    st.original_quality
                        && st.items.iter().any(|i| i.original_size_bytes > max_bytes),
                ),
                None => (0, false, false, false),
            });
        let send_lbl = if sending {
            s.tr("mediaStagingSending")
        } else if total <= 1 {
            s.tr("mediaStagingSendSingle")
        } else {
            let cnt = total.to_string();
            s.tr_args("mediaStagingSendCount", &[("count", &cnt)])
        };
        let can_send = total > 0 && !sending && !preparing_active && !over_limit;
        ui_pressable("media-staging-send-btn", move || {
            if can_send {
                cap_ref_btn.commit_composition();
                commit_media_staging_send(s);
            }
        })
        .min_h(px(44.0))
        .px(px(16.0))
        .rounded(px(22.0))
        .bg(if can_send {
            P::brand_surface()
        } else {
            P::obsidian_sheet_card()
        })
        .hover(move |st_h| {
            if can_send {
                st_h.bg(P::brand_surface_deep())
            } else {
                st_h
            }
        })
        .items_center()
        .justify_center()
        .child(
            ui_row(5.0)
                .items_center()
                .child(
                    ui_txt(
                        send_lbl,
                        14.0,
                        FontWeight::SEMIBOLD,
                        if can_send {
                            P::on_brand()
                        } else {
                            P::lightbox_ink_disabled()
                        },
                    )
                    .tabular_nums(),
                )
                .child(tide_icon(
                    I::ArrowUp,
                    15.0,
                    if can_send {
                        P::on_brand()
                    } else {
                        P::lightbox_ink_disabled()
                    },
                )),
        )
        .into_element()
    });

    let send_row = ui_row(8.0)
        .w_full()
        .items_center()
        .child(caption_input)
        .child(send_btn);

    let dock_shell = ui_col(6.0)
        .w_full()
        .px(px(12.0))
        .pt(move || px(if clean_view.get() { 0.0 } else { 8.0 }))
        .pb(move || px(if clean_view.get() { 0.0 } else { 10.0 }))
        .bg(move || {
            if clean_view.get() {
                P::transparent()
            } else {
                P::obsidian_sheet_bg()
            }
        })
        .border_t_1()
        .border_color(move || {
            if clean_view.get() {
                P::transparent()
            } else {
                P::lightbox_border()
            }
        })
        .child(dock)
        .child(
            view()
                .w_full()
                .h(move || {
                    if clean_view.get() {
                        px(0.0).into()
                    } else {
                        Length::Auto
                    }
                })
                .overflow_hidden()
                .child(send_row),
        );

    enter_surface_fade(
        stage
            .child(top_bar)
            .child(canvas)
            .child(dock_shell)
            .child(more_popover),
        p.reduce_motion,
    )
}

/// Desktop / Tablet Pre-Send Media Review & Compression Dialog (`748px` centered ceramic modal):
/// - Preserves underlying workspace channel context over soft `P::backdrop()`
/// - Inset dark matte stage (`P::video_stage_bg()`) with floating Rotate / Spoiler / 1:1 Zoom / Remove
/// - Ceramic filmstrip with `2px` Tide Slate selection ring (`P::selection_border()`)
/// - Segmented `Smart compress` / `Original` control + live savings badge + over-limit one-tap recovery
/// - Secondary `Keep in composer` button + single primary Tide Slate `Send` CTA (`⌘↵` / `Ctrl+↵`)
fn overlay_media_staging_desktop(s: ClientStore, p: ViewportProfile) -> View {
    let caption_ref = element_ref();
    let caption_composing = signal(false);
    let caption_focused = signal(false);
    let zoomed = signal(false);
    let desktop_stage_bounds: Signal<(f32, f32)> = signal((0.0_f32, 0.0_f32));

    let key_opts = KeyOptions {
        when: When::Always,
        ..Default::default()
    };
    let cap_ref_cmd = caption_ref;
    on_key_with("cmd+enter", key_opts, move |_| {
        cap_ref_cmd.commit_composition();
        commit_media_staging_send(s);
    });
    let cap_ref_ctrl = caption_ref;
    on_key_with("ctrl+enter", key_opts, move |_| {
        cap_ref_ctrl.commit_composition();
        commit_media_staging_send(s);
    });
    on_key_with("left", key_opts, move |_| {
        if !caption_focused.get_untracked() {
            zoomed.set(false);
            mutate_step_index(s, -1);
        }
    });
    on_key_with("right", key_opts, move |_| {
        if !caption_focused.get_untracked() {
            zoomed.set(false);
            mutate_step_index(s, 1);
        }
    });

    let header = dynamic(move || {
        let _loc = s.locale.get();
        let Some(st) = s.media_staging.get() else {
            return view().into_element();
        };
        let total = st.items.len();
        let remaining_slots = s.remaining_attachment_slots_untracked(st.scope);
        let can_add_more = total < remaining_slots && !st.sending;
        let (has_hash, dest_label) = resolve_staging_destination(s, &st);
        let title_str = if total > 1 {
            let cnt = total.to_string();
            s.tr_args("mediaStagingTitleCount", &[("count", &cnt)])
        } else {
            s.tr("mediaStagingTitleSingle")
        };

        let dest_pill = view()
            .test_id("media-staging-dest-pill")
            .px(px(9.0))
            .py(px(3.0))
            .rounded(px(R::FULL))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(when(
                        move || has_hash,
                        move || tide_icon(I::Hash, 11.5, P::ink3()),
                    ))
                    .child(ui_txt(dest_label, 12.0, FontWeight::MEDIUM, P::ink2()).truncate()),
            );

        let mut right = ui_row(6.0).items_center();
        if can_add_more {
            let sid = st.session_id;
            let scope = st.scope;
            let rem = remaining_slots.saturating_sub(total);
            right = right.child(
                ui_pressable("media-staging-add-more-top-btn", move || {
                    trigger_add_more_for_staging(s, scope, sid, rem);
                })
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|h| h.bg(P::subtle()))
                .items_center()
                .justify_center()
                .child(
                    ui_row(5.0)
                        .items_center()
                        .child(tide_icon(I::Plus, 13.0, P::ink2()))
                        .child(ui_txt(
                            s.tr("mediaStagingAddMoreBtn"),
                            12.0,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )),
                ),
            );
        }
        let sending = st.sending;
        right = right.child(
            ui_pressable("media-staging-close-btn", move || {
                if !sending {
                    dismiss_media_staging_and_cleanup(s);
                }
            })
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(R::SM))
            .hover(|h| h.bg(P::subtle()))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 16.0, P::ink2())),
        );

        ui_row(10.0)
            .w_full()
            .h(px(52.0))
            .px(px(16.0))
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_row(9.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(ui_txt(title_str, 15.0, FontWeight::SEMIBOLD, P::ink()).tabular_nums())
                    .child(dest_pill),
            )
            .child(right)
            .into_element()
    });

    let stage_and_controls = dynamic(move || {
        let _loc = s.locale.get();
        let Some(st) = s.media_staging.get() else {
            return view().into_element();
        };
        let total = st.items.len();
        let active_idx = st.active_index.min(total.saturating_sub(1));
        let cur_opt = st.items.get(active_idx);
        let remaining_slots = s.remaining_attachment_slots_untracked(st.scope);
        let can_add_more = total < remaining_slots && !st.sending;
        let orig_total: u64 = st.items.iter().map(|i| i.original_size_bytes).sum();
        let std_total: u64 = st.items.iter().map(|i| i.estimated_std_bytes).sum();
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let has_video = st.items.iter().any(|i| i.is_video);
        let is_zoomed = zoomed.get();

        // Inset dark matte stage inside ceramic dialog
        let mut matte = view()
            .w_full()
            .h(px(320.0))
            .rounded(px(R::MD))
            .bg(P::video_stage_bg())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .relative()
            .items_center()
            .justify_center()
            .on_layout(move |b: &Bounds<Points>| {
                let (w, h) = (b.size.width.0, b.size.height.0);
                if w > 1.0 && h > 1.0 {
                    let (pw, ph) = desktop_stage_bounds.get_untracked();
                    if (pw - w).abs() > 0.5 || (ph - h).abs() > 0.5 {
                        desktop_stage_bounds.set((w, h));
                    }
                }
            });

        if let Some(cur) = cur_opt {
            let turns = cur.rotation_quarter_turns % 4;
            let rot_deg = (turns as f32) * 90.0;
            let is_video = cur.is_video;
            let is_spoiler = cur.is_spoiler;

            if let Some(ref uri) = cur.preview_uri {
                let mut img_wrap = if turns % 2 == 1 {
                    // Swap inner (w, h) to (stage_h, stage_w) before 90°/270° rotation so
                    // images never get cropped by the matte's overflow_hidden bounds.
                    view()
                        .w(move || {
                            let (_, bh) = desktop_stage_bounds.get();
                            if bh > 20.0 {
                                px((bh - 16.0).max(40.0))
                            } else {
                                px(304.0)
                            }
                        })
                        .h(move || {
                            let (bw, _) = desktop_stage_bounds.get();
                            if bw > 20.0 {
                                px((bw - 16.0).max(40.0))
                            } else {
                                px(680.0)
                            }
                        })
                        .rotate(deg(rot_deg))
                        .items_center()
                        .justify_center()
                        .child(
                            image(uri.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ResizeMode::Contain),
                        )
                } else {
                    view()
                        .w_full()
                        .h_full()
                        .p(px(8.0))
                        .rotate(deg(rot_deg))
                        .items_center()
                        .justify_center()
                        .child(
                            image(uri.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ResizeMode::Contain),
                        )
                };
                if is_zoomed && !is_video {
                    img_wrap = img_wrap.scale(1.45);
                }
                matte = matte.child(
                    view()
                        .w_full()
                        .h_full()
                        .items_center()
                        .justify_center()
                        .on_press(move |_: &()| {
                            if !is_video {
                                zoomed.update(|z| *z = !*z);
                            }
                        })
                        .child(img_wrap),
                );
            } else {
                matte = matte.child(
                    ui_col(10.0)
                        .items_center()
                        .justify_center()
                        .px(px(20.0))
                        .child(tide_icon(
                            if is_video { I::Video } else { I::Image },
                            34.0,
                            P::lightbox_ink_muted(),
                        ))
                        .child(
                            ui_txt(
                                cur.name.clone(),
                                13.0,
                                FontWeight::MEDIUM,
                                P::lightbox_ink_soft(),
                            )
                            .truncate(),
                        ),
                );
            }

            if is_spoiler {
                matte = matte.child(
                    view()
                        .test_id("media-staging-spoiler-veil")
                        .absolute()
                        .inset_0()
                        .bg(P::media_scrim_top())
                        .backdrop_blur(px(22.0))
                        .items_center()
                        .justify_center()
                        .child(
                            view()
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(R::FULL))
                                .bg(P::obsidian_sheet_bg())
                                .border_1()
                                .border_color(P::lightbox_border_strong())
                                .child(
                                    ui_row(6.0)
                                        .items_center()
                                        .child(tide_icon(I::EyeOff, 13.5, P::lightbox_ink()))
                                        .child(ui_txt(
                                            s.tr("mediaStagingSpoilerPreviewBadge"),
                                            12.0,
                                            FontWeight::SEMIBOLD,
                                            P::lightbox_ink(),
                                        )),
                                ),
                        ),
                );
            }

            if is_video && !is_spoiler {
                matte = matte.child(
                    view()
                        .absolute()
                        .w(px(54.0))
                        .h(px(54.0))
                        .rounded(px(R::FULL))
                        .bg(P::media_play_circle_bg())
                        .border_1()
                        .border_color(P::media_play_circle_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Play, 22.0, P::lightbox_ink())),
                );
            }

            if total > 1 {
                matte = matte.child(
                    view()
                        .absolute()
                        .top(px(10.0))
                        .left(px(10.0))
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded(px(R::FULL))
                        .bg(P::obsidian_sheet_bg())
                        .border_1()
                        .border_color(P::lightbox_border())
                        .child(
                            ui_txt(
                                format!("{} / {total}", active_idx + 1),
                                11.0,
                                FontWeight::SEMIBOLD,
                                P::lightbox_ink(),
                            )
                            .tabular_nums(),
                        ),
                );
            }

            // Floating top-right stage mini toolbar (Rotate, Spoiler, Zoom | Remove)
            let mut tools = ui_row(4.0)
                .items_center()
                .p(px(4.0))
                .rounded(px(R::MD))
                .bg(P::obsidian_sheet_bg())
                .border_1()
                .border_color(P::lightbox_border());

            if can_rotate_staged_media(cur) {
                tools = tools.child(
                    ui_pressable("media-staging-rotate-btn", move || {
                        mutate_active_rotate_cw(s);
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(s.t("mediaStagingRotateTooltip")))
                    .child(tide_icon(
                        I::RotateCw,
                        15.0,
                        P::lightbox_ink_soft(),
                    )),
                );
            }

            tools = tools.child(
                ui_pressable("media-staging-spoiler-btn", move || {
                    mutate_active_toggle_spoiler(s);
                })
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(7.0))
                .bg(if is_spoiler {
                    P::obsidian_sheet_accent_bg()
                } else {
                    P::transparent()
                })
                .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
                .items_center()
                .justify_center()
                .tooltip(oarchat_tooltip(s.t("mediaStagingSpoilerAction")))
                .child(tide_icon(
                    I::EyeOff,
                    15.0,
                    if is_spoiler {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::lightbox_ink_soft()
                    },
                )),
            );

            if !is_video {
                tools = tools.child(
                    ui_pressable("media-staging-zoom-btn", move || {
                        zoomed.update(|z| *z = !*z);
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .bg(if is_zoomed {
                        P::obsidian_sheet_accent_bg()
                    } else {
                        P::transparent()
                    })
                    .hover(|h| h.bg(P::obsidian_sheet_card_hover()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(s.t("mediaStagingZoomTooltip")))
                    .child(tide_icon(
                        I::Maximize2,
                        14.5,
                        if is_zoomed {
                            P::obsidian_sheet_accent_fg()
                        } else {
                            P::lightbox_ink_soft()
                        },
                    )),
                );
            }

            tools = tools
                .child(
                    view()
                        .w(px(1.0))
                        .h(px(16.0))
                        .mx(px(2.0))
                        .bg(P::obsidian_sheet_line()),
                )
                .child(
                    ui_pressable("media-staging-remove-btn", move || {
                        zoomed.set(false);
                        mutate_remove_item_at(s, None);
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .hover(|h| h.bg(P::obsidian_sheet_danger_bg()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(s.t("mediaStagingRemoveTooltip")))
                    .child(tide_icon(
                        I::Trash,
                        15.0,
                        P::obsidian_sheet_danger_fg(),
                    )),
                );

            matte = matte.child(view().absolute().top(px(10.0)).right(px(10.0)).child(tools));

            // Quiet bottom-left file & dimension telemetry inside stage
            let meta_line = format!("{} · {}", cur.name, item_format_and_dims(s, cur));
            matte = matte.child(
                view()
                    .absolute()
                    .left(px(10.0))
                    .bottom(px(10.0))
                    .max_w(px(420.0))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(7.0))
                    .bg(P::obsidian_sheet_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .child(
                        ui_txt(meta_line, 11.0, FontWeight::MEDIUM, P::lightbox_ink_soft())
                            .font_family(F::MONO)
                            .tabular_nums()
                            .truncate(),
                    ),
            );

            if total > 1 {
                let prev_btn = ui_pressable("media-staging-prev-btn", move || {
                    zoomed.set(false);
                    mutate_step_index(s, -1);
                })
                .absolute()
                .left(px(12.0))
                .w(px(36.0))
                .h(px(36.0))
                .rounded(px(R::FULL))
                .bg(P::lightbox_circle_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .hover(|h| h.bg(P::lightbox_circle_hover()))
                .items_center()
                .justify_center()
                .child(tide_icon(I::ChevronLeft, 18.0, P::lightbox_ink()));

                let next_btn = ui_pressable("media-staging-next-btn", move || {
                    zoomed.set(false);
                    mutate_step_index(s, 1);
                })
                .absolute()
                .right(px(12.0))
                .w(px(36.0))
                .h(px(36.0))
                .rounded(px(R::FULL))
                .bg(P::lightbox_circle_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .hover(|h| h.bg(P::lightbox_circle_hover()))
                .items_center()
                .justify_center()
                .child(tide_icon(I::ChevronRight, 18.0, P::lightbox_ink()));

                matte = matte.child(prev_btn).child(next_btn);
            }
        }

        if let Some(ref prog) = st.preparing {
            let done_s = prog.completed.to_string();
            let total_s = prog.total.max(1).to_string();
            let pct = (prog.fraction.clamp(0.0, 1.0) * 100.0).round() as u8;
            matte = matte.child(
                view()
                    .test_id("media-staging-preparing-banner")
                    .absolute()
                    .top(px(12.0))
                    .px(px(12.0))
                    .py(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(P::obsidian_sheet_bg())
                    .border_1()
                    .border_color(P::accent_border())
                    .child(
                        ui_row(8.0)
                            .items_center()
                            .child(oarchat_progress_ring(
                                pct,
                                18.0,
                                P::accent(),
                                P::lightbox_border(),
                            ))
                            .child(
                                ui_txt(
                                    s.tr_args(
                                        "mediaStagingPreparingProgress",
                                        &[("done", &done_s), ("total", &total_s)],
                                    ),
                                    12.0,
                                    FontWeight::MEDIUM,
                                    P::lightbox_ink(),
                                )
                                .tabular_nums(),
                            ),
                    ),
            );
        }

        // Ceramic Filmstrip (Quiet Precision §5: surface + 2px selection_border)
        let mut film_row = ui_row(8.0).items_center();
        for (idx, item) in st.items.iter().enumerate() {
            let is_active = idx == active_idx;
            let rot_deg = (item.rotation_quarter_turns as f32) * 90.0;
            let thumb_inner = if let Some(ref uri) = item.preview_uri {
                view()
                    .w_full()
                    .h_full()
                    .rounded(px(7.0))
                    .overflow_hidden()
                    .relative()
                    .child(
                        view().w_full().h_full().rotate(deg(rot_deg)).child(
                            image(uri.clone())
                                .w_full()
                                .h_full()
                                .object_fit(ResizeMode::Cover),
                        ),
                    )
            } else {
                view()
                    .w_full()
                    .h_full()
                    .rounded(px(7.0))
                    .bg(P::video_poster_bg())
                    .items_center()
                    .justify_center()
                    .relative()
                    .child(tide_icon(
                        if item.is_video { I::Video } else { I::Image },
                        18.0,
                        P::lightbox_ink_muted(),
                    ))
            };
            let mut inner = thumb_inner;
            if total > 1 {
                inner = inner.child(
                    view()
                        .absolute()
                        .left(px(3.0))
                        .top(px(3.0))
                        .w(px(16.0))
                        .h(px(16.0))
                        .rounded(px(R::FULL))
                        .bg(P::media_badge_bg())
                        .items_center()
                        .justify_center()
                        .child(
                            ui_txt(
                                (idx + 1).to_string(),
                                11.0,
                                FontWeight::BOLD,
                                P::lightbox_ink(),
                            )
                            .tabular_nums(),
                        ),
                );
            }
            if item.is_video {
                inner = inner.child(
                    view()
                        .absolute()
                        .right(px(3.0))
                        .bottom(px(3.0))
                        .px(px(3.0))
                        .py(px(1.0))
                        .rounded(px(4.0))
                        .bg(P::media_badge_bg())
                        .child(tide_icon(I::Play, 9.0, P::lightbox_ink())),
                );
            }
            let sending_tile = st.sending;
            let tile_hov = signal(false);
            let tile_main = ui_pressable(&format!("media-staging-film-{idx}"), move || {
                zoomed.set(false);
                s.media_staging.update(|opt| {
                    if let Some(st) = opt.as_mut() {
                        st.active_index = idx;
                    }
                });
            })
            .w(px(52.0))
            .h(px(52.0))
            .p(px(2.0))
            .rounded(px(R::MD))
            .bg(if is_active { P::surface() } else { P::subtle() })
            .border(px(if is_active { 2.0 } else { 1.0 }))
            .border_color(if is_active {
                P::selection_border()
            } else {
                P::line_strong()
            })
            .child(inner);

            let tile_wrap = view()
                .key(format!("media-staging-item-{}", item.id))
                .relative()
                .pt(px(5.0))
                .pr(px(5.0))
                .on_mouse_enter(move |_: &MouseEvent| tile_hov.set(true))
                .on_mouse_leave(move |_: &MouseEvent| tile_hov.set(false))
                .child(tile_main)
                .child(when(
                    move || tile_hov.get() && !sending_tile,
                    move || {
                        ui_pressable(&format!("media-staging-film-remove-{idx}"), move || {
                            zoomed.set(false);
                            mutate_remove_item_at(s, Some(idx));
                        })
                        .absolute()
                        .top(px(0.0))
                        .right(px(0.0))
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(R::FULL))
                        .bg(P::ink())
                        .border(px(1.5))
                        .border_color(P::surface())
                        .items_center()
                        .justify_center()
                        .tooltip(oarchat_tooltip(s.t("mediaStagingRemoveTooltip")))
                        .child(tide_icon(I::Close, 10.0, P::on_ink()))
                    },
                ));
            film_row = film_row.child(tile_wrap);
        }

        if can_add_more {
            let sid = st.session_id;
            let scope = st.scope;
            let rem = remaining_slots.saturating_sub(total);
            film_row = film_row.child(
                view().key("media-staging-add-more").pt(px(5.0)).child(
                    ui_pressable("media-staging-add-more-btn", move || {
                        trigger_add_more_for_staging(s, scope, sid, rem);
                    })
                    .w(px(52.0))
                    .h(px(52.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line_strong())
                    .hover(|h| h.bg(P::accent_soft()).border_color(P::accent_border()))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(s.t("mediaStagingAddMoreTooltip")))
                    .child(tide_icon(I::Plus, 18.0, P::ink3())),
                ),
            );
        }

        let filmstrip = scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .test_id("media-staging-filmstrip")
            .w_full()
            .child(film_row);

        // Quality Segmented Bar
        let is_orig = st.original_quality;
        let seg_std = ui_pressable("media-staging-standard-mode-btn", move || {
            s.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut()
                    && !st.sending
                {
                    st.original_quality = false;
                }
            });
        })
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(R::XS))
        .bg(if !is_orig {
            P::active_pill()
        } else {
            P::transparent()
        })
        .items_center()
        .justify_center()
        .child(ui_txt(
            s.tr("mediaStagingStandardMode"),
            12.0,
            if !is_orig {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if !is_orig { P::ink() } else { P::ink2() },
        ));

        let seg_orig = ui_pressable("media-staging-original-toggle", move || {
            s.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut()
                    && !st.sending
                {
                    st.original_quality = true;
                }
            });
        })
        .h(px(26.0))
        .px(px(10.0))
        .rounded(px(R::XS))
        .bg(if is_orig {
            P::active_pill()
        } else {
            P::transparent()
        })
        .items_center()
        .justify_center()
        .child(ui_txt(
            s.tr("mediaStagingOriginalMode"),
            12.0,
            if is_orig {
                FontWeight::SEMIBOLD
            } else {
                FontWeight::MEDIUM
            },
            if is_orig { P::ink() } else { P::ink2() },
        ));

        let quality_seg = ui_row(2.0)
            .p(px(2.0))
            .rounded(px(R::SM))
            .bg(P::well())
            .border_1()
            .border_color(P::line())
            .child(seg_std)
            .child(seg_orig);

        let mut size_group = ui_row(6.0).items_center();
        if is_orig {
            let sz = format_file_size(orig_total);
            size_group = size_group.child(
                ui_txt(
                    s.tr_args("mediaStagingOriginalSummary", &[("size", &sz)]),
                    12.0,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )
                .test_id("media-staging-size-summary")
                .tabular_nums(),
            );
        } else {
            let sz = format_file_size(std_total);
            size_group = size_group.child(
                ui_txt(
                    s.tr_args("mediaStagingStandardCompact", &[("size", &sz)]),
                    12.0,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )
                .test_id("media-staging-size-summary")
                .tabular_nums(),
            );
            if let Some(pct) = format_savings_pct(orig_total, std_total) {
                let pct_s = pct.to_string();
                size_group = size_group.child(
                    view()
                        .px(px(7.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::green_soft())
                        .border_1()
                        .border_color(P::green_border())
                        .child(
                            ui_txt(
                                s.tr_args("mediaStagingSavedBadge", &[("pct", &pct_s)]),
                                11.0,
                                FontWeight::SEMIBOLD,
                                P::green_text(),
                            )
                            .tabular_nums(),
                        ),
                );
            }
        }

        let spec_hint = s.tr(if is_orig {
            "mediaStagingSpecOriginal"
        } else if has_video {
            "mediaStagingSpecMixed"
        } else {
            "mediaStagingSpecPhotos"
        });

        let quality_bar = ui_row(10.0)
            .w_full()
            .px(px(11.0))
            .py(px(7.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_row(10.0)
                    .items_center()
                    .child(quality_seg)
                    .child(size_group),
            )
            .child(
                ui_txt(spec_hint, 11.0, FontWeight::NORMAL, P::ink3())
                    .font_family(F::MONO)
                    .truncate(),
            );

        let over_limit_msg = over_limit_message(s, &st, max_bytes);
        let has_over_limit = over_limit_msg.is_some();
        let over_limit_warn = when(
            move || has_over_limit,
            move || {
                let msg = over_limit_msg.clone().unwrap_or_default();
                ui_row(10.0)
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(9.0))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .items_center()
                    .justify_between()
                    .child(
                        ui_txt(msg, 12.0, FontWeight::MEDIUM, P::amber_text())
                            .flex_1()
                            .min_w(px(0.0)),
                    )
                    .child(
                        ui_pressable("media-staging-switch-standard-btn", move || {
                            s.media_staging.update(|opt| {
                                if let Some(st) = opt.as_mut()
                                    && !st.sending
                                {
                                    st.original_quality = false;
                                }
                            });
                        })
                        .flex_shrink_0()
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(R::XS))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::amber_border())
                        .child(ui_txt(
                            s.tr("mediaStagingSwitchToStandard"),
                            11.0,
                            FontWeight::SEMIBOLD,
                            P::amber_text(),
                        )),
                    )
            },
        );

        ui_col(10.0)
            .w_full()
            .child(matte)
            .child(filmstrip)
            .child(quality_bar)
            .child(over_limit_warn)
            .into_element()
    });

    // Statically mounted desktop caption input OUTSIDE `dynamic(...)` so typing never remounts
    let cap_ref = caption_ref;
    let cap_comp = caption_composing;
    let caption_box = view()
        .w_full()
        .min_h(px(42.0))
        .px(px(12.0))
        .rounded(px(R::MD))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(P::line_strong())
        .items_center()
        .child(
            input()
                .test_id("media-staging-caption-input")
                .element_ref(&cap_ref)
                .w_full()
                .paste_max_size(move || s.effective_max_upload_bytes())
                .value(move || s.media_staging_caption.get())
                .text_size(px(13.0))
                .text_color(P::ink())
                .placeholder(s.tr("mediaStagingDesktopCaptionPlaceholder"))
                .on_focus(move |_: &()| caption_focused.set(true))
                .on_blur(move |_: &()| caption_focused.set(false))
                .on_paste(move |ev: &PasteEvent| handle_staging_caption_paste(s, ev))
                .on_composition_change(move |c: &Composition| cap_comp.set(c.composing))
                .on_change(move |v: &str| {
                    s.media_staging_caption.set(v.to_string());
                })
                .on_submit(move |_: &str| {
                    if !cap_comp.get_untracked() {
                        cap_ref.commit_composition();
                        cap_comp.set(false);
                        commit_media_staging_send(s);
                    }
                }),
        );

    let keycap = |k: &'static str| {
        view()
            .px(px(5.0))
            .py(px(1.5))
            .rounded(px(5.0))
            .bg(P::keycap_bg())
            .border_1()
            .border_color(P::line_strong())
            .child(ui_txt(k, 11.0, FontWeight::SEMIBOLD, P::ink2()).font_family(F::MONO))
    };

    let cap_ref_stash = caption_ref;
    let cap_ref_send = caption_ref;
    let footer = dynamic(move || {
        let _loc = s.locale.get();
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let (total, sending, preparing_active, over_limit) =
            s.media_staging.with(|opt| match opt {
                Some(st) => (
                    st.items.len(),
                    st.sending,
                    st.preparing.is_some(),
                    st.original_quality
                        && st.items.iter().any(|i| i.original_size_bytes > max_bytes),
                ),
                None => (0, false, false, false),
            });
        let can_act = total > 0 && !sending && !preparing_active && !over_limit;
        let send_lbl = if sending {
            s.tr("mediaStagingSending")
        } else if total <= 1 {
            s.tr("mediaStagingSendSingle")
        } else {
            let cnt = total.to_string();
            s.tr_args("mediaStagingSendCount", &[("count", &cnt)])
        };
        let send_shortcut =
            if nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos")) {
                "⌘↵"
            } else {
                "Ctrl+↵"
            };

        let hints = ui_row(10.0)
            .items_center()
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(keycap("←"))
                    .child(keycap("→"))
                    .child(ui_txt(
                        s.tr("mediaStagingKbdNavigate"),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            )
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(keycap(send_shortcut))
                    .child(ui_txt(
                        s.tr("mediaStagingKbdSend"),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            )
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(keycap("Esc"))
                    .child(ui_txt(
                        s.tr("mediaStagingKbdCancel"),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
            );

        let stash_btn = ui_pressable("media-staging-stash-btn", move || {
            if can_act {
                cap_ref_stash.commit_composition();
                stash_media_staging_to_composer(s);
            }
        })
        .h(px(36.0))
        .px(px(13.0))
        .rounded(px(9.0))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .hover(move |h| if can_act { h.bg(P::subtle()) } else { h })
        .items_center()
        .justify_center()
        .child(ui_txt(
            s.tr("mediaStagingStashBtn"),
            13.0,
            FontWeight::MEDIUM,
            if can_act { P::ink2() } else { P::ink4() },
        ));

        let send_btn = ui_pressable("media-staging-send-btn", move || {
            if can_act {
                cap_ref_send.commit_composition();
                commit_media_staging_send(s);
            }
        })
        .h(px(36.0))
        .px(px(16.0))
        .rounded(px(9.0))
        .bg(if can_act {
            P::brand_surface()
        } else {
            P::well()
        })
        .hover(move |h| {
            if can_act {
                h.bg(P::brand_surface_deep())
            } else {
                h
            }
        })
        .items_center()
        .justify_center()
        .child(
            ui_row(6.0)
                .items_center()
                .child(
                    ui_txt(
                        send_lbl,
                        13.0,
                        FontWeight::SEMIBOLD,
                        if can_act { P::on_brand() } else { P::ink3() },
                    )
                    .tabular_nums(),
                )
                .child(tide_icon(
                    I::ArrowUp,
                    14.0,
                    if can_act { P::on_brand() } else { P::ink3() },
                )),
        );

        ui_row(10.0)
            .w_full()
            .px(px(16.0))
            .py(px(11.0))
            .bg(P::dialog_footer_bg())
            .border_t_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(hints)
            .child(ui_row(8.0).items_center().child(stash_btn).child(send_btn))
            .into_element()
    });

    let dialog_body = ui_col(10.0)
        .w_full()
        .px(px(16.0))
        .pt(px(14.0))
        .pb(px(12.0))
        .child(stage_and_controls)
        .child(caption_box);

    let dialog = ui_col(0.0)
        .test_id("media-staging-desktop-dialog")
        .w_full()
        .max_w(px(748.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_xl()
        .overflow_hidden()
        .on_press(|_: &()| {})
        .child(header)
        .child(dialog_body)
        .child(footer);

    view()
        .test_id("media-staging-overlay")
        .absolute()
        .inset_0()
        .items_center()
        .justify_center()
        .p(px(20.0))
        .on_file_drop(move |ev: &FileDropEvent| {
            let Some((scope, busy)) = s
                .media_staging
                .with_untracked(|opt| opt.as_ref().map(|st| (st.scope, st.sending)))
            else {
                return;
            };
            if !busy {
                crate::composer::handle_file_drop_for_scope(s, scope, ev);
            }
        })
        .on_press(move |_: &()| {
            let busy = s
                .media_staging
                .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.sending));
            if !busy {
                dismiss_media_staging_and_cleanup(s);
            }
        })
        .child(fade_backdrop(
            view().absolute().inset_0().bg(P::backdrop()),
            p.reduce_motion,
        ))
        .child(enter_dialog(dialog.relative(), p.reduce_motion))
}

/// Touch-native 2-row bottom modal sheet for choosing Photo vs Video on Android
/// (where `ACTION_IMAGE_CAPTURE` and `ACTION_VIDEO_CAPTURE` are distinct system intents).
pub fn overlay_mobile_camera_mode_sheet(
    s: ClientStore,
    scope: ComposerScope,
    p: ViewportProfile,
) -> View {
    let close = move || s.overlay.set(None);
    let mk_row = |tid: &'static str,
                  icon: I,
                  title_k: &'static str,
                  sub_k: &'static str,
                  mode: NativeCameraMode| {
        ui_pressable(tid, move || {
            s.overlay.set(None);
            trigger_mobile_camera_for_scope(s, scope, Some(mode));
        })
        .w_full()
        .min_h(px(56.0))
        .px(px(16.0))
        .py(px(10.0))
        .hover(|st| st.bg(P::subtle()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            ui_row(12.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(
                    view()
                        .flex_shrink_0()
                        .w(px(38.0))
                        .h(px(38.0))
                        .rounded(px(10.0))
                        .bg(P::amber_soft())
                        .border_1()
                        .border_color(P::amber_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(icon, 18.0, P::amber_text())),
                )
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(
                                s.tr(title_k),
                                T::BODY_MOBILE,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .truncate(),
                        )
                        .child(
                            ui_txt(s.tr(sub_k), T::CAPTION, FontWeight::NORMAL, P::ink3())
                                .truncate(),
                        ),
                ),
        )
        .child(tide_icon(I::ChevronRight, 16.0, P::ink3()))
    };

    let sheet = ui_col(4.0)
        .test_id("mobile-camera-mode-sheet")
        .w_full()
        .max_w(px(520.0))
        .rounded_t(px(24.0))
        .bg(P::surface())
        .border_t_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .pt(px(10.0))
        .pb(move || px(16.0 + s.viewport_chrome_memo.get().safe_bottom.max(0.0)))
        .on_press(|_: &()| {})
        .child(
            view().w_full().items_center().pb(px(4.0)).child(
                view()
                    .w(px(36.0))
                    .h(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(P::line_strong()),
            ),
        )
        .child(view().w_full().px(px(16.0)).py(px(6.0)).child(ui_txt(
            s.tr("mobileCameraModeSheetTitle"),
            16.0,
            FontWeight::BOLD,
            P::ink(),
        )))
        .child(mk_row(
            "mobile-camera-photo-row",
            I::Camera,
            "mobileCameraTakePhoto",
            "mobileCameraTakePhotoSub",
            NativeCameraMode::Photo,
        ))
        .child(view().w_full().px(px(16.0)).child(ui_divider()))
        .child(mk_row(
            "mobile-camera-video-row",
            I::Video,
            "mobileCameraRecordVideo",
            "mobileCameraRecordVideoSub",
            NativeCameraMode::Video,
        ));

    view()
        .test_id("mobile-camera-mode-backdrop")
        .absolute()
        .inset_0()
        .flex_col()
        .items_center()
        .justify_end()
        .on_press(move |_: &()| close())
        .child(fade_backdrop(
            view().absolute().inset_0().bg(P::backdrop()),
            p.reduce_motion,
        ))
        .child(enter_modal_sheet(sheet.relative(), p.reduce_motion))
}

/// Centered Quiet Precision `oarchat_dialog` shown when Camera permission is denied on iOS
/// or system camera capture is unavailable on the device.
pub fn overlay_camera_permission_denied(
    s: ClientStore,
    is_ios: bool,
    scope: ComposerScope,
    p: ViewportProfile,
) -> View {
    let title = s.tr(if is_ios {
        "cameraPermissionDeniedTitle"
    } else {
        "cameraUnavailableTitle"
    });
    let body_txt = s.tr(if is_ios {
        "cameraPermissionDeniedBodyIos"
    } else {
        "cameraUnavailableBody"
    });
    let secondary_btn = oarchat_button(
        "camera-permission-dismiss-btn",
        s.t(if is_ios {
            "cameraPermissionNotNow"
        } else {
            "cancel"
        }),
        V::Secondary,
        p,
        move || s.overlay.set(None),
    );
    let primary_btn = oarchat_button(
        "camera-permission-primary-btn",
        s.t(if is_ios {
            "cameraPermissionOpenSettings"
        } else {
            "cameraFallbackPickGallery"
        }),
        V::Primary,
        p,
        move || {
            s.overlay.set(None);
            if is_ios {
                let _ = oarchat_nshm::open_app_permission_settings();
            } else {
                crate::composer::trigger_composer_pick_media_for_scope(s, scope);
            }
        },
    );
    let body = ui_txt(body_txt, 14.0, FontWeight::NORMAL, P::ink2()).line_height(px(21.0));
    let foot = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(secondary_btn)
        .child(primary_btn);

    oarchat_dialog_dismissible(
        "camera-permission-dialog",
        &title,
        None,
        p,
        || true,
        move || s.overlay.set(None),
        body,
        foot,
    )
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::{
        StagedMediaDraft, StagedMediaSource, estimate_standard_bytes, format_media_duration,
        format_savings_pct, prepare_single_staged_item_sync,
    };
    use crate::attachments::{
        apply_spoiler_attachment_name, display_attachment_name, is_spoiler_attachment_name,
    };
    use crate::live_api_ext::PendingUploadCandidate;
    use std::sync::Arc;
    use uuid::Uuid;

    #[test]
    fn staged_rotation_and_spoiler_naming_work_end_to_end() {
        // Build a valid 6x4 RGBA PNG (left half red, right half blue)
        let (w, h) = (6u32, 4u32);
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                if x < 3 {
                    rgba[i..i + 4].copy_from_slice(&[220, 40, 40, 255]);
                } else {
                    rgba[i..i + 4].copy_from_slice(&[40, 90, 220, 255]);
                }
            }
        }
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut writer = enc.write_header().expect("png header");
            writer.write_image_data(&rgba).expect("png data");
        }
        assert_eq!(
            crate::media::probe_image_dimensions(&png_bytes),
            Some((6, 4))
        );

        let draft = StagedMediaDraft {
            id: Uuid::new_v4(),
            name: "whiteboard.png".into(),
            mime: "image/png".into(),
            is_video: false,
            original_size_bytes: png_bytes.len() as u64,
            estimated_std_bytes: png_bytes.len() as u64,
            width: Some(w),
            height: Some(h),
            duration_secs: None,
            rotation_quarter_turns: 1,
            is_spoiler: true,
            source: StagedMediaSource::Bytes(Arc::new(png_bytes)),
            preview_uri: None,
        };
        assert_eq!(draft.display_dimensions(), Some((4, 6)));

        // 1. Original-mode PNG rotation keeps PNG format and bakes rotated dimensions + color orientation
        let cand = prepare_single_staged_item_sync(draft.clone(), true, 25 * 1024 * 1024);
        match cand {
            PendingUploadCandidate::Valid { name, mime, bytes } => {
                assert!(is_spoiler_attachment_name(&name));
                assert_eq!(display_attachment_name(&name), "whiteboard.png");
                assert_eq!(mime, "image/png");
                assert_eq!(
                    crate::media::probe_image_dimensions(&bytes),
                    Some((4, 6)),
                    "90° CW rotation must bake swapped pixel dimensions into uploaded image"
                );
                let (rw, rh, rrgba) =
                    crate::media::decode_avatar_rgba(&bytes).expect("decode rotated png");
                assert_eq!((rw, rh), (4, 6));
                // Source left half (x < 3) was red; after 90° CW rotation, top half (y < 3) MUST be red!
                let top_px = &rrgba[0..4];
                let bot_px = &rrgba[((5 * 4) * 4)..((5 * 4) * 4 + 4)];
                assert!(
                    top_px[0] > 180 && top_px[2] < 80,
                    "top pixel must be red after 90° CW: {top_px:?}"
                );
                assert!(
                    bot_px[2] > 180 && bot_px[0] < 80,
                    "bottom pixel must be blue after 90° CW: {bot_px:?}"
                );
            }
            other => panic!("expected Valid rotated spoiler candidate, got {other:?}"),
        }

        // 2. Standard-mode single-pass rotation encodes compact JPEG (NEVER bloating into PNG)
        let std_cand = prepare_single_staged_item_sync(draft, false, 25 * 1024 * 1024);
        match std_cand {
            PendingUploadCandidate::Valid { name, mime, bytes } => {
                assert!(is_spoiler_attachment_name(&name));
                assert_eq!(display_attachment_name(&name), "whiteboard.jpg");
                assert_eq!(mime, "image/jpeg");
                assert_eq!(crate::media::probe_image_dimensions(&bytes), Some((4, 6)));
                let (rw, rh, rrgba) =
                    crate::media::decode_avatar_rgba(&bytes).expect("decode rotated jpeg");
                assert_eq!((rw, rh), (4, 6));
                let top_px = &rrgba[0..4];
                let bot_px = &rrgba[((5 * 4) * 4)..((5 * 4) * 4 + 4)];
                assert!(
                    top_px[0] > 150 && top_px[2] < 100,
                    "JPEG top pixel must be red after 90° CW: {top_px:?}"
                );
                assert!(
                    bot_px[2] > 150 && bot_px[0] < 100,
                    "JPEG bottom pixel must be blue after 90° CW: {bot_px:?}"
                );
            }
            other => panic!("expected Valid Standard rotated JPEG candidate, got {other:?}"),
        }

        // 3. Pure Rust Baseline JPEG fallback encoder (Windows/Linux/Web path) round-trips cleanly
        let (pw, ph) = (16u32, 8u32);
        let mut p_rgba = vec![0u8; (pw * ph * 4) as usize];
        for y in 0..ph {
            for x in 0..pw {
                let i = ((y * pw + x) * 4) as usize;
                if x < 8 {
                    p_rgba[i..i + 4].copy_from_slice(&[210, 45, 45, 255]);
                } else {
                    p_rgba[i..i + 4].copy_from_slice(&[45, 95, 210, 255]);
                }
            }
        }
        let pure_jpg =
            crate::media::encode_jpeg_baseline(pw, ph, &p_rgba, 0.82).expect("baseline jpeg");
        assert!(pure_jpg.starts_with(&[0xFF, 0xD8, 0xFF]));
        let (jw, jh, jrgba) =
            crate::media::decode_avatar_rgba(&pure_jpg).expect("zune-jpeg decode");
        assert_eq!((jw, jh), (16, 8));
        assert!(jrgba[0] > 150 && jrgba[2] < 100);
        let right_i = 12 * 4;
        assert!(jrgba[right_i + 2] > 150 && jrgba[right_i] < 100);

        let (rname, rmime, rjpg) = crate::media::transform_staged_image_bytes(
            &pure_jpg,
            "photo.jpg",
            "image/jpeg",
            Some(2048),
            1,
            Some(0.82),
        )
        .expect("pure rust single-pass jpeg rotation");
        assert_eq!(rname, "photo.jpg");
        assert_eq!(rmime, "image/jpeg");
        assert_eq!(crate::media::probe_image_dimensions(&rjpg), Some((8, 16)));

        // Idempotent spoiler naming helper
        assert_eq!(
            apply_spoiler_attachment_name("SPOILER_secret.png", true),
            "SPOILER_secret.png"
        );
        assert_eq!(
            apply_spoiler_attachment_name("SPOILER_secret.png", false),
            "secret.png"
        );
    }

    #[test]
    fn estimate_standard_bytes_scales_large_photos_and_preserves_gif_and_small_files() {
        let large_photo = estimate_standard_bytes(
            5_800_000,
            "image/jpeg",
            "IMG_2041.JPG",
            false,
            Some(4032),
            Some(3024),
        );
        assert!((48 * 1024..2_500_000).contains(&large_photo));

        // Animated GIFs stay untouched so animation frames are preserved.
        let gif = estimate_standard_bytes(
            2_400_000,
            "image/gif",
            "party.gif",
            false,
            Some(800),
            Some(600),
        );
        assert_eq!(gif, 2_400_000);

        // Already-compact JPEG photos are not inflated.
        let small = estimate_standard_bytes(
            160_000,
            "image/jpeg",
            "small.jpg",
            false,
            Some(1280),
            Some(720),
        );
        assert_eq!(small, 160_000);

        // Tiny savings (< 30 KB or < 15%) suppress noisy percentage readout.
        assert_eq!(format_savings_pct(100_000, 90_000), None);
        assert_eq!(format_savings_pct(174 * 1024, 78 * 1024), Some(55));

        assert_eq!(format_media_duration(24.2), "0:24");
        assert_eq!(format_media_duration(78.0), "1:18");
        assert_eq!(format_media_duration(3909.0), "1:05:09");
    }

    #[test]
    fn nsh_manifest_declares_bilingual_ios_camera_usage_and_zero_broad_android_media_perms() {
        let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("oarchat/nsh.json");
        let raw = std::fs::read_to_string(&manifest_path).expect("read apps/oarchat/nsh.json");
        let parsed: serde_json::Value = serde_json::from_str(&raw).expect("parse nsh.json");

        // iOS bilingual Camera + Microphone usage strings required for native capture
        let en_plist = &parsed["ios"]["infoPlist"];
        let zh_plist = &parsed["ios"]["infoPlistStrings"]["zh-Hans"];
        for key in ["NSCameraUsageDescription", "NSMicrophoneUsageDescription"] {
            assert!(
                en_plist[key].as_str().is_some_and(|s| !s.trim().is_empty()),
                "missing English ios.infoPlist.{key}"
            );
            assert!(
                zh_plist[key].as_str().is_some_and(|s| !s.trim().is_empty()),
                "missing Chinese ios.infoPlistStrings.zh-Hans.{key}"
            );
        }

        // Google Play Photo & Video Permissions compliance: Android MUST NOT declare broad
        // READ_MEDIA_IMAGES / READ_MEDIA_VIDEO / READ_EXTERNAL_STORAGE / CAMERA permissions.
        let android_perms: Vec<&str> = parsed["android"]["permissions"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        for forbidden in [
            "android.permission.READ_MEDIA_IMAGES",
            "android.permission.READ_MEDIA_VIDEO",
            "android.permission.READ_EXTERNAL_STORAGE",
            "android.permission.CAMERA",
        ] {
            assert!(
                !android_perms.contains(&forbidden),
                "Android manifest must not declare forbidden broad permission {forbidden}: {android_perms:?}"
            );
        }

        // Android 11+ (API 30+) package visibility requires `<queries>` for camera & photo picker intents.
        let android_queries: Vec<&str> = parsed["android"]["queries"]
            .as_array()
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        for required_action in [
            "android.media.action.IMAGE_CAPTURE",
            "android.media.action.VIDEO_CAPTURE",
            "android.provider.action.PICK_IMAGES",
        ] {
            assert!(
                android_queries.iter().any(|q| q.contains(required_action)),
                "apps/oarchat/nsh.json android.queries must declare intent for {required_action}: {android_queries:?}"
            );
        }
    }
}
