//! Shared Pure Rust Pre-Send Media Review & Compression Sheet (`MediaStaging`),
//! Mobile Camera Mode Picker, and Camera Permission Dialog.
//!
//! Strictly follows Quiet Precision v5.0 (`docs/brand/DESIGN_SYSTEM.md`):
//! - Zero hardcoded hex/rgba colors (uses `TideAdaptivePalette` exclusively)
//! - Single primary CTA (`P::brand_surface()`) per modal/viewport
//! - Ceramic `P::surface()` + `1.5px` `P::selection_border()` on selected filmstrip tiles
//! - Centered `oarchat_dialog` for permission alerts, bottom `oarchat_modal_sheet` for pickers
//! - All disk I/O, compression, thumbnailing, and video poster extraction offloaded off UI thread

use crate::attachments::format_file_size;
use crate::live_api_ext::{AttachmentUploadTarget, PendingUploadCandidate};
use crate::state::{
    ActiveOverlay, ClientStore, ComposerScope, MAX_ATTACHMENTS_PER_MSG, ThemePreference,
};
use nsh_core::element::input;
use nsh_core::prelude::*;
#[cfg(not(target_arch = "wasm32"))]
use oarchat_nshm::NativeCameraOutcome;
use oarchat_nshm::{NativeCameraMode, NativePickedMedia};
use oarchat_theme::{OpsToastTone, TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, enter_modal_sheet, enter_surface_fade, fade_backdrop, oarchat_button,
    oarchat_dialog_dismissible, oarchat_progress_ring, tide_icon, ui_col, ui_divider, ui_pressable,
    ui_row, ui_txt,
};
use std::path::PathBuf;
use std::sync::Arc;
use uuid::Uuid;

pub const STANDARD_PHOTO_MAX_DIM: u32 = 2048;
pub const STANDARD_PHOTO_JPEG_QUALITY: f32 = 0.82;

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
    pub source: StagedMediaSource,
    pub preview_uri: Option<SharedString>,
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
/// Staging Sheet before hardware encoding runs.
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
    if original_bytes <= 280 * 1024 && longer <= STANDARD_PHOTO_MAX_DIM {
        return original_bytes;
    }
    let scale_factor = if longer > STANDARD_PHOTO_MAX_DIM {
        let r = STANDARD_PHOTO_MAX_DIM as f64 / longer as f64;
        (r * r).clamp(0.16, 0.72)
    } else {
        0.48
    };
    let factor = if low_mime == "image/png" || low_name.ends_with(".png") {
        (scale_factor * 0.45).clamp(0.12, 0.55)
    } else {
        (scale_factor * 0.55).clamp(0.14, 0.65)
    };
    ((original_bytes as f64 * factor).round() as u64)
        .max(64 * 1024)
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
    if store.active_channel_id.get_untracked() != channel_id {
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
                                        p, &name, &mime, false, 960, 0.78,
                                    )
                                {
                                    return Some(SharedString::from(
                                        crate::media::bytes_to_data_uri(&c_mime, &c_bytes),
                                    ));
                                }
                                std::fs::read(p).ok()?
                            }
                            StagedMediaSource::Bytes(b) => (*b).clone(),
                        };
                        crate::media::make_thumbnail_data_uri(&mime, &bytes, 960)
                            .map(SharedString::from)
                    })
                    .await
                    .ok()
                    .flatten()
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let _ = (name, mime, source);
                    None
                }
            };
            let Some(uri) = preview_uri else {
                return;
            };
            store.media_staging.update(|opt| {
                if let Some(st) = opt.as_mut()
                    && st.session_id == session_id
                    && let Some(it) = st.items.iter_mut().find(|x| x.id == item_id)
                {
                    it.preview_uri = Some(uri);
                }
            });
        });
    }
}

/// Converts freshly picked native media items into staging drafts and opens (or appends to)
/// the Pre-Send Media Staging Sheet. Surfaces any `TooLarge` or `Failed` items cleanly.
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
                let is_video = mime.trim().to_ascii_lowercase().starts_with("video/");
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
    let existing_count = store.media_staging.with_untracked(|opt| {
        opt.as_ref()
            .filter(|st| Some(st.session_id) == append_session_id)
            .map(|st| st.items.len())
            .unwrap_or(0)
    });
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
    let session_id = if let Some(existing_sid) = append_session_id
        && store
            .media_staging
            .with_untracked(|opt| opt.as_ref().is_some_and(|st| st.session_id == existing_sid))
    {
        store.media_staging.update(|opt| {
            if let Some(st) = opt.as_mut() {
                let first_new = st.items.len();
                st.items.extend(drafts);
                st.active_index = first_new.min(st.items.len().saturating_sub(1));
                st.preparing = None;
            }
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

/// Runs Standard compression (when `!original_quality`) or reads raw original bytes off
/// the UI thread, cleans up staging files, applies the caption, and triggers composer
/// upload + auto-send once all items finish uploading.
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
    if st.original_quality && st.items.iter().any(|i| i.original_size_bytes > max_bytes) {
        // Keep staged files intact so the user can switch off Original to Standard mode
        // with one tap instead of losing the staged selection.
        let lim = crate::billing_view::format_upload_limit_label(max_bytes as i64);
        store.show_toast(
            store.tr_args("mediaStagingOverLimitHint", &[("limit", &lim)]),
            OpsToastTone::Warning,
        );
        return;
    }

    store.media_staging.update(|opt| {
        if let Some(s) = opt.as_mut() {
            s.sending = true;
        }
    });

    let original_quality = st.original_quality;
    let caption = store
        .media_staging_caption
        .get_untracked()
        .trim()
        .to_string();
    let scope = st.scope;
    let items = st.items.clone();
    let session_id = st.session_id;

    crate::live_api::spawn_app(async move {
        #[cfg(not(target_arch = "wasm32"))]
        let prepared_candidates: Vec<PendingUploadCandidate> =
            nsh_core::prelude::blocking(move || {
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let res = match item.source {
                        StagedMediaSource::FilePath(ref path) => {
                            let compressed = if !original_quality {
                                oarchat_nshm::compress_staged_media_standard(
                                    path,
                                    &item.name,
                                    &item.mime,
                                    item.is_video,
                                    STANDARD_PHOTO_MAX_DIM,
                                    STANDARD_PHOTO_JPEG_QUALITY,
                                )
                            } else {
                                None
                            };
                            let cand = if let Some((cname, cmime, cbytes)) = compressed {
                                if cbytes.len() as u64 > max_bytes {
                                    PendingUploadCandidate::TooLarge {
                                        name: cname,
                                        size_bytes: Some(cbytes.len() as u64),
                                        limit_bytes: max_bytes,
                                    }
                                } else {
                                    PendingUploadCandidate::Valid {
                                        name: cname,
                                        mime: cmime,
                                        bytes: cbytes,
                                    }
                                }
                            } else {
                                match std::fs::metadata(path) {
                                    Ok(meta) if meta.len() > max_bytes => {
                                        PendingUploadCandidate::TooLarge {
                                            name: item.name.clone(),
                                            size_bytes: Some(meta.len()),
                                            limit_bytes: max_bytes,
                                        }
                                    }
                                    Ok(_) => match std::fs::read(path) {
                                        Ok(bytes) if bytes.is_empty() => {
                                            PendingUploadCandidate::Empty {
                                                name: item.name.clone(),
                                            }
                                        }
                                        Ok(bytes) if bytes.len() as u64 > max_bytes => {
                                            PendingUploadCandidate::TooLarge {
                                                name: item.name.clone(),
                                                size_bytes: Some(bytes.len() as u64),
                                                limit_bytes: max_bytes,
                                            }
                                        }
                                        Ok(bytes) => PendingUploadCandidate::Valid {
                                            name: item.name.clone(),
                                            mime: item.mime.clone(),
                                            bytes,
                                        },
                                        Err(_) => PendingUploadCandidate::Empty {
                                            name: item.name.clone(),
                                        },
                                    },
                                    Err(_) => PendingUploadCandidate::Empty {
                                        name: item.name.clone(),
                                    },
                                }
                            };
                            oarchat_nshm::cleanup_staging_file(path);
                            cand
                        }
                        StagedMediaSource::Bytes(arc_bytes) => {
                            let sz = arc_bytes.len() as u64;
                            if sz == 0 {
                                PendingUploadCandidate::Empty {
                                    name: item.name.clone(),
                                }
                            } else if sz > max_bytes {
                                PendingUploadCandidate::TooLarge {
                                    name: item.name.clone(),
                                    size_bytes: Some(sz),
                                    limit_bytes: max_bytes,
                                }
                            } else {
                                PendingUploadCandidate::Valid {
                                    name: item.name.clone(),
                                    mime: item.mime.clone(),
                                    bytes: (*arc_bytes).clone(),
                                }
                            }
                        }
                    };
                    out.push(res);
                }
                out
            })
            .await
            .unwrap_or_default();

        #[cfg(target_arch = "wasm32")]
        let prepared_candidates: Vec<PendingUploadCandidate> = {
            let _ = (max_bytes, original_quality);
            items
                .into_iter()
                .filter_map(|item| match item.source {
                    StagedMediaSource::Bytes(b) => Some(PendingUploadCandidate::Valid {
                        name: item.name,
                        mime: item.mime,
                        bytes: (*b).clone(),
                    }),
                    StagedMediaSource::FilePath(_) => None,
                })
                .collect()
        };

        // Only enqueue if staging session wasn't cancelled while compressing.
        let still_same = store
            .media_staging
            .with_untracked(|opt| opt.as_ref().is_some_and(|s| s.session_id == session_id));
        if !still_same {
            return;
        }
        if !target.matches_store(store) {
            // Channel/thread changed mid-compression (e.g. push deep link): dismiss cleanly
            // instead of stranding the user on a locked `sending = true` overlay.
            dismiss_media_staging_and_cleanup(store);
            return;
        }

        // Revoke preview URIs and clear staging state before handing off to composer.
        if let Some(cur) = store.media_staging.get_untracked() {
            for item in &cur.items {
                if let Some(ref uri) = item.preview_uri {
                    crate::state::revoke_blob_url_if_needed(uri.as_str());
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
            store.media_staging.set(None);
            store.media_staging_caption.set(String::new());
            if matches!(
                store.overlay.get_untracked(),
                Some(ActiveOverlay::MediaStaging)
            ) {
                store.overlay.set(None);
            }
            if !caption.is_empty() {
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
        });

        let summary = crate::live_api_ext::ingest_composer_upload_candidates_detailed(
            store,
            target,
            prepared_candidates,
        );
        // Only arm auto-send AFTER ingestion when EVERY staged candidate was valid and
        // actually enqueued (no frozen workspace, quota rejection, or slot truncation).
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

// ============================================================================
// UI Overlays: MediaStaging, MobileCameraModeSheet, CameraPermissionDenied
// ============================================================================

pub fn overlay_media_staging(s: ClientStore, p: ViewportProfile) -> View {
    let caption_ref = element_ref();
    let caption_composing = signal(false);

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
        let st = s.media_staging.get();
        let (idx, total, spec_label, sending) = match st {
            Some(ref st) if !st.items.is_empty() => {
                let i = st.active_index.min(st.items.len() - 1);
                let cur = &st.items[i];
                let ext = crate::attachments::file_extension_lower(&cur.name).to_ascii_uppercase();
                let ext_s = if ext.is_empty() {
                    if cur.is_video {
                        "MP4".into()
                    } else {
                        "IMG".into()
                    }
                } else {
                    ext
                };
                let sz = if st.original_quality {
                    cur.original_size_bytes
                } else {
                    cur.estimated_std_bytes
                };
                let mode_tag = s.tr(if st.original_quality {
                    "mediaStagingOriginalBadge"
                } else {
                    "mediaStagingStandardBadge"
                });
                let dim_or_dur = if cur.is_video {
                    cur.duration_secs
                        .map(format_media_duration)
                        .unwrap_or_else(|| s.tr("mediaStagingVideoBadge"))
                } else if let (Some(w), Some(h)) = (cur.width, cur.height) {
                    format!("{w}×{h}")
                } else {
                    String::new()
                };
                let spec = if dim_or_dur.is_empty() {
                    format!("{ext_s} · {mode_tag} {}", format_file_size(sz))
                } else {
                    format!(
                        "{ext_s} · {dim_or_dur} · {mode_tag} {}",
                        format_file_size(sz)
                    )
                };
                (i + 1, st.items.len(), spec, st.sending)
            }
            _ => (0, 0, String::new(), false),
        };

        let back_btn = ui_pressable("media-staging-close-btn", move || {
            if !sending {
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
        .child(tide_icon(I::ChevronLeft, 20.0, P::lightbox_ink()));

        let has_spec = !spec_label.is_empty();
        let center = ui_col(3.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(
                ui_txt(
                    if total > 0 {
                        format!("{idx} / {total}")
                    } else {
                        s.tr("mediaStagingPreparingTitle")
                    },
                    14.0,
                    FontWeight::BOLD,
                    P::lightbox_ink(),
                )
                .tabular_nums(),
            )
            .child(when(
                move || has_spec,
                move || {
                    view()
                        .px(px(9.0))
                        .py(px(2.5))
                        .rounded(px(R::FULL))
                        .bg(P::lightbox_chrome_bg())
                        .border_1()
                        .border_color(P::lightbox_border())
                        .child(
                            ui_txt(
                                spec_label.clone(),
                                11.0,
                                FontWeight::MEDIUM,
                                P::lightbox_ink_soft(),
                            )
                            .font_family(F::MONO)
                            .tabular_nums()
                            .truncate(),
                        )
                },
            ));

        let remove_btn = if total > 0 {
            ui_pressable("media-staging-remove-btn", move || {
                if sending {
                    return;
                }
                let mut removed = None;
                let mut became_empty = false;
                s.media_staging.update(|opt| {
                    if let Some(st) = opt.as_mut()
                        && !st.items.is_empty()
                    {
                        let i = st.active_index.min(st.items.len() - 1);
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
            })
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::FULL))
            .bg(P::lightbox_circle_bg())
            .border_1()
            .border_color(P::lightbox_border())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Trash, 17.0, P::lightbox_ink()))
        } else {
            view().w(px(44.0)).h(px(44.0))
        };

        ui_row(8.0)
            .w_full()
            .px(px(12.0))
            .py(px(8.0))
            .items_center()
            .justify_between()
            .child(back_btn)
            .child(center)
            .child(remove_btn)
            .into_element()
    });

    let canvas = dynamic(move || {
        let _loc = s.locale.get();
        let st = s.media_staging.get();
        let mut area = view()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .px(px(12.0))
            .py(px(6.0))
            .relative()
            .items_center()
            .justify_center();

        if let Some(ref st) = st {
            if let Some(cur) = st
                .items
                .get(st.active_index.min(st.items.len().saturating_sub(1)))
            {
                let mut frame = view()
                    .w_full()
                    .h_full()
                    .rounded(px(14.0))
                    .bg(P::video_poster_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .overflow_hidden()
                    .relative()
                    .items_center()
                    .justify_center();

                if let Some(ref uri) = cur.preview_uri {
                    frame = frame.child(
                        image(uri.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Contain),
                    );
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
                                13.5,
                                FontWeight::MEDIUM,
                                P::lightbox_ink_soft(),
                            )
                            .truncate(),
                        );
                    frame = frame.child(placeholder);
                }

                if cur.is_video {
                    let dur_lbl = cur
                        .duration_secs
                        .map(format_media_duration)
                        .unwrap_or_else(|| s.tr("mediaStagingVideoBadge"));
                    let play_badge = view()
                        .absolute()
                        .w(px(58.0))
                        .h(px(58.0))
                        .rounded(px(R::FULL))
                        .bg(P::media_play_circle_bg())
                        .border_1()
                        .border_color(P::media_play_circle_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Play, 24.0, P::lightbox_ink()));
                    let dur_chip = view()
                        .absolute()
                        .left(px(12.0))
                        .bottom(px(12.0))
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
                                    ui_txt(dur_lbl, 11.5, FontWeight::SEMIBOLD, P::lightbox_ink())
                                        .font_family(F::MONO)
                                        .tabular_nums(),
                                ),
                        );
                    frame = frame.child(play_badge).child(dur_chip);
                }

                area = area.child(frame);

                if st.items.len() > 1 {
                    let count = st.items.len();
                    let prev_btn = ui_pressable("media-staging-prev-btn", move || {
                        s.media_staging.update(|opt| {
                            if let Some(st) = opt.as_mut()
                                && !st.items.is_empty()
                            {
                                st.active_index = (st.active_index + count - 1) % count;
                            }
                        });
                    })
                    .absolute()
                    .left(px(20.0))
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::FULL))
                    .bg(P::lightbox_circle_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ChevronLeft, 20.0, P::lightbox_ink()));

                    let next_btn = ui_pressable("media-staging-next-btn", move || {
                        s.media_staging.update(|opt| {
                            if let Some(st) = opt.as_mut()
                                && !st.items.is_empty()
                            {
                                st.active_index = (st.active_index + 1) % count;
                            }
                        });
                    })
                    .absolute()
                    .right(px(20.0))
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
                        20.0,
                        P::lightbox_ink(),
                    ));

                    area = area.child(prev_btn).child(next_btn);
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
                    .top(px(14.0))
                    .left(px(20.0))
                    .right(px(20.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(12.0))
                    .bg(P::obsidian_sheet_bg())
                    .border_1()
                    .border_color(P::accent_border())
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .items_center()
                            .child(oarchat_progress_ring(
                                pct,
                                26.0,
                                P::accent(),
                                P::lightbox_border(),
                            ))
                            .child(
                                ui_col(2.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        ui_txt(
                                            s.tr("mediaStagingPreparingTitle"),
                                            13.0,
                                            FontWeight::SEMIBOLD,
                                            P::lightbox_ink(),
                                        )
                                        .truncate(),
                                    )
                                    .child(
                                        ui_txt(
                                            sub_txt,
                                            11.5,
                                            FontWeight::NORMAL,
                                            P::lightbox_ink_muted(),
                                        )
                                        .font_family(F::MONO)
                                        .tabular_nums()
                                        .truncate(),
                                    ),
                            ),
                    );
                area = area.child(banner);
            }
        }

        area.into_element()
    });

    let dock = dynamic(move || {
        let _loc = s.locale.get();
        let Some(st) = s.media_staging.get() else {
            return view().into_element();
        };
        let total = st.items.len();
        let remaining_slots = s.remaining_attachment_slots_untracked(st.scope);
        let can_add_more = total < remaining_slots && !st.sending;
        let orig_total: u64 = st.items.iter().map(|i| i.original_size_bytes).sum();
        let std_total: u64 = st.items.iter().map(|i| i.estimated_std_bytes).sum();
        let max_bytes = s.effective_max_upload_bytes_untracked();
        let any_orig_over_limit = st.items.iter().any(|i| i.original_size_bytes > max_bytes);

        let mut film_row = ui_row(8.0).items_center();
        for (idx, item) in st.items.iter().enumerate() {
            let is_active = idx == st.active_index.min(total.saturating_sub(1));
            let order_lbl = (idx + 1).to_string();
            let thumb_inner = if let Some(ref uri) = item.preview_uri {
                view()
                    .w_full()
                    .h_full()
                    .rounded(px(7.0))
                    .overflow_hidden()
                    .relative()
                    .child(
                        image(uri.clone())
                            .w_full()
                            .h_full()
                            .object_fit(ResizeMode::Cover),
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
            let order_pill = view()
                .absolute()
                .left(px(3.0))
                .top(px(3.0))
                .w(px(16.0))
                .h(px(16.0))
                .rounded(px(R::FULL))
                .bg(P::media_badge_bg())
                .items_center()
                .justify_center()
                .child(ui_txt(order_lbl, 9.5, FontWeight::BOLD, P::lightbox_ink()).tabular_nums());
            let mut tile_inner = thumb_inner.child(order_pill);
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
                        .child(tide_icon(I::Play, 9.0, P::lightbox_ink())),
                );
            }
            // Quiet Precision v5.0: selected media tile uses ceramic surface + 1.5px selection_border
            let tile = ui_pressable(&format!("media-staging-film-{idx}"), move || {
                s.media_staging.update(|opt| {
                    if let Some(st) = opt.as_mut() {
                        st.active_index = idx;
                    }
                });
            })
            .key(format!("media-staging-item-{}", item.id))
            .w(px(54.0))
            .h(px(54.0))
            .p(px(2.0))
            .rounded(px(10.0))
            .bg(if is_active {
                P::surface()
            } else {
                P::obsidian_sheet_card()
            })
            .border(px(if is_active { 1.5 } else { 1.0 }))
            .border_color(if is_active {
                P::selection_border()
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
                if let Some(target) = AttachmentUploadTarget::capture_for_scope(s, scope) {
                    let _ = trigger_native_mobile_media_picker(
                        s,
                        scope,
                        target,
                        rem,
                        s.effective_max_upload_bytes_untracked(),
                        Some(sid),
                    );
                }
            })
            .key("media-staging-add-more")
            .w(px(54.0))
            .h(px(54.0))
            .rounded(px(10.0))
            .bg(P::obsidian_sheet_card())
            .border_1()
            .border_color(P::lightbox_border())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Plus, 20.0, P::lightbox_ink_soft()));
            film_row = film_row.child(add_btn);
        }

        let filmstrip = scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .test_id("media-staging-filmstrip")
            .w_full()
            .child(film_row);

        let is_orig = st.original_quality;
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
        .px(px(14.0))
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
                        .w(px(15.0))
                        .h(px(15.0))
                        .rounded(px(R::FULL))
                        .bg(if is_orig {
                            P::brand_surface()
                        } else {
                            P::transparent()
                        })
                        .border_1()
                        .border_color(if is_orig {
                            P::selection_border()
                        } else {
                            P::lightbox_ink_muted()
                        })
                        .items_center()
                        .justify_center()
                        .child(when(
                            move || is_orig,
                            move || tide_icon(I::Check, 10.0, P::on_brand()),
                        )),
                )
                .child(ui_txt(
                    s.tr("mediaStagingOriginalToggle"),
                    12.5,
                    FontWeight::SEMIBOLD,
                    if is_orig {
                        P::obsidian_sheet_accent_fg()
                    } else {
                        P::lightbox_ink()
                    },
                )),
        );

        let size_summary = if is_orig {
            let sz = format_file_size(orig_total);
            s.tr_args("mediaStagingOriginalSummary", &[("size", &sz)])
        } else {
            let sz = format_file_size(std_total);
            let saved_pct = if orig_total > std_total && orig_total > 0 {
                (((orig_total - std_total) as f64 / orig_total as f64) * 100.0)
                    .round()
                    .clamp(1.0, 99.0) as u32
            } else {
                0
            };
            if saved_pct >= 5 {
                let pct_s = saved_pct.to_string();
                s.tr_args(
                    "mediaStagingStandardEstimate",
                    &[("size", &sz), ("pct", &pct_s)],
                )
            } else {
                s.tr_args("mediaStagingOriginalSummary", &[("size", &sz)])
            }
        };

        let quality_row = ui_row(10.0)
            .w_full()
            .items_center()
            .justify_between()
            .child(orig_toggle)
            .child(
                ui_txt(
                    size_summary,
                    12.0,
                    FontWeight::MEDIUM,
                    P::lightbox_ink_soft(),
                )
                .test_id("media-staging-size-summary")
                .tabular_nums()
                .truncate(),
            );

        let over_limit_warn = when(
            move || is_orig && any_orig_over_limit,
            move || {
                let lim = crate::billing_view::format_upload_limit_label(max_bytes as i64);
                view()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(P::obsidian_sheet_amber_bg())
                    .child(
                        ui_txt(
                            s.tr_args("mediaStagingOverLimitHint", &[("limit", &lim)]),
                            11.5,
                            FontWeight::MEDIUM,
                            P::obsidian_sheet_amber_fg(),
                        )
                        .line_height(px(16.0)),
                    )
            },
        );

        ui_col(10.0)
            .w_full()
            .child(filmstrip)
            .child(quality_row)
            .child(over_limit_warn)
            .into_element()
    });

    // Keep caption `input()` statically mounted OUTSIDE `dynamic(...)` so typing,
    // CJK IME preedit, toggling Original quality, or async thumbnail/poster loads
    // NEVER remount the text field or drop mobile keyboard focus.
    let cap_ref = caption_ref;
    let cap_comp = caption_composing;
    let caption_input = view()
        .flex_1()
        .min_w(px(0.0))
        .min_h(px(44.0))
        .px(px(12.0))
        .rounded(px(12.0))
        .bg(P::obsidian_sheet_card())
        .border_1()
        .border_color(P::lightbox_border())
        .items_center()
        .child(
            input()
                .test_id("media-staging-caption-input")
                .element_ref(&cap_ref)
                .w_full()
                .value(move || s.media_staging_caption.get())
                .text_size(px(14.5))
                .text_color(P::lightbox_ink())
                .placeholder(s.tr("mediaStagingCaptionPlaceholder"))
                .placeholder_color(P::lightbox_ink_muted().dark)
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
        let (total, sending, preparing_active) = s.media_staging.with(|opt| match opt {
            Some(st) => (st.items.len(), st.sending, st.preparing.is_some()),
            None => (0, false, false),
        });
        let send_lbl = if sending {
            s.tr("mediaStagingSending")
        } else {
            let cnt = total.to_string();
            s.tr_args("mediaStagingSendCount", &[("count", &cnt)])
        };
        let can_send = total > 0 && !sending && !preparing_active;
        ui_pressable("media-staging-send-btn", move || {
            if can_send {
                cap_ref_btn.commit_composition();
                commit_media_staging_send(s);
            }
        })
        .min_h(px(44.0))
        .px(px(16.0))
        .rounded(px(12.0))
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
            ui_row(6.0)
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

    let dock_shell = ui_col(10.0)
        .w_full()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(12.0))
        .bg(P::obsidian_sheet_bg())
        .border_t_1()
        .border_color(P::lightbox_border())
        .child(dock)
        .child(send_row);

    enter_surface_fade(
        stage.child(top_bar).child(canvas).child(dock_shell),
        p.reduce_motion,
    )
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

#[cfg(test)]
mod tests {
    use super::{estimate_standard_bytes, format_media_duration};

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
        assert!((64 * 1024..2_500_000).contains(&large_photo));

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

        // Already-compact photos are not inflated.
        let small = estimate_standard_bytes(
            180_000,
            "image/jpeg",
            "small.jpg",
            false,
            Some(1280),
            Some(720),
        );
        assert_eq!(small, 180_000);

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
