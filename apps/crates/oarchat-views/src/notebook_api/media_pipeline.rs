use super::*;

#[derive(Clone)]
pub struct PreparedEncryptedImage {
    pub orig_blob_id: Uuid,
    pub thumb_blob_id: Uuid,
    pub orig_cipher: Vec<u8>,
    pub orig_nonce_b64: String,
    pub orig_sha256_hex: String,
    pub thumb_cipher: Vec<u8>,
    pub thumb_nonce_b64: String,
    pub thumb_sha256_hex: String,
    pub dek_b64: String,
    pub width: u32,
    pub height: u32,
    pub thumb_width: u32,
    pub thumb_height: u32,
    pub plain_size_bytes: u64,
    pub orig_data_uri: String,
    pub preview_data_uri: String,
    pub caption: String,
}

impl Drop for PreparedEncryptedImage {
    fn drop(&mut self) {
        zeroize::Zeroize::zeroize(&mut self.dek_b64);
        zeroize::Zeroize::zeroize(&mut self.orig_nonce_b64);
        zeroize::Zeroize::zeroize(&mut self.thumb_nonce_b64);
        zeroize::Zeroize::zeroize(&mut self.orig_data_uri);
        zeroize::Zeroize::zeroize(&mut self.preview_data_uri);
        zeroize::Zeroize::zeroize(&mut self.caption);
    }
}

impl std::fmt::Debug for PreparedEncryptedImage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreparedEncryptedImage")
            .field("orig_blob_id", &self.orig_blob_id)
            .field("thumb_blob_id", &self.thumb_blob_id)
            .field("orig_cipher_len", &self.orig_cipher.len())
            .field("thumb_cipher_len", &self.thumb_cipher.len())
            .field("dek_b64", &"[REDACTED]")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("plain_size_bytes", &self.plain_size_bytes)
            .finish()
    }
}

pub(super) fn encode_clean_png(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((w as usize * h as usize * 4) / 2 + 128);
    let mut enc = png::Encoder::new(&mut out, w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.set_compression(png::Compression::Fast);
    enc.write_header().ok()?.write_image_data(rgba).ok()?;
    Some(out)
}

/// Decodes raw image bytes (applying EXIF orientation), downscales to <= 2560px
/// long edge, re-encodes to clean PNG (**100% EXIF/GPS metadata stripped**),
/// produces a <= 640px encrypted thumbnail, and encrypts both with a fresh
/// per-image 256-bit XChaCha20-Poly1305 key bound via AEAD AAD to
/// `(workspace_id, note_id, blob_id, kind)`.
pub fn strip_exif_and_encrypt_image_for_note(
    raw_bytes: &[u8],
    filename: &str,
    workspace_id: Uuid,
    note_id: Uuid,
) -> Result<PreparedEncryptedImage, String> {
    if raw_bytes.is_empty() || raw_bytes.len() > MAX_NOTEBOOK_IMAGE_BYTES {
        return Err("image_size_invalid".to_string());
    }
    let (w, h, rgba) =
        media::decode_avatar_rgba(raw_bytes).ok_or_else(|| "image_decode_failed".to_string())?;
    let (ow, oh) = media::compute_retina_thumbnail_dims(w, h, MAX_NOTEBOOK_IMAGE_EDGE);
    let orig_rgba = if ow < w || oh < h {
        media::downscale_rgba_area(&rgba, w, h, ow, oh)
    } else {
        rgba
    };
    let clean_orig_png =
        encode_clean_png(ow, oh, &orig_rgba).ok_or_else(|| "png_encode_failed".to_string())?;

    let (tw, th) = media::compute_retina_thumbnail_dims(ow, oh, NOTEBOOK_THUMB_EDGE);
    let (thumb_png, actual_tw, actual_th) = if tw < ow || th < oh {
        let thumb_rgba = media::downscale_rgba_area(&orig_rgba, ow, oh, tw, th);
        match encode_clean_png(tw, th, &thumb_rgba) {
            Some(bytes) => (bytes, tw, th),
            None => (clean_orig_png.clone(), ow, oh),
        }
    } else {
        (clean_orig_png.clone(), ow, oh)
    };

    let orig_blob_id = Uuid::new_v4();
    let thumb_blob_id = Uuid::new_v4();
    let dek = notebook_crypto::generate_blob_dek().map_err(|e| e.to_string())?;
    let orig_ctx = BlobCryptoContext {
        workspace_id,
        note_id,
        blob_id: orig_blob_id,
        kind: "original",
    };
    let thumb_ctx = BlobCryptoContext {
        workspace_id,
        note_id,
        blob_id: thumb_blob_id,
        kind: "thumbnail",
    };
    let mut enc_orig = notebook_crypto::encrypt_blob_bytes(&clean_orig_png, &dek, &orig_ctx)
        .map_err(|e| e.to_string())?;
    let mut enc_thumb = notebook_crypto::encrypt_blob_bytes(&thumb_png, &dek, &thumb_ctx)
        .map_err(|e| e.to_string())?;
    let orig_data_uri = media::bytes_to_data_uri("image/png", &clean_orig_png);
    let preview_data_uri = media::bytes_to_data_uri("image/png", &thumb_png);
    let caption = filename
        .rsplit_once('.')
        .map_or(filename, |(stem, _)| stem)
        .trim()
        .chars()
        .take(80)
        .collect::<String>();

    Ok(PreparedEncryptedImage {
        orig_blob_id,
        thumb_blob_id,
        orig_cipher: std::mem::take(&mut enc_orig.ciphertext),
        orig_nonce_b64: std::mem::take(&mut enc_orig.nonce_b64),
        orig_sha256_hex: std::mem::take(&mut enc_orig.sha256_hex),
        thumb_cipher: std::mem::take(&mut enc_thumb.ciphertext),
        thumb_nonce_b64: std::mem::take(&mut enc_thumb.nonce_b64),
        thumb_sha256_hex: std::mem::take(&mut enc_thumb.sha256_hex),
        dek_b64: enc_orig.dek_b64.clone(),
        width: ow,
        height: oh,
        thumb_width: actual_tw,
        thumb_height: actual_th,
        plain_size_bytes: clean_orig_png.len() as u64,
        orig_data_uri,
        preview_data_uri,
        caption,
    })
}

pub fn strip_exif_and_encrypt_image(
    raw_bytes: &[u8],
    filename: &str,
) -> Result<PreparedEncryptedImage, String> {
    strip_exif_and_encrypt_image_for_note(raw_bytes, filename, Uuid::nil(), Uuid::nil())
}

pub fn is_markdown_import_file(name: &str, mime: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    let mime_l = mime.trim().to_ascii_lowercase();
    lower.ends_with(".md")
        || lower.ends_with(".markdown")
        || lower.ends_with(".mdown")
        || lower.ends_with(".mkd")
        || lower.ends_with(".txt")
        || mime_l.starts_with("text/markdown")
        || mime_l.starts_with("text/x-markdown")
        || mime_l.starts_with("text/plain")
}

/// Maximum Markdown files accepted from a single drag-and-drop batch (#046).
pub(crate) const MAX_NOTEBOOK_MD_IMPORT_BATCH: usize = 10;

/// Validates an inline `local_preview_b64` data URI (#008).
/// In `live` mode, remote shared notes can be authored by other channel members,
/// so `local_preview_b64` is ignored completely (thumbnails/originals are always
/// fetched and AEAD-decrypted from encrypted blobs). In offline/demo mode, only
/// magic-byte-verified raster `data:image/...;base64,...` URIs within size bounds
/// are permitted, blocking external tracking URLs, `file://`, and SVG payloads.
pub fn safe_notebook_local_preview_uri(live: bool, raw: Option<&str>) -> Option<&str> {
    if live {
        return None;
    }
    let uri = raw?.trim();
    if oarchat_ui::is_safe_raster_data_uri_with_limit(uri, MAX_NOTEBOOK_IMAGE_BYTES * 2) {
        Some(uri)
    } else {
        None
    }
}

/// Builds a safe export filename for a notebook image without byte-slicing
/// untrusted UTF-8 strings (`item.id`) (#049).
pub(crate) fn safe_notebook_image_filename(caption: &str, item_id: &str, blob_id: Uuid) -> String {
    let clean_stem: String = caption
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '-'
            } else {
                c
            }
        })
        .collect();
    let stem = clean_stem.trim();
    if stem.is_empty() {
        let short_id: String = item_id
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
            .take(8)
            .collect();
        let fallback_id;
        let suffix = if short_id.is_empty() {
            fallback_id = blob_id.simple().to_string();
            &fallback_id[..8]
        } else {
            &short_id
        };
        format!("oarchat-image-{suffix}.png")
    } else if stem.to_ascii_lowercase().ends_with(".png") {
        stem.to_string()
    } else {
        format!("{stem}.png")
    }
}

pub fn handle_notebook_dropped_entries(
    store: ClientStore,
    note_id: Uuid,
    entries: Vec<(String, String, Vec<u8>)>,
) {
    handle_notebook_dropped_entries_with_pre_rejected(
        store,
        note_id,
        entries,
        Vec::new(),
        Vec::new(),
    );
}

fn handle_notebook_dropped_entries_with_pre_rejected(
    store: ClientStore,
    note_id: Uuid,
    entries: Vec<(String, String, Vec<u8>)>,
    mut rejected_imgs: Vec<crate::state::RejectedUploadFile>,
    mut rejected_mds: Vec<crate::state::RejectedUploadFile>,
) {
    use crate::state::{
        MAX_NOTEBOOK_MD_IMPORT_BYTES, RejectedUploadFile, UploadQuotaBlockReason as QReason,
        UploadQuotaSource as QSource,
    };
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    let img_max = store.effective_notebook_image_max_bytes_untracked();
    let quota_snap = store.workspace_storage_quota_snapshot_untracked();
    if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
        store.present_upload_quota_blocked(
            QSource::NotebookImage,
            QReason::WorkspaceFrozen,
            Vec::new(),
            0,
            img_max,
            None,
        );
        return;
    }
    let mut rem_storage = quota_snap
        .as_ref()
        .filter(|q| q.quota_bytes > 0)
        .map(|q| q.remaining_bytes);
    let mut md_imports: Vec<(String, Vec<u8>)> = Vec::new();
    let mut image_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut img_storage_needed = 0u64;
    let mut md_storage_needed = 0u64;
    for (name, mime, bytes) in entries {
        if bytes.is_empty() {
            continue;
        }
        let sz = bytes.len() as u64;
        if is_markdown_import_file(&name, &mime) {
            if sz > MAX_NOTEBOOK_MD_IMPORT_BYTES {
                rejected_mds.push(RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: QReason::SingleFileLimitExceeded,
                });
                continue;
            }
            // Check per-batch cap before deducting remaining storage quota so
            // dropped files beyond the batch limit never starve valid files.
            if md_imports.len() >= MAX_NOTEBOOK_MD_IMPORT_BATCH {
                continue;
            }
            if let Some(ref mut rem) = rem_storage {
                if sz > *rem {
                    md_storage_needed = md_storage_needed.saturating_add(sz);
                    rejected_mds.push(RejectedUploadFile {
                        name,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceStorageExceeded,
                    });
                    continue;
                }
                *rem = rem.saturating_sub(sz);
            }
            md_imports.push((name, bytes));
        } else if crate::attachments::is_raster_image_attachment(&name, &mime) {
            if sz > img_max {
                rejected_imgs.push(RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: QReason::SingleFileLimitExceeded,
                });
                continue;
            }
            if image_files.len() >= MAX_NOTEBOOK_IMAGE_BATCH {
                continue;
            }
            if let Some(ref mut rem) = rem_storage {
                if sz > *rem {
                    img_storage_needed = img_storage_needed.saturating_add(sz);
                    rejected_imgs.push(RejectedUploadFile {
                        name,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceStorageExceeded,
                    });
                    continue;
                }
                *rem = rem.saturating_sub(sz);
            }
            image_files.push((name, bytes));
        }
    }
    let accepted = image_files.len() + md_imports.len();
    if !image_files.is_empty() {
        ingest_raw_images_into_note(store, note_id, image_files);
    }
    let has_img_rej = !rejected_imgs.is_empty();
    let has_img_single_limit = rejected_imgs
        .iter()
        .any(|f| f.reason == QReason::SingleFileLimitExceeded);
    let total_storage_needed = img_storage_needed.saturating_add(md_storage_needed);
    let mut all_rejected = rejected_imgs;
    all_rejected.extend(rejected_mds);
    if !all_rejected.is_empty() {
        let primary = if all_rejected
            .iter()
            .all(|f| f.reason == QReason::WorkspaceStorageExceeded)
        {
            QReason::WorkspaceStorageExceeded
        } else {
            QReason::SingleFileLimitExceeded
        };
        let (source, max_bytes) = if primary == QReason::SingleFileLimitExceeded {
            if has_img_single_limit {
                (QSource::NotebookImage, img_max)
            } else {
                (QSource::NotebookMarkdown, MAX_NOTEBOOK_MD_IMPORT_BYTES)
            }
        } else if has_img_rej {
            (QSource::NotebookImage, img_max)
        } else {
            (QSource::NotebookMarkdown, MAX_NOTEBOOK_MD_IMPORT_BYTES)
        };
        store.present_upload_quota_blocked(
            source,
            primary,
            all_rejected,
            accepted,
            max_bytes,
            (total_storage_needed > 0).then_some(total_storage_needed),
        );
    }
    if !md_imports.is_empty() {
        let sgen = store.session_generation.get_untracked();
        let ws_id = store.active_workspace_id.get_untracked();
        spawn_app(async move {
            // Offload NUL-byte scanning and UTF-8 validation off the UI thread (#046).
            let decoded: Vec<(String, String)> = run_cpu_task(move || {
                md_imports
                    .into_iter()
                    .filter_map(|(name, bytes)| {
                        if bytes.contains(&0) {
                            return None;
                        }
                        String::from_utf8(bytes).ok().map(|text| (name, text))
                    })
                    .collect()
            })
            .await;
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || !nb.is_unlocked_untracked()
            {
                return;
            }
            for (name, text) in decoded {
                import_markdown_text_as_note(store, &name, &text);
            }
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn decode_file_uri_to_path(uri: &str) -> Option<std::path::PathBuf> {
    crate::composer::decode_file_uri_to_path(uri)
}

pub fn handle_notebook_file_drop(store: ClientStore, note_id: Uuid, ev: &FileDropEvent) {
    use crate::state::{
        MAX_NOTEBOOK_MD_IMPORT_BYTES, RejectedUploadFile, UploadQuotaBlockReason as QReason,
        UploadQuotaSource as QSource,
    };
    let nb = store.notebook;
    nb.drag_hover.set(false);
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    let img_max = store.effective_notebook_image_max_bytes_untracked();
    if store.is_workspace_read_only_frozen_untracked() {
        store.present_upload_quota_blocked(
            QSource::NotebookImage,
            QReason::WorkspaceFrozen,
            Vec::new(),
            0,
            img_max,
            None,
        );
        return;
    }
    if !ev.files.is_empty() {
        let mut to_copy: Vec<(String, String, nsh_core::ImageData)> = Vec::new();
        let mut pre_rejected_imgs: Vec<RejectedUploadFile> = Vec::new();
        let mut pre_rejected_mds: Vec<RejectedUploadFile> = Vec::new();
        for f in &ev.files {
            let is_md = is_markdown_import_file(&f.name, &f.mime);
            let limit = if is_md {
                MAX_NOTEBOOK_MD_IMPORT_BYTES
            } else {
                img_max
            };
            match f.status {
                nsh_core::picker::PickedStatus::Read => {
                    let declared_len = f.len.max(f.data.bytes().len() as u64);
                    if declared_len > limit {
                        let rej = RejectedUploadFile {
                            name: f.name.clone(),
                            size_bytes: Some(declared_len),
                            reason: QReason::SingleFileLimitExceeded,
                        };
                        if is_md {
                            pre_rejected_mds.push(rej);
                        } else {
                            pre_rejected_imgs.push(rej);
                        }
                        continue;
                    }
                    to_copy.push((f.name.clone(), f.mime.clone(), f.data.clone()));
                }
                nsh_core::picker::PickedStatus::TooLarge => {
                    let rej = RejectedUploadFile {
                        name: f.name.clone(),
                        size_bytes: (f.len > 0).then_some(f.len),
                        reason: QReason::SingleFileLimitExceeded,
                    };
                    if is_md {
                        pre_rejected_mds.push(rej);
                    } else {
                        pre_rejected_imgs.push(rej);
                    }
                }
                _ => {}
            }
        }
        if to_copy.is_empty() {
            handle_notebook_dropped_entries_with_pre_rejected(
                store,
                note_id,
                Vec::new(),
                pre_rejected_imgs,
                pre_rejected_mds,
            );
        } else {
            let sgen = store.session_generation.get_untracked();
            let ws_id = store.active_workspace_id.get_untracked();
            spawn_app(async move {
                let entries = run_cpu_task(move || {
                    to_copy
                        .into_iter()
                        .map(|(name, mime, data)| (name, mime, data.bytes().to_vec()))
                        .collect::<Vec<_>>()
                })
                .await;
                if store.session_generation.get_untracked() != sgen
                    || store.active_workspace_id.get_untracked() != ws_id
                    || !nb.is_unlocked_untracked()
                {
                    return;
                }
                handle_notebook_dropped_entries_with_pre_rejected(
                    store,
                    note_id,
                    entries,
                    pre_rejected_imgs,
                    pre_rejected_mds,
                );
            });
        }
        #[cfg(not(target_arch = "wasm32"))]
        return;
    }
    #[cfg(not(target_arch = "wasm32"))]
    if !ev.uris.is_empty() {
        let sgen = store.session_generation.get_untracked();
        let ws_id = store.active_workspace_id.get_untracked();
        let decoded_uris: Vec<(std::path::PathBuf, String)> = ev
            .uris
            .iter()
            .enumerate()
            .take(MAX_NOTEBOOK_IMAGE_BATCH)
            .filter_map(|(i, u)| {
                let p = decode_file_uri_to_path(u)?;
                if !crate::composer::is_safe_local_file_path(&p) {
                    return None;
                }
                let mime = ev.mime_types.get(i).cloned().unwrap_or_default();
                Some((p, mime))
            })
            .collect();
        if decoded_uris.is_empty() {
            return;
        }
        spawn_app(async move {
            let (valid_paths, valid_sizes, overs_imgs, overs_mds) = run_cpu_task(move || {
                let mut paths: Vec<(String, String)> = Vec::new();
                let mut sizes: Vec<u64> = Vec::new();
                let mut overs_i: Vec<(String, u64)> = Vec::new();
                let mut overs_m: Vec<(String, u64)> = Vec::new();
                for (path, mime) in decoded_uris {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("file")
                        .to_string();
                    let is_md = is_markdown_import_file(&name, &mime);
                    if !is_md && !crate::attachments::is_raster_image_attachment(&name, &mime) {
                        continue;
                    }
                    let Ok(meta) = std::fs::metadata(&path) else {
                        continue;
                    };
                    if !meta.is_file() {
                        continue;
                    }
                    let sz = meta.len();
                    if sz == 0 {
                        continue;
                    }
                    if is_md {
                        if sz > MAX_NOTEBOOK_MD_IMPORT_BYTES {
                            overs_m.push((name, sz));
                            continue;
                        }
                    } else if sz > img_max {
                        overs_i.push((name, sz));
                        continue;
                    }
                    paths.push((path.to_string_lossy().into_owned(), mime));
                    sizes.push(sz);
                }
                (paths, sizes, overs_i, overs_m)
            })
            .await;
            if store.session_generation.get_untracked() != sgen
                || store.active_workspace_id.get_untracked() != ws_id
                || !nb.is_unlocked_untracked()
            {
                return;
            }
            if !valid_paths.is_empty() {
                let shared_channel_name = nb
                    .find_any_note(note_id)
                    .and_then(|n| n.channel_id)
                    .and_then(|cid| {
                        store.channels.with_untracked(|chs| {
                            chs.iter().find(|c| c.id == cid).map(|c| c.name.clone())
                        })
                    });
                store.overlay.set(Some(
                    crate::state::ActiveOverlay::ConfirmNotebookLocalFileDrop {
                        note_id,
                        paths: valid_paths,
                        file_sizes: valid_sizes,
                        shared_channel_name,
                    },
                ));
                return;
            }
            let mut all_rejected: Vec<RejectedUploadFile> = overs_imgs
                .into_iter()
                .map(|(name, sz)| RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: QReason::SingleFileLimitExceeded,
                })
                .collect();
            let has_img_rej = !all_rejected.is_empty();
            all_rejected.extend(overs_mds.into_iter().map(|(name, sz)| RejectedUploadFile {
                name,
                size_bytes: Some(sz),
                reason: QReason::SingleFileLimitExceeded,
            }));
            if !all_rejected.is_empty() {
                let limit_to_show = if has_img_rej {
                    img_max
                } else {
                    MAX_NOTEBOOK_MD_IMPORT_BYTES
                };
                store.present_upload_quota_blocked(
                    QSource::NotebookImage,
                    QReason::SingleFileLimitExceeded,
                    all_rejected,
                    0,
                    limit_to_show,
                    None,
                );
            }
        });
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn execute_confirmed_notebook_local_file_drop(
    store: ClientStore,
    note_id: Uuid,
    paths: Vec<(String, String)>,
) {
    use crate::state::{
        MAX_NOTEBOOK_MD_IMPORT_BYTES, RejectedUploadFile, UploadQuotaBlockReason as QReason,
        UploadQuotaSource as QSource,
    };
    let nb = store.notebook;
    if paths.is_empty() || !nb.is_unlocked_untracked() {
        return;
    }
    let img_max = store.effective_notebook_image_max_bytes_untracked();
    if store.is_workspace_read_only_frozen_untracked() {
        store.present_upload_quota_blocked(
            QSource::NotebookImage,
            QReason::WorkspaceFrozen,
            Vec::new(),
            0,
            img_max,
            None,
        );
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    spawn_app(async move {
        let (loaded_imgs, loaded_mds, overs_imgs, overs_mds) = run_cpu_task(move || {
            let mut imgs = Vec::new();
            let mut mds = Vec::new();
            let mut overs_i = Vec::new();
            let mut overs_m = Vec::new();
            for (path_str, mime) in paths.into_iter().take(MAX_NOTEBOOK_IMAGE_BATCH) {
                let path = std::path::Path::new(&path_str);
                if !crate::composer::is_safe_local_file_path(path) {
                    continue;
                }
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("file")
                    .to_string();
                let Ok(meta) = std::fs::metadata(path) else {
                    continue;
                };
                if !meta.is_file() {
                    continue;
                }
                let sz = meta.len();
                if is_markdown_import_file(&name, &mime) {
                    if sz > MAX_NOTEBOOK_MD_IMPORT_BYTES {
                        overs_m.push((name, sz));
                        continue;
                    }
                    if sz > 0
                        && let Ok(bytes) = std::fs::read(path)
                        && (bytes.len() as u64) <= MAX_NOTEBOOK_MD_IMPORT_BYTES
                        && !bytes.contains(&0)
                        && let Ok(text) = String::from_utf8(bytes)
                    {
                        mds.push((name, text));
                    }
                    continue;
                }
                if !crate::attachments::is_raster_image_attachment(&name, &mime) {
                    continue;
                }
                if sz > img_max {
                    overs_i.push((name, sz));
                    continue;
                }
                if sz > 0
                    && let Ok(bytes) = std::fs::read(path)
                    && (bytes.len() as u64) <= img_max
                {
                    imgs.push((name, bytes));
                }
            }
            (imgs, mds, overs_i, overs_m)
        })
        .await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        let quota_snap = store.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            store.present_upload_quota_blocked(
                QSource::NotebookImage,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                img_max,
                None,
            );
            return;
        }
        let mut rem_storage = quota_snap
            .as_ref()
            .filter(|q| q.quota_bytes > 0)
            .map(|q| q.remaining_bytes);
        let mut accepted_imgs: Vec<(String, Vec<u8>)> = Vec::new();
        let mut accepted_mds: Vec<(String, String)> = Vec::new();
        let mut rejected_imgs: Vec<RejectedUploadFile> = overs_imgs
            .into_iter()
            .map(|(name, sz)| RejectedUploadFile {
                name,
                size_bytes: Some(sz),
                reason: QReason::SingleFileLimitExceeded,
            })
            .collect();
        let mut rejected_mds: Vec<RejectedUploadFile> = overs_mds
            .into_iter()
            .map(|(name, sz)| RejectedUploadFile {
                name,
                size_bytes: Some(sz),
                reason: QReason::SingleFileLimitExceeded,
            })
            .collect();
        let mut storage_needed = 0u64;
        for (name, bytes) in loaded_imgs {
            if accepted_imgs.len() >= MAX_NOTEBOOK_IMAGE_BATCH {
                continue;
            }
            let sz = bytes.len() as u64;
            if let Some(ref mut rem) = rem_storage {
                if sz > *rem {
                    storage_needed = storage_needed.saturating_add(sz);
                    rejected_imgs.push(RejectedUploadFile {
                        name,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceStorageExceeded,
                    });
                    continue;
                }
                *rem = rem.saturating_sub(sz);
            }
            accepted_imgs.push((name, bytes));
        }
        for (name, text) in loaded_mds {
            if accepted_mds.len() >= MAX_NOTEBOOK_MD_IMPORT_BATCH {
                continue;
            }
            let sz = text.len() as u64;
            if let Some(ref mut rem) = rem_storage {
                if sz > *rem {
                    storage_needed = storage_needed.saturating_add(sz);
                    rejected_mds.push(RejectedUploadFile {
                        name,
                        size_bytes: Some(sz),
                        reason: QReason::WorkspaceStorageExceeded,
                    });
                    continue;
                }
                *rem = rem.saturating_sub(sz);
            }
            accepted_mds.push((name, text));
        }
        let accepted = accepted_imgs.len() + accepted_mds.len();
        if !accepted_imgs.is_empty() {
            ingest_raw_images_into_note(store, note_id, accepted_imgs);
        }
        for (name, text) in accepted_mds {
            import_markdown_text_as_note(store, &name, &text);
        }
        let has_img_rej = !rejected_imgs.is_empty();
        let has_img_single_limit = rejected_imgs
            .iter()
            .any(|f| f.reason == QReason::SingleFileLimitExceeded);
        let mut all_rejected = rejected_imgs;
        all_rejected.extend(rejected_mds);
        if !all_rejected.is_empty() {
            let primary = if all_rejected
                .iter()
                .all(|f| f.reason == QReason::WorkspaceStorageExceeded)
            {
                QReason::WorkspaceStorageExceeded
            } else {
                QReason::SingleFileLimitExceeded
            };
            let (source, max_bytes) = if primary == QReason::SingleFileLimitExceeded {
                if has_img_single_limit {
                    (QSource::NotebookImage, img_max)
                } else {
                    (QSource::NotebookMarkdown, MAX_NOTEBOOK_MD_IMPORT_BYTES)
                }
            } else if has_img_rej {
                (QSource::NotebookImage, img_max)
            } else {
                (QSource::NotebookMarkdown, MAX_NOTEBOOK_MD_IMPORT_BYTES)
            };
            store.present_upload_quota_blocked(
                source,
                primary,
                all_rejected,
                accepted,
                max_bytes,
                (storage_needed > 0).then_some(storage_needed),
            );
        }
    });
}

pub fn pick_and_insert_encrypted_images(store: ClientStore, note_id: Uuid) {
    use crate::state::{
        RejectedUploadFile, UploadQuotaBlockReason as QReason, UploadQuotaSource as QSource,
    };
    let nb = store.notebook;
    if !nb.is_unlocked_untracked() {
        store.show_toast(store.tr("notebookUnlockPrompt"), OpsToastTone::Info);
        return;
    }
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if note.is_locked_hidden() {
        return;
    }
    let img_max = store.effective_notebook_image_max_bytes_untracked();
    if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
        if q.is_frozen {
            store.present_upload_quota_blocked(
                QSource::NotebookImage,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                img_max,
                None,
            );
            return;
        }
        if q.quota_bytes > 0 && q.remaining_bytes == 0 {
            store.present_upload_quota_blocked(
                QSource::NotebookImage,
                QReason::WorkspaceStorageExceeded,
                Vec::new(),
                0,
                img_max,
                None,
            );
            return;
        }
    }
    let sgen = store.session_generation.get_untracked();
    let ws_id = store.active_workspace_id.get_untracked();
    let req = nsh_core::picker::FilePickRequest::new(true, MAX_NOTEBOOK_IMAGE_BATCH as u32)
        .max_size(img_max);
    let fut = nsh_core::prelude::pick_files(req);
    spawn_app(async move {
        let picked = fut.await;
        if store.session_generation.get_untracked() != sgen
            || store.active_workspace_id.get_untracked() != ws_id
            || !nb.is_unlocked_untracked()
        {
            return;
        }
        let quota_snap = store.workspace_storage_quota_snapshot_untracked();
        if quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
            store.present_upload_quota_blocked(
                QSource::NotebookImage,
                QReason::WorkspaceFrozen,
                Vec::new(),
                0,
                img_max,
                None,
            );
            return;
        }
        let mut rem_storage = quota_snap
            .as_ref()
            .filter(|q| q.quota_bytes > 0)
            .map(|q| q.remaining_bytes);
        let mut storage_needed = 0u64;
        let mut files: Vec<(String, Vec<u8>)> = Vec::new();
        let mut rejected: Vec<RejectedUploadFile> = Vec::new();
        for f in picked {
            match f.status {
                nsh_core::picker::PickedStatus::TooLarge => {
                    rejected.push(RejectedUploadFile {
                        name: f.name,
                        size_bytes: (f.len > 0).then_some(f.len),
                        reason: QReason::SingleFileLimitExceeded,
                    });
                }
                nsh_core::picker::PickedStatus::Read
                    if !f.data.bytes().is_empty()
                        && crate::attachments::is_raster_image_attachment(&f.name, &f.mime) =>
                {
                    if files.len() >= MAX_NOTEBOOK_IMAGE_BATCH {
                        continue;
                    }
                    let raw = f.data.bytes().to_vec();
                    let sz = raw.len() as u64;
                    if sz > img_max {
                        rejected.push(RejectedUploadFile {
                            name: f.name,
                            size_bytes: Some(sz),
                            reason: QReason::SingleFileLimitExceeded,
                        });
                    } else if let Some(ref mut rem) = rem_storage
                        && sz > *rem
                    {
                        storage_needed = storage_needed.saturating_add(sz);
                        rejected.push(RejectedUploadFile {
                            name: f.name,
                            size_bytes: Some(sz),
                            reason: QReason::WorkspaceStorageExceeded,
                        });
                    } else {
                        if let Some(ref mut rem) = rem_storage {
                            *rem = rem.saturating_sub(sz);
                        }
                        files.push((f.name, raw));
                    }
                }
                _ => {}
            }
        }
        let accepted = files.len();
        if !files.is_empty() {
            ingest_raw_images_into_note(store, note_id, files);
        }
        if !rejected.is_empty() {
            let primary = if rejected
                .iter()
                .all(|f| f.reason == QReason::WorkspaceStorageExceeded)
            {
                QReason::WorkspaceStorageExceeded
            } else {
                QReason::SingleFileLimitExceeded
            };
            store.present_upload_quota_blocked(
                QSource::NotebookImage,
                primary,
                rejected,
                accepted,
                img_max,
                (storage_needed > 0).then_some(storage_needed),
            );
        }
    });
}

/// Cooperatively runs EXIF stripping, downscaling, PNG encoding, and AEAD
/// encryption: single background task on native, staged `<= 3.5ms` cooperative
/// slices across animation frames on `--target web` (M4).
async fn strip_exif_and_encrypt_image_for_note_async(
    raw_bytes: Vec<u8>,
    filename: String,
    workspace_id: Uuid,
    note_id: Uuid,
) -> Result<PreparedEncryptedImage, String> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        run_cpu_task(move || {
            strip_exif_and_encrypt_image_for_note(&raw_bytes, &filename, workspace_id, note_id)
        })
        .await
    }
    #[cfg(target_arch = "wasm32")]
    {
        if raw_bytes.is_empty() || raw_bytes.len() > MAX_NOTEBOOK_IMAGE_BYTES {
            return Err("image_size_invalid".to_string());
        }
        // Offload decode, EXIF orientation/stripping, downscaling, and PNG encoding
        // to browser async `createImageBitmap` + `canvas.toBlob` (or row-sliced <= 3.5ms
        // cooperative fallback) so large single images never stall the Web UI thread.
        let (clean_orig_png, ow, oh, thumb_png, actual_tw, actual_th) =
            media::transcode_notebook_image_web_async(
                &raw_bytes,
                MAX_NOTEBOOK_IMAGE_EDGE,
                NOTEBOOK_THUMB_EDGE,
            )
            .await
            .ok_or_else(|| "image_decode_failed".to_string())?;

        let perf = web_sys::window().and_then(|w| w.performance());
        let now_ms = || perf.as_ref().map_or_else(js_sys::Date::now, |p| p.now());
        let mut slice_start = now_ms();

        let orig_blob_id = Uuid::new_v4();
        let thumb_blob_id = Uuid::new_v4();
        let dek = notebook_crypto::generate_blob_dek().map_err(|e| e.to_string())?;
        let orig_ctx = BlobCryptoContext {
            workspace_id,
            note_id,
            blob_id: orig_blob_id,
            kind: "original",
        };
        let thumb_ctx = BlobCryptoContext {
            workspace_id,
            note_id,
            blob_id: thumb_blob_id,
            kind: "thumbnail",
        };
        let mut enc_orig = notebook_crypto::encrypt_blob_bytes(&clean_orig_png, &dek, &orig_ctx)
            .map_err(|e| e.to_string())?;
        if now_ms() - slice_start >= 3.5 {
            nsh_core::prelude::next_frame().await;
            slice_start = now_ms();
        }

        let mut enc_thumb = notebook_crypto::encrypt_blob_bytes(&thumb_png, &dek, &thumb_ctx)
            .map_err(|e| e.to_string())?;
        if now_ms() - slice_start >= 3.5 {
            nsh_core::prelude::next_frame().await;
        }

        let orig_data_uri =
            media::bytes_to_data_uri_budgeted_wasm("image/png", &clean_orig_png).await;
        let preview_data_uri =
            media::bytes_to_data_uri_budgeted_wasm("image/png", &thumb_png).await;
        let caption = filename
            .rsplit_once('.')
            .map_or(filename.as_str(), |(stem, _)| stem)
            .trim()
            .chars()
            .take(80)
            .collect::<String>();

        Ok(PreparedEncryptedImage {
            orig_blob_id,
            thumb_blob_id,
            orig_cipher: std::mem::take(&mut enc_orig.ciphertext),
            orig_nonce_b64: std::mem::take(&mut enc_orig.nonce_b64),
            orig_sha256_hex: std::mem::take(&mut enc_orig.sha256_hex),
            thumb_cipher: std::mem::take(&mut enc_thumb.ciphertext),
            thumb_nonce_b64: std::mem::take(&mut enc_thumb.nonce_b64),
            thumb_sha256_hex: std::mem::take(&mut enc_thumb.sha256_hex),
            dek_b64: enc_orig.dek_b64.clone(),
            width: ow,
            height: oh,
            thumb_width: actual_tw,
            thumb_height: actual_th,
            plain_size_bytes: clean_orig_png.len() as u64,
            orig_data_uri,
            preview_data_uri,
            caption,
        })
    }
}

async fn cleanup_uploaded_note_blobs(store: ClientStore, sgen: u64, blob_ids: Vec<Uuid>) {
    if blob_ids.is_empty()
        || !store.live_mode.get_untracked()
        || store.session_generation.get_untracked() != sgen
        || !has_live_session(store)
    {
        return;
    }
    for bid in blob_ids {
        if store.session_generation.get_untracked() != sgen || !has_live_session(store) {
            break;
        }
        let _ = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/blobs/{bid}"),
            None,
        )
        .await;
    }
}

pub fn ingest_raw_images_into_note(
    store: ClientStore,
    note_id: Uuid,
    raw_files: Vec<(String, Vec<u8>)>,
) {
    let nb = store.notebook;
    let Some(note) = nb.find_active_note(note_id) else {
        return;
    };
    if !nb.is_unlocked_untracked() || note.is_locked_hidden() {
        return;
    }
    let ws_id = note.workspace_id;
    let sgen = store.session_generation.get_untracked();
    let live = store.live_mode.get_untracked();
    let img_max = store.effective_notebook_image_max_bytes_untracked();
    let quota_snap = store.workspace_storage_quota_snapshot_untracked();
    if live && quota_snap.as_ref().is_some_and(|q| q.is_frozen) {
        let rejected = raw_files
            .into_iter()
            .map(|(name, bytes)| crate::state::RejectedUploadFile {
                name,
                size_bytes: Some(bytes.len() as u64),
                reason: crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
            })
            .collect();
        store.present_upload_quota_blocked(
            crate::state::UploadQuotaSource::NotebookImage,
            crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
            rejected,
            0,
            img_max,
            None,
        );
        return;
    }
    let mut rem_storage = if live {
        quota_snap
            .as_ref()
            .filter(|q| q.quota_bytes > 0)
            .map(|q| q.remaining_bytes)
    } else {
        None
    };
    let mut eligible_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut pre_rejected: Vec<crate::state::RejectedUploadFile> = Vec::new();
    let mut pre_storage_needed = 0u64;
    for (name, bytes) in raw_files.into_iter().take(MAX_NOTEBOOK_IMAGE_BATCH) {
        let sz = bytes.len() as u64;
        if sz == 0 {
            continue;
        }
        if sz > img_max {
            pre_rejected.push(crate::state::RejectedUploadFile {
                name,
                size_bytes: Some(sz),
                reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
            });
            continue;
        }
        if let Some(ref mut rem) = rem_storage {
            if sz > *rem {
                pre_storage_needed = pre_storage_needed.saturating_add(sz);
                pre_rejected.push(crate::state::RejectedUploadFile {
                    name,
                    size_bytes: Some(sz),
                    reason: crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                });
                continue;
            }
            *rem = rem.saturating_sub(sz);
        }
        eligible_files.push((name, bytes));
    }
    if !pre_rejected.is_empty() {
        let primary = if pre_rejected
            .iter()
            .all(|f| f.reason == crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded)
        {
            crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
        } else {
            crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded
        };
        store.present_upload_quota_blocked(
            crate::state::UploadQuotaSource::NotebookImage,
            primary,
            pre_rejected,
            eligible_files.len(),
            img_max,
            (pre_storage_needed > 0).then_some(pre_storage_needed),
        );
        if eligible_files.is_empty() {
            return;
        }
    }
    let raw_files = eligible_files;
    nb.sync_status.set(NotebookSyncStatus::Syncing);

    struct StagedUploadedImage {
        item: NoteImageItem,
        orig_blob_id: Uuid,
        thumb_blob_id: Option<Uuid>,
        orig_uri: SharedString,
        thumb_uri: SharedString,
    }

    let is_target_note_writable = move || -> bool {
        store.session_generation.get_untracked() == sgen
            && store.active_workspace_id.get_untracked() == ws_id
            && nb.is_unlocked_untracked()
            && nb.notes.with_untracked(|all| {
                all.iter()
                    .any(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            })
    };

    spawn_app(async move {
        let mut prepared = Vec::new();
        let mut failed_count = 0usize;
        for (name, bytes) in raw_files.into_iter().take(MAX_NOTEBOOK_IMAGE_BATCH) {
            let res =
                strip_exif_and_encrypt_image_for_note_async(bytes, name, ws_id, note_id).await;
            if !is_target_note_writable() {
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                return;
            }
            match res {
                Ok(p) => prepared.push(p),
                Err(_) => failed_count += 1,
            }
        }
        if prepared.is_empty() {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            if failed_count > 0 {
                store.show_toast(store.tr("errUploadFailed"), OpsToastTone::Error);
            }
            return;
        }
        let mut staged: Vec<StagedUploadedImage> = Vec::with_capacity(prepared.len());
        let mut uploaded_blobs: Vec<Uuid> = Vec::new();
        let mut quota_rejected: Vec<crate::state::RejectedUploadFile> = Vec::new();
        let mut quota_needed_bytes: u64 = 0;
        let mut quota_frozen = false;
        let mut quota_needs_billing_refresh = false;
        for mut p in prepared {
            if !is_target_note_writable() {
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                if live {
                    cleanup_uploaded_note_blobs(store, sgen, uploaded_blobs).await;
                }
                return;
            }
            let orig_blob_id = p.orig_blob_id;
            let mut thumb_blob_id: Option<Uuid> = Some(p.thumb_blob_id);
            if live {
                if !has_live_session(store) {
                    failed_count += 1;
                    continue;
                }
                let cipher_len = p.orig_cipher.len() as u64;
                if cipher_len > img_max {
                    quota_rejected.push(crate::state::RejectedUploadFile {
                        name: p.caption.clone(),
                        size_bytes: Some(cipher_len),
                        reason: crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                    });
                    continue;
                }
                if let Some(q) = store.workspace_storage_quota_snapshot_untracked() {
                    if q.is_frozen {
                        quota_frozen = true;
                        quota_rejected.push(crate::state::RejectedUploadFile {
                            name: p.caption.clone(),
                            size_bytes: Some(cipher_len),
                            reason: crate::state::UploadQuotaBlockReason::WorkspaceFrozen,
                        });
                        break;
                    }
                    if q.quota_bytes > 0 && cipher_len > q.remaining_bytes {
                        quota_needed_bytes = quota_needed_bytes.saturating_add(cipher_len);
                        quota_rejected.push(crate::state::RejectedUploadFile {
                            name: p.caption.clone(),
                            size_bytes: Some(cipher_len),
                            reason: crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded,
                        });
                        continue;
                    }
                }
                let created_orig = authed_request_typed::<NotebookBlobDto>(
                    store,
                    "POST",
                    &format!("/v1/notebooks/{note_id}/blobs"),
                    Some(json!(CreateNotebookBlobRequest {
                        id: Some(orig_blob_id),
                        kind: "original".into(),
                        size_bytes: cipher_len as i64,
                        sha256_hex: p.orig_sha256_hex.clone(),
                        width: Some(p.width as i32),
                        height: Some(p.height as i32),
                        nonce_b64: p.orig_nonce_b64.clone(),
                    })),
                )
                .await;
                let b_orig = match created_orig {
                    Ok(b) => b,
                    Err(e)
                        if matches!(
                            e.code.as_str(),
                            "file_too_large"
                                | "blob_too_large"
                                | "payload_too_large"
                                | "storage_quota_exceeded"
                                | "workspace_read_only_frozen"
                                | "workspace_frozen"
                        ) =>
                    {
                        let reason = match e.code.as_str() {
                            "storage_quota_exceeded" => {
                                quota_needed_bytes = quota_needed_bytes.saturating_add(cipher_len);
                                crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
                            }
                            "workspace_read_only_frozen" | "workspace_frozen" => {
                                quota_frozen = true;
                                crate::state::UploadQuotaBlockReason::WorkspaceFrozen
                            }
                            _ => crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded,
                        };
                        quota_rejected.push(crate::state::RejectedUploadFile {
                            name: p.caption.clone(),
                            size_bytes: Some(cipher_len),
                            reason,
                        });
                        quota_needs_billing_refresh = true;
                        if quota_frozen {
                            break;
                        }
                        continue;
                    }
                    Err(_) => {
                        failed_count += 1;
                        continue;
                    }
                };
                if put_authed_bytes_with_refresh(
                    store,
                    &format!("/v1/notebooks/blobs/{}/content", b_orig.id),
                    "application/octet-stream",
                    std::mem::take(&mut p.orig_cipher),
                )
                .await
                .is_err()
                {
                    let _ = authed_request_typed::<serde_json::Value>(
                        store,
                        "DELETE",
                        &format!("/v1/notebooks/blobs/{}", b_orig.id),
                        None,
                    )
                    .await;
                    failed_count += 1;
                    continue;
                }
                if let Ok(delta) = i64::try_from(cipher_len) {
                    store.adjust_local_storage_used_bytes(delta);
                }
                uploaded_blobs.push(b_orig.id);
                // Thumbnail upload is best-effort; if it fails, omit thumb_blob_id
                // so readers fall back cleanly to the uploaded original blob.
                let thumb_cipher_len = p.thumb_cipher.len() as u64;
                let thumb_ok = match authed_request_typed::<NotebookBlobDto>(
                    store,
                    "POST",
                    &format!("/v1/notebooks/{note_id}/blobs"),
                    Some(json!(CreateNotebookBlobRequest {
                        id: Some(p.thumb_blob_id),
                        kind: "thumbnail".into(),
                        size_bytes: thumb_cipher_len as i64,
                        sha256_hex: p.thumb_sha256_hex.clone(),
                        width: Some(p.thumb_width as i32),
                        height: Some(p.thumb_height as i32),
                        nonce_b64: p.thumb_nonce_b64.clone(),
                    })),
                )
                .await
                {
                    Ok(b_thumb) => {
                        if put_authed_bytes_with_refresh(
                            store,
                            &format!("/v1/notebooks/blobs/{}/content", b_thumb.id),
                            "application/octet-stream",
                            std::mem::take(&mut p.thumb_cipher),
                        )
                        .await
                        .is_ok()
                        {
                            if let Ok(delta) = i64::try_from(thumb_cipher_len) {
                                store.adjust_local_storage_used_bytes(delta);
                            }
                            uploaded_blobs.push(b_thumb.id);
                            true
                        } else {
                            let _ = authed_request_typed::<serde_json::Value>(
                                store,
                                "DELETE",
                                &format!("/v1/notebooks/blobs/{}", b_thumb.id),
                                None,
                            )
                            .await;
                            false
                        }
                    }
                    Err(_) => false,
                };
                if !thumb_ok {
                    thumb_blob_id = None;
                }
            }

            if !is_target_note_writable() {
                if store.session_generation.get_untracked() == sgen
                    && store.active_workspace_id.get_untracked() == ws_id
                {
                    nb.sync_status.set(NotebookSyncStatus::Synced);
                }
                if live {
                    cleanup_uploaded_note_blobs(store, sgen, uploaded_blobs).await;
                }
                return;
            }
            // Defer RAM cache & note insertion until the entire batch finishes
            // and target note writability is re-verified (#007).
            let thumb_uri: SharedString = p.preview_data_uri.clone().into();
            let orig_uri: SharedString = p.orig_data_uri.clone().into();
            let item = new_image_item_placeholder(
                orig_blob_id,
                thumb_blob_id,
                std::mem::take(&mut p.orig_nonce_b64),
                thumb_blob_id.map(|_| std::mem::take(&mut p.thumb_nonce_b64)),
                std::mem::take(&mut p.dek_b64),
                std::mem::take(&mut p.caption),
                p.width,
                p.height,
                p.plain_size_bytes,
                if live {
                    None
                } else {
                    Some(std::mem::take(&mut p.orig_data_uri))
                },
            );
            staged.push(StagedUploadedImage {
                item,
                orig_blob_id,
                thumb_blob_id,
                orig_uri,
                thumb_uri,
            });
        }

        if !is_target_note_writable() {
            if store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
            {
                nb.sync_status.set(NotebookSyncStatus::Synced);
            }
            if live {
                cleanup_uploaded_note_blobs(store, sgen, uploaded_blobs).await;
            }
            return;
        }
        if staged.is_empty() {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            if quota_needs_billing_refresh {
                crate::live_api::fetch_workspace_billing(store);
            }
            let has_quota_rej = !quota_rejected.is_empty();
            if has_quota_rej {
                let primary = if quota_frozen {
                    crate::state::UploadQuotaBlockReason::WorkspaceFrozen
                } else if quota_rejected.iter().all(|f| {
                    f.reason == crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
                }) {
                    crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
                } else {
                    crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded
                };
                store.present_upload_quota_blocked(
                    crate::state::UploadQuotaSource::NotebookImage,
                    primary,
                    quota_rejected,
                    0,
                    img_max,
                    (quota_needed_bytes > 0).then_some(quota_needed_bytes),
                );
            }
            if failed_count > 0 && !has_quota_rej {
                store.show_toast(store.tr("errUploadFailed"), OpsToastTone::Error);
            }
            return;
        }
        // Flush any pending Markdown source edits before appending image blocks so
        // unsynced typing in MarkdownSource mode is never overwritten.
        if nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource
            && nb.active_note_id.get_untracked() == Some(note_id)
        {
            flush_markdown_source_if_active(store, Some(note_id));
        }
        let count = staged.len();
        let items: Vec<NoteImageItem> = staged.iter().map(|s| s.item.clone()).collect();
        let mut applied = false;
        nb.notes.update(|all| {
            if let Some(n) = all
                .iter_mut()
                .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
            {
                if let Some(NoteBlock::Images {
                    layout,
                    items: existing,
                    ..
                }) = n.payload.blocks.last_mut()
                    && existing.len() < 4
                {
                    existing.extend(items);
                    if existing.len() > 1 {
                        *layout = "cols-2".to_string();
                    }
                } else {
                    let layout = if items.len() > 1 { "cols-2" } else { "single" };
                    n.payload.blocks.push(NoteBlock::Images {
                        id: format!("imgb_{}", Uuid::new_v4().simple()),
                        layout: layout.to_string(),
                        items,
                    });
                }
                n.updated_at = Utc::now();
                applied = true;
            }
        });
        if !applied {
            nb.sync_status.set(NotebookSyncStatus::Synced);
            if live {
                cleanup_uploaded_note_blobs(store, sgen, uploaded_blobs).await;
            }
            return;
        }
        // Store full-res <= 2560px URI in `full_image_uris` and 640px thumb
        // URI in `decrypted_image_uris` (never pollute full-res cache with thumb!),
        // only after confirming the note itself was updated (#007).
        for s in &staged {
            nb.full_image_uris
                .insert(s.orig_blob_id, s.orig_uri.clone(), s.orig_uri.len());
            nb.decrypted_image_uris
                .insert(s.orig_blob_id, s.thumb_uri.clone(), s.thumb_uri.len());
            if let Some(tid) = s.thumb_blob_id {
                nb.decrypted_image_uris
                    .insert(tid, s.thumb_uri.clone(), s.thumb_uri.len());
            }
        }
        nb.md_preserved_images.with(|map| {
            for s in &staged {
                map.insert(s.item.id.clone(), s.item.clone());
                map.insert(s.item.blob_id.to_string(), s.item.clone());
            }
        });
        if nb.active_note_id.get_untracked() == Some(note_id) {
            nb.sync_md_source_draft_for_active();
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
        if quota_needs_billing_refresh {
            crate::live_api::fetch_workspace_billing(store);
        }
        let has_quota_rej = !quota_rejected.is_empty();
        if has_quota_rej {
            let primary = if quota_frozen {
                crate::state::UploadQuotaBlockReason::WorkspaceFrozen
            } else if quota_rejected
                .iter()
                .all(|f| f.reason == crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded)
            {
                crate::state::UploadQuotaBlockReason::WorkspaceStorageExceeded
            } else {
                crate::state::UploadQuotaBlockReason::SingleFileLimitExceeded
            };
            store.present_upload_quota_blocked(
                crate::state::UploadQuotaSource::NotebookImage,
                primary,
                quota_rejected,
                count,
                img_max,
                (quota_needed_bytes > 0).then_some(quota_needed_bytes),
            );
        }
        if failed_count > 0 {
            store.show_toast(store.tr("errUploadFailed"), OpsToastTone::Warning);
        } else if !has_quota_rej {
            store.show_toast(
                store.tr_plural("notebookImageInsertedToast", count as i64, &[]),
                OpsToastTone::Success,
            );
        }
    });
}

pub(crate) fn resolve_blob_owner_context_for_item(
    store: ClientStore,
    item: Option<&NoteImageItem>,
    blob_id: Uuid,
    kind: &'static str,
) -> BlobCryptoContext<'static> {
    let nb = store.notebook;
    if let Some(im) = item
        && let Some(explicit_owner) = im.owner_note_id
    {
        return BlobCryptoContext {
            workspace_id: store.active_workspace_id.get_untracked(),
            note_id: explicit_owner,
            blob_id,
            kind,
        };
    }
    let found = nb.notes.with_untracked(|all| {
        let mut fallback: Option<(Uuid, Uuid)> = None;
        for n in all {
            for b in &n.payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        if im.blob_id == blob_id || im.thumb_blob_id == Some(blob_id) {
                            if im.owner_note_id.is_none() {
                                // Prefer the true original owning note over conflict copies (#013).
                                return Some((n.workspace_id, n.id));
                            }
                            if fallback.is_none() {
                                fallback = Some((n.workspace_id, im.owner_note_id.unwrap_or(n.id)));
                            }
                        }
                    }
                }
            }
        }
        fallback
    });
    let (workspace_id, note_id) = found.unwrap_or_else(|| {
        (
            store.active_workspace_id.get_untracked(),
            nb.active_note_id.get_untracked().unwrap_or_default(),
        )
    });
    BlobCryptoContext {
        workspace_id,
        note_id,
        blob_id,
        kind,
    }
}

/// Returns the relative API path for uploading an encrypted notebook blob's
/// ciphertext via `put_authed_bytes_with_refresh` (`W2b-01`).
pub(crate) fn notebook_blob_content_upload_path(blob_id: Uuid) -> String {
    format!("/v1/notebooks/blobs/{blob_id}/content")
}

struct ConflictReencryptGuard {
    nb: NotebookClientState,
    note_id: Uuid,
}

impl Drop for ConflictReencryptGuard {
    fn drop(&mut self) {
        self.nb.in_flight_conflict_reencrypts.with(|s| {
            s.remove(&self.note_id);
        });
    }
}

fn is_conflict_note_eligible_for_reencrypt(
    nb: NotebookClientState,
    conflict_note_id: Uuid,
) -> bool {
    if !nb.is_unlocked_untracked()
        || nb
            .pending_offline_deletes
            .with(|s| s.contains(&conflict_note_id))
        || nb.in_flight_deletes.with(|s| s.contains(&conflict_note_id))
        || nb
            .pending_note_trash_ops
            .with(|m| m.get(&conflict_note_id).copied() == Some(true))
    {
        return false;
    }
    nb.notes.with_untracked(|all| {
        all.iter()
            .any(|n| n.id == conflict_note_id && !n.is_trashed() && !n.is_locked_hidden())
    })
}

fn conflict_item_still_present(
    nb: NotebookClientState,
    conflict_note_id: Uuid,
    item_id: &str,
    orig_blob_id: Uuid,
) -> bool {
    nb.notes.with_untracked(|all| {
        all.iter()
            .find(|n| n.id == conflict_note_id && !n.is_trashed() && !n.is_locked_hidden())
            .is_some_and(|n| {
                n.payload.blocks.iter().any(|b| match b {
                    NoteBlock::Images { items, .. } => items.iter().any(|im| {
                        im.id == item_id
                            && im.blob_id == orig_blob_id
                            && im.owner_note_id.is_some_and(|oid| oid != conflict_note_id)
                    }),
                    _ => false,
                })
            })
    })
}

async fn cleanup_orphan_conflict_blobs(
    store: ClientStore,
    sgen: u64,
    orig_blob: Option<Uuid>,
    thumb_blob: Option<Uuid>,
) {
    if store.session_generation.get_untracked() != sgen || !has_live_session(store) {
        return;
    }
    for bid in orig_blob.into_iter().chain(thumb_blob) {
        let _ = authed_request_typed::<serde_json::Value>(
            store,
            "DELETE",
            &format!("/v1/notebooks/blobs/{bid}"),
            None,
        )
        .await;
    }
}

/// Scans unlocked active notes for conflict-copy images still sharing an
/// original note's blob (`owner_note_id != note.id`) and resumes background
/// independent re-encryption (W2b-09).
pub(super) fn resume_pending_conflict_image_reencryptions(store: ClientStore) {
    let nb = store.notebook;
    if !has_live_session(store) || !nb.is_unlocked_untracked() {
        return;
    }
    let ws_id = store.active_workspace_id.get_untracked();
    if ws_id.is_nil() {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let candidates: Vec<Uuid> = nb.notes.with_untracked(|all| {
        all.iter()
            .filter(|n| {
                !n.is_trashed()
                    && !n.is_locked_hidden()
                    && !nb.pending_offline_creates.with(|s| s.contains(&n.id))
                    && !nb.in_flight_creates.with(|s| s.contains(&n.id))
                    && !nb.pending_offline_deletes.with(|s| s.contains(&n.id))
                    && !nb.in_flight_deletes.with(|s| s.contains(&n.id))
                    && nb
                        .pending_note_trash_ops
                        .with(|m| m.get(&n.id).copied() != Some(true))
                    && n.payload.blocks.iter().any(|b| match b {
                        NoteBlock::Images { items, .. } => items
                            .iter()
                            .any(|im| im.owner_note_id.is_some_and(|oid| oid != n.id)),
                        _ => false,
                    })
            })
            .map(|n| n.id)
            .collect()
    });
    for nid in candidates {
        reencrypt_cloned_conflict_images_async(store, nid, ws_id, sgen);
    }
}

/// Cooperatively decodes a `data:...;base64,...` URI into a zeroized byte
/// buffer: offloads to `run_cpu_task` on native and yields `>= 3.5ms` slices
/// every 48 KiB chunk on `--target web` while re-checking `still_valid` (W3-F8, W6-13).
async fn decode_base64_data_uri_bytes_cooperative(
    uri: String,
    still_valid: impl Fn() -> bool,
) -> Option<zeroize::Zeroizing<Vec<u8>>> {
    let owned = zeroize::Zeroizing::new(uri);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = still_valid;
        run_cpu_task(move || {
            let (_, b64) = owned.split_once("base64,")?;
            use base64::Engine as _;
            base64::engine::general_purpose::STANDARD
                .decode(b64.trim())
                .ok()
                .map(zeroize::Zeroizing::new)
        })
        .await
    }
    #[cfg(target_arch = "wasm32")]
    {
        let (_, b64_part) = owned.split_once("base64,")?;
        use base64::Engine as _;
        let trimmed = b64_part.trim();
        let clean_bytes: zeroize::Zeroizing<Vec<u8>> =
            zeroize::Zeroizing::new(if trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
                trimmed
                    .bytes()
                    .filter(|b| !b.is_ascii_whitespace())
                    .collect()
            } else {
                trimmed.as_bytes().to_vec()
            });
        let perf = web_sys::window().and_then(|w| w.performance());
        let now_ms = || perf.as_ref().map_or_else(js_sys::Date::now, |p| p.now());
        let mut slice_start = now_ms();
        let mut raw = zeroize::Zeroizing::new(Vec::with_capacity((clean_bytes.len() / 4) * 3));
        const CHUNK_B64_BYTES: usize = 48 * 1024;
        for chunk in clean_bytes.chunks(CHUNK_B64_BYTES) {
            if base64::engine::general_purpose::STANDARD
                .decode_vec(chunk, &mut raw)
                .is_err()
            {
                return None;
            }
            if now_ms() - slice_start >= 3.5 {
                nsh_core::prelude::next_frame().await;
                if !still_valid() {
                    return None;
                }
                slice_start = now_ms();
            }
        }
        Some(raw)
    }
}

/// Re-encrypts and uploads independent blobs for any images cloned into a
/// private Conflict Copy (`owner_note_id != conflict_note_id`), decoupling the
/// conflict copy's images from the original note's AEAD AAD & blob lifecycle
/// (#013, W2b-01, W2b-09, W2b-21).
pub(super) fn reencrypt_cloned_conflict_images_async(
    store: ClientStore,
    conflict_note_id: Uuid,
    ws_id: Uuid,
    sgen: u64,
) {
    let nb = store.notebook;
    if !has_live_session(store) || !is_conflict_note_eligible_for_reencrypt(nb, conflict_note_id) {
        return;
    }
    let cloned_items: Vec<(NoteImageItem, Uuid)> = nb.notes.with_untracked(|all| {
        let Some(note) = all
            .iter()
            .find(|n| n.id == conflict_note_id && !n.is_trashed() && !n.is_locked_hidden())
        else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for b in &note.payload.blocks {
            if let NoteBlock::Images { items, .. } = b {
                for im in items {
                    if let Some(oid) = im.owner_note_id
                        && oid != conflict_note_id
                    {
                        out.push((im.clone(), oid));
                    }
                }
            }
        }
        out
    });
    if cloned_items.is_empty() {
        return;
    }
    if !nb
        .in_flight_conflict_reencrypts
        .with(|s| s.insert(conflict_note_id))
    {
        return;
    }
    let guard = ConflictReencryptGuard {
        nb,
        note_id: conflict_note_id,
    };
    let base = store.api_base_url.get_untracked();
    spawn_app(async move {
        let _guard = guard;
        let note_still_eligible = move || {
            store.session_generation.get_untracked() == sgen
                && store.active_workspace_id.get_untracked() == ws_id
                && is_conflict_note_eligible_for_reencrypt(nb, conflict_note_id)
        };
        for (item, orig_owner_id) in cloned_items {
            if !note_still_eligible() {
                return;
            }
            // Single-item deletion must ONLY skip this image, never abort the
            // remaining cloned images in the conflict copy (W6-12).
            if !conflict_item_still_present(nb, conflict_note_id, &item.id, item.blob_id) {
                continue;
            }
            // 1. Acquire decrypted original bytes (zeroized on drop, W2b-21, W6-13).
            let cached_full = nb.full_image_uris.get_untracked(&item.blob_id).or_else(|| {
                safe_notebook_local_preview_uri(
                    store.live_mode.get_untracked(),
                    item.local_preview_b64.as_deref(),
                )
                .map(|s| SharedString::from(s.to_string()))
            });
            let orig_plain: Option<zeroize::Zeroizing<Vec<u8>>> = if let Some(uri_str) = cached_full
            {
                let item_id_c = item.id.clone();
                let item_blob_c = item.blob_id;
                decode_base64_data_uri_bytes_cooperative(uri_str.to_string(), move || {
                    note_still_eligible()
                        && conflict_item_still_present(
                            nb,
                            conflict_note_id,
                            &item_id_c,
                            item_blob_c,
                        )
                })
                .await
            } else {
                let url = format!(
                    "{}/v1/notebooks/blobs/{}/content",
                    base.trim_end_matches('/'),
                    item.blob_id
                );
                match fetch_authed_bytes_bounded_with_refresh(
                    store,
                    &base,
                    url,
                    HttpCache::NoStore,
                    MAX_NOTEBOOK_IMAGE_BYTES,
                )
                .await
                {
                    Ok(ct) => {
                        let nonce = item.nonce_b64.clone();
                        let dek = zeroize::Zeroizing::new(item.dek_b64.clone());
                        let bctx = BlobCryptoContext {
                            workspace_id: ws_id,
                            note_id: orig_owner_id,
                            blob_id: item.blob_id,
                            kind: "original",
                        };
                        run_cpu_task(move || {
                            notebook_crypto::decrypt_blob_bytes(&ct, &nonce, &dek, &bctx)
                                .ok()
                                .map(zeroize::Zeroizing::new)
                        })
                        .await
                    }
                    Err(_) => None,
                }
            };
            if !note_still_eligible() {
                return;
            }
            if !conflict_item_still_present(nb, conflict_note_id, &item.id, item.blob_id) {
                continue;
            }
            let Some(orig_bytes) = orig_plain else {
                continue;
            };
            let thumb_bytes: Option<zeroize::Zeroizing<Vec<u8>>> = if let Some(tid) =
                item.thumb_blob_id
                && let Some(ref tnonce) = item.thumb_nonce_b64
            {
                let url = format!(
                    "{}/v1/notebooks/blobs/{tid}/content",
                    base.trim_end_matches('/')
                );
                match fetch_authed_bytes_bounded_with_refresh(
                    store,
                    &base,
                    url,
                    HttpCache::NoStore,
                    MAX_NOTEBOOK_IMAGE_BYTES,
                )
                .await
                {
                    Ok(ct) => {
                        let tnonce_c = tnonce.clone();
                        let dek = zeroize::Zeroizing::new(item.dek_b64.clone());
                        let bctx = BlobCryptoContext {
                            workspace_id: ws_id,
                            note_id: orig_owner_id,
                            blob_id: tid,
                            kind: "thumbnail",
                        };
                        run_cpu_task(move || {
                            notebook_crypto::decrypt_blob_bytes(&ct, &tnonce_c, &dek, &bctx)
                                .ok()
                                .map(zeroize::Zeroizing::new)
                        })
                        .await
                    }
                    Err(_) => None,
                }
            } else {
                None
            };

            let new_blob_id = Uuid::new_v4();
            let new_thumb_id = thumb_bytes.as_ref().map(|_| Uuid::new_v4());
            #[cfg(not(target_arch = "wasm32"))]
            let encrypted = run_cpu_task(move || {
                let dek = zeroize::Zeroizing::new(notebook_crypto::generate_blob_dek().ok()?);
                let orig_ctx = BlobCryptoContext {
                    workspace_id: ws_id,
                    note_id: conflict_note_id,
                    blob_id: new_blob_id,
                    kind: "original",
                };
                let orig_enc =
                    notebook_crypto::encrypt_blob_bytes(&orig_bytes, &dek, &orig_ctx).ok()?;
                let thumb_enc = if let (Some(tb), Some(tid)) = (thumb_bytes, new_thumb_id) {
                    let tctx = BlobCryptoContext {
                        workspace_id: ws_id,
                        note_id: conflict_note_id,
                        blob_id: tid,
                        kind: "thumbnail",
                    };
                    Some((
                        tid,
                        notebook_crypto::encrypt_blob_bytes(&tb, &dek, &tctx).ok()?,
                    ))
                } else {
                    None
                };
                Some((orig_enc, thumb_enc))
            })
            .await;
            #[cfg(target_arch = "wasm32")]
            let encrypted = {
                // Yield a frame between original and thumbnail encryption on Web
                // to stay within the 4ms cooperative frame budget (W6-13).
                let Ok(dek_raw) = notebook_crypto::generate_blob_dek() else {
                    continue;
                };
                let dek = zeroize::Zeroizing::new(dek_raw);
                let dek_for_orig = zeroize::Zeroizing::new(*dek);
                let orig_enc = run_cpu_task(move || {
                    let orig_ctx = BlobCryptoContext {
                        workspace_id: ws_id,
                        note_id: conflict_note_id,
                        blob_id: new_blob_id,
                        kind: "original",
                    };
                    notebook_crypto::encrypt_blob_bytes(&orig_bytes, &dek_for_orig, &orig_ctx).ok()
                })
                .await;
                let Some(orig_enc) = orig_enc else {
                    continue;
                };
                let thumb_enc = if let (Some(tb), Some(tid)) = (thumb_bytes, new_thumb_id) {
                    nsh_core::prelude::next_frame().await;
                    if !note_still_eligible() {
                        return;
                    }
                    if !conflict_item_still_present(nb, conflict_note_id, &item.id, item.blob_id) {
                        continue;
                    }
                    let dek_for_thumb = zeroize::Zeroizing::new(*dek);
                    let t_res = run_cpu_task(move || {
                        let tctx = BlobCryptoContext {
                            workspace_id: ws_id,
                            note_id: conflict_note_id,
                            blob_id: tid,
                            kind: "thumbnail",
                        };
                        notebook_crypto::encrypt_blob_bytes(&tb, &dek_for_thumb, &tctx)
                            .ok()
                            .map(|enc| (tid, enc))
                    })
                    .await;
                    let Some(t_pair) = t_res else {
                        continue;
                    };
                    Some(t_pair)
                } else {
                    None
                };
                Some((orig_enc, thumb_enc))
            };
            let Some((mut orig_enc, mut thumb_enc)) = encrypted else {
                continue;
            };
            if !note_still_eligible() {
                return;
            }
            if !conflict_item_still_present(nb, conflict_note_id, &item.id, item.blob_id) {
                continue;
            }
            let new_size = orig_enc.ciphertext.len() as u64;
            let create_orig = CreateNotebookBlobRequest {
                id: Some(new_blob_id),
                kind: "original".to_string(),
                size_bytes: new_size as i64,
                sha256_hex: orig_enc.sha256_hex.clone(),
                width: Some(item.width as i32),
                height: Some(item.height as i32),
                nonce_b64: orig_enc.nonce_b64.clone(),
            };
            let Ok(created_orig) = authed_request_typed::<NotebookBlobDto>(
                store,
                "POST",
                &format!("/v1/notebooks/{conflict_note_id}/blobs"),
                Some(json!(create_orig)),
            )
            .await
            else {
                continue;
            };
            if put_authed_bytes_with_refresh(
                store,
                &notebook_blob_content_upload_path(created_orig.id),
                "application/octet-stream",
                std::mem::take(&mut orig_enc.ciphertext),
            )
            .await
            .is_err()
            {
                cleanup_orphan_conflict_blobs(store, sgen, Some(created_orig.id), None).await;
                continue;
            }
            let mut uploaded_thumb: Option<(Uuid, String)> = None;
            if let Some((tid, mut t_enc)) = thumb_enc.take() {
                let create_thumb = CreateNotebookBlobRequest {
                    id: Some(tid),
                    kind: "thumbnail".to_string(),
                    size_bytes: t_enc.ciphertext.len() as i64,
                    sha256_hex: t_enc.sha256_hex.clone(),
                    width: Some(item.width.min(NOTEBOOK_THUMB_EDGE) as i32),
                    height: Some(item.height.min(NOTEBOOK_THUMB_EDGE) as i32),
                    nonce_b64: t_enc.nonce_b64.clone(),
                };
                if let Ok(created_thumb) = authed_request_typed::<NotebookBlobDto>(
                    store,
                    "POST",
                    &format!("/v1/notebooks/{conflict_note_id}/blobs"),
                    Some(json!(create_thumb)),
                )
                .await
                {
                    if put_authed_bytes_with_refresh(
                        store,
                        &notebook_blob_content_upload_path(created_thumb.id),
                        "application/octet-stream",
                        std::mem::take(&mut t_enc.ciphertext),
                    )
                    .await
                    .is_ok()
                    {
                        uploaded_thumb = Some((created_thumb.id, t_enc.nonce_b64.clone()));
                    } else {
                        cleanup_orphan_conflict_blobs(store, sgen, None, Some(created_thumb.id))
                            .await;
                    }
                }
            }
            if !note_still_eligible() {
                cleanup_orphan_conflict_blobs(
                    store,
                    sgen,
                    Some(created_orig.id),
                    uploaded_thumb.as_ref().map(|(id, _)| *id),
                )
                .await;
                return;
            }
            if !conflict_item_still_present(nb, conflict_note_id, &item.id, item.blob_id) {
                cleanup_orphan_conflict_blobs(
                    store,
                    sgen,
                    Some(created_orig.id),
                    uploaded_thumb.as_ref().map(|(id, _)| *id),
                )
                .await;
                continue;
            }
            let old_item_id = item.id.clone();
            let old_blob_id = item.blob_id;
            let new_dek_b64 = zeroize::Zeroizing::new(std::mem::take(&mut orig_enc.dek_b64));
            let new_nonce_b64 = orig_enc.nonce_b64.clone();
            let mut updated_item: Option<NoteImageItem> = None;
            let mut old_blob_still_in_note = false;
            nb.notes.update(|all| {
                if let Some(n) = all
                    .iter_mut()
                    .find(|n| n.id == conflict_note_id && !n.is_trashed() && !n.is_locked_hidden())
                {
                    for b in &mut n.payload.blocks {
                        if let NoteBlock::Images { items, .. } = b {
                            for im in items.iter_mut() {
                                if im.id == old_item_id && im.blob_id == old_blob_id {
                                    im.blob_id = created_orig.id;
                                    im.nonce_b64 = new_nonce_b64.clone();
                                    im.dek_b64 = new_dek_b64.as_str().to_string();
                                    im.size_bytes = new_size;
                                    im.thumb_blob_id = uploaded_thumb.as_ref().map(|(id, _)| *id);
                                    im.thumb_nonce_b64 =
                                        uploaded_thumb.as_ref().map(|(_, n)| n.clone());
                                    im.owner_note_id = None;
                                    updated_item = Some(im.clone());
                                } else if im.blob_id == old_blob_id
                                    || im.thumb_blob_id == Some(old_blob_id)
                                {
                                    old_blob_still_in_note = true;
                                }
                            }
                        }
                    }
                }
            });
            if let Some(ref updated_im) = updated_item {
                // Keep `md_preserved_images` synchronized so MarkdownSource mode
                // saves the newly re-encrypted blob/DEK instead of old shared refs (W2b-09).
                nb.md_preserved_images.with(|map| {
                    if map.contains_key(&updated_im.id)
                        || map.contains_key(&old_blob_id.to_string())
                    {
                        map.insert(updated_im.id.clone(), updated_im.clone());
                        map.insert(updated_im.blob_id.to_string(), updated_im.clone());
                        if !old_blob_still_in_note {
                            map.remove(&old_blob_id.to_string());
                        }
                    }
                });
                // Schedule save immediately after EACH image replacement so a
                // subsequent lock/workspace-switch flushes the updated blob ref (W2b-09).
                nb.bump_structure();
                schedule_note_save(store, conflict_note_id);
            } else {
                cleanup_orphan_conflict_blobs(
                    store,
                    sgen,
                    Some(created_orig.id),
                    uploaded_thumb.as_ref().map(|(id, _)| *id),
                )
                .await;
            }
        }
    });
}

pub fn ensure_notebook_image_decrypted(store: ClientStore, item: &NoteImageItem) {
    let nb = store.notebook;
    let is_thumb = item.thumb_blob_id.is_some();
    let target_id = item.thumb_blob_id.unwrap_or(item.blob_id);
    if nb.decrypted_image_uris.get_untracked(&target_id).is_some() {
        return;
    }
    if let Some(inline_uri) = safe_notebook_local_preview_uri(
        store.live_mode.get_untracked(),
        item.local_preview_b64.as_deref(),
    ) {
        let s: SharedString = inline_uri.to_string().into();
        nb.decrypted_image_uris
            .insert(target_id, s.clone(), s.len());
        nb.decrypted_image_uris
            .insert(item.blob_id, s.clone(), s.len());
        return;
    }
    if !has_live_session(store) {
        return;
    }
    // Deduplicate concurrent fetches for the same blob.
    if !nb.in_flight_image_fetches.with(|s| s.insert(target_id)) {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let base = store.api_base_url.get_untracked();
    let url = format!(
        "{}/v1/notebooks/blobs/{target_id}/content",
        base.trim_end_matches('/')
    );
    // Only use `thumb_nonce_b64` when actually fetching the thumbnail blob (#008).
    let nonce = if is_thumb {
        item.thumb_nonce_b64
            .clone()
            .unwrap_or_else(|| item.nonce_b64.clone())
    } else {
        item.nonce_b64.clone()
    };
    let dek = item.dek_b64.clone();
    let orig_id = item.blob_id;
    let bctx = resolve_blob_owner_context_for_item(
        store,
        Some(item),
        target_id,
        if is_thumb { "thumbnail" } else { "original" },
    );
    let ws_id = bctx.workspace_id;
    let owner_note_id = bctx.note_id;

    spawn_app(async move {
        let fetched = fetch_authed_bytes_bounded_with_refresh(
            store,
            &base,
            url,
            HttpCache::NoStore,
            MAX_NOTEBOOK_IMAGE_BYTES,
        )
        .await;
        let decrypted = match fetched {
            Ok(body)
                if store.session_generation.get_untracked() == sgen
                    && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
                    && nb.is_unlocked_untracked() =>
            {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    run_cpu_task(move || {
                        let plain = zeroize::Zeroizing::new(
                            notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx).ok()?,
                        );
                        // Derive raster MIME from magic bytes instead of untrusted `item.mime` (#008).
                        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                        Some(media::bytes_to_data_uri(safe_mime, &plain))
                    })
                    .await
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let dec_plain = run_cpu_task(move || {
                        let plain = zeroize::Zeroizing::new(
                            notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx).ok()?,
                        );
                        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                        Some((plain, safe_mime))
                    })
                    .await;
                    if let Some((plain, safe_mime)) = dec_plain {
                        nsh_core::prelude::next_frame().await;
                        if store.session_generation.get_untracked() == sgen
                            && (ws_id.is_nil()
                                || store.active_workspace_id.get_untracked() == ws_id)
                            && nb.is_unlocked_untracked()
                        {
                            Some(media::bytes_to_data_uri_budgeted_wasm(safe_mime, &plain).await)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            }
            _ => None,
        };
        let same_ctx = store.session_generation.get_untracked() == sgen
            && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id);
        if same_ctx {
            nb.in_flight_image_fetches.with(|s| {
                s.remove(&target_id);
            });
        }
        let note_still_readable = !owner_note_id.is_nil()
            && nb.notes.with_untracked(|all| {
                all.iter().any(|n| {
                    !n.is_locked_hidden()
                        && (n.id == owner_note_id
                            || n.payload.blocks.iter().any(|b| match b {
                                NoteBlock::Images { items, .. } => items.iter().any(|im| {
                                    im.blob_id == orig_id || im.thumb_blob_id == Some(target_id)
                                }),
                                _ => false,
                            }))
                })
            });
        if let Some(uri_str) = decrypted
            && same_ctx
            && nb.is_unlocked_untracked()
            && note_still_readable
        {
            let uri: SharedString = uri_str.into();
            nb.decrypted_image_uris
                .insert(target_id, uri.clone(), uri.len());
            nb.decrypted_image_uris
                .insert(orig_id, uri.clone(), uri.len());
        }
    });
}

/// Decrypts the full-resolution encrypted blob (`<= 2560px`) on demand when
/// opening the E2EE Image Lightbox, keeping thumbnail previews lightweight.
pub fn ensure_notebook_image_full_decrypted(store: ClientStore, item: &NoteImageItem) {
    let nb = store.notebook;
    let orig_id = item.blob_id;
    if nb.full_image_uris.get_untracked(&orig_id).is_some() {
        return;
    }
    if let Some(inline_uri) = safe_notebook_local_preview_uri(
        store.live_mode.get_untracked(),
        item.local_preview_b64.as_deref(),
    ) {
        let s: SharedString = inline_uri.to_string().into();
        nb.full_image_uris.insert(orig_id, s.clone(), s.len());
        nb.decrypted_image_uris.insert(orig_id, s.clone(), s.len());
        return;
    }
    if !has_live_session(store) {
        return;
    }
    if !nb.in_flight_image_fetches.with(|s| s.insert(orig_id)) {
        return;
    }
    let sgen = store.session_generation.get_untracked();
    let base = store.api_base_url.get_untracked();
    let url = format!(
        "{}/v1/notebooks/blobs/{orig_id}/content",
        base.trim_end_matches('/')
    );
    let nonce = item.nonce_b64.clone();
    let dek = item.dek_b64.clone();
    let bctx = resolve_blob_owner_context_for_item(store, Some(item), orig_id, "original");
    let ws_id = bctx.workspace_id;
    let owner_note_id = bctx.note_id;

    spawn_app(async move {
        let fetched = fetch_authed_bytes_bounded_with_refresh(
            store,
            &base,
            url,
            HttpCache::NoStore,
            MAX_NOTEBOOK_IMAGE_BYTES,
        )
        .await;
        let decrypted = match fetched {
            Ok(body)
                if store.session_generation.get_untracked() == sgen
                    && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
                    && nb.is_unlocked_untracked() =>
            {
                #[cfg(not(target_arch = "wasm32"))]
                {
                    run_cpu_task(move || {
                        let plain = zeroize::Zeroizing::new(
                            notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx).ok()?,
                        );
                        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                        Some(media::bytes_to_data_uri(safe_mime, &plain))
                    })
                    .await
                }
                #[cfg(target_arch = "wasm32")]
                {
                    let dec_plain = run_cpu_task(move || {
                        let plain = zeroize::Zeroizing::new(
                            notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx).ok()?,
                        );
                        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                        Some((plain, safe_mime))
                    })
                    .await;
                    if let Some((plain, safe_mime)) = dec_plain {
                        nsh_core::prelude::next_frame().await;
                        if store.session_generation.get_untracked() == sgen
                            && (ws_id.is_nil()
                                || store.active_workspace_id.get_untracked() == ws_id)
                            && nb.is_unlocked_untracked()
                        {
                            Some(media::bytes_to_data_uri_budgeted_wasm(safe_mime, &plain).await)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
            }
            _ => None,
        };
        let same_ctx = store.session_generation.get_untracked() == sgen
            && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id);
        if same_ctx {
            nb.in_flight_image_fetches.with(|s| {
                s.remove(&orig_id);
            });
        }
        let note_still_readable = !owner_note_id.is_nil()
            && nb.notes.with_untracked(|all| {
                all.iter().any(|n| {
                    !n.is_locked_hidden()
                        && (n.id == owner_note_id
                            || n.payload.blocks.iter().any(|b| match b {
                                NoteBlock::Images { items, .. } => items.iter().any(|im| {
                                    im.blob_id == orig_id || im.thumb_blob_id == Some(orig_id)
                                }),
                                _ => false,
                            }))
                })
            });
        if let Some(uri_str) = decrypted
            && same_ctx
            && nb.is_unlocked_untracked()
            && note_still_readable
        {
            let uri: SharedString = uri_str.into();
            nb.full_image_uris.insert(orig_id, uri.clone(), uri.len());
            nb.decrypted_image_uris
                .insert(orig_id, uri.clone(), uri.len());
        }
    });
}

pub fn open_notebook_image_lightbox(store: ClientStore, items: &[NoteImageItem], index: usize) {
    if items.is_empty() {
        return;
    }
    let idx = index.min(items.len() - 1);
    ensure_notebook_image_full_decrypted(store, &items[idx]);
    if idx > 0 {
        ensure_notebook_image_full_decrypted(store, &items[idx - 1]);
    }
    if idx + 1 < items.len() {
        ensure_notebook_image_full_decrypted(store, &items[idx + 1]);
    }
    store
        .overlay
        .set(Some(crate::state::ActiveOverlay::NotebookImageLightbox {
            items: items.to_vec(),
            index: idx,
        }));
}

/// Toggles an image gallery block between 2-column grid (`cols-2`) and single
/// full-width display (`single`).
pub fn toggle_image_block_layout(store: ClientStore, note_id: Uuid, block_id: &str) {
    let nb = store.notebook;
    let bid = block_id.to_string();
    let mut changed = false;
    nb.notes.update(|all| {
        if let Some(n) = all.iter_mut().find(|n| n.id == note_id && !n.is_trashed()) {
            for b in &mut n.payload.blocks {
                if let NoteBlock::Images { id, layout, .. } = b
                    && *id == bid
                {
                    *layout = if layout == "cols-2" {
                        "single".to_string()
                    } else {
                        "cols-2".to_string()
                    };
                    n.updated_at = Utc::now();
                    changed = true;
                }
            }
        }
    });
    if changed {
        nb.bump_structure();
        schedule_note_save(store, note_id);
    }
}

/// Removes a single encrypted image item from an `Images` block (dropping the
/// whole block if no images remain), purges RAM caches, and deletes unreferenced
/// ciphertext blobs on the server so deleted images never leak storage.
pub fn remove_image_from_block(store: ClientStore, note_id: Uuid, block_id: &str, image_id: &str) {
    let nb = store.notebook;
    // Flush any pending Markdown source edits before removing the image block (#048).
    if nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource
        && nb.active_note_id.get_untracked() == Some(note_id)
    {
        flush_markdown_source_if_active(store, Some(note_id));
    }
    let bid = block_id.to_string();
    let iid = image_id.to_string();
    let mut removed_item: Option<NoteImageItem> = None;
    let mut still_referenced_blobs = std::collections::HashSet::new();
    nb.notes.update(|all| {
        if let Some(n) = all
            .iter_mut()
            .find(|n| n.id == note_id && !n.is_trashed() && !n.is_locked_hidden())
        {
            for b in &mut n.payload.blocks {
                if let NoteBlock::Images { id, items, .. } = b
                    && *id == bid
                    && let Some(pos) = items.iter().position(|im| im.id == iid)
                {
                    removed_item = Some(items.remove(pos));
                    n.updated_at = Utc::now();
                    break;
                }
            }
            // Fallback: `flush_markdown_source_if_active` regenerates sequential
            // `imgb_N` block IDs from Markdown, so locate by stable `im.id` if
            // the original `block_id` no longer matches (W3-F6).
            if removed_item.is_none() {
                for b in &mut n.payload.blocks {
                    if let NoteBlock::Images { items, .. } = b
                        && let Some(pos) = items.iter().position(|im| im.id == iid)
                    {
                        removed_item = Some(items.remove(pos));
                        n.updated_at = Utc::now();
                        break;
                    }
                }
            }
            n.payload
                .blocks
                .retain(|b| !matches!(b, NoteBlock::Images { items, .. } if items.is_empty()));
            for b in &n.payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        still_referenced_blobs.insert(im.blob_id);
                        if let Some(tid) = im.thumb_blob_id {
                            still_referenced_blobs.insert(tid);
                        }
                    }
                }
            }
        }
    });
    if let Some(im) = removed_item {
        nb.md_preserved_images.with(|map| {
            map.remove(&im.id);
            if !still_referenced_blobs.contains(&im.blob_id) {
                map.remove(&im.blob_id.to_string());
            }
        });
        let borrowed_from_other_note = im.owner_note_id.is_some_and(|oid| oid != note_id);
        let mut to_delete_remote = Vec::new();
        if !still_referenced_blobs.contains(&im.blob_id) && !borrowed_from_other_note {
            nb.decrypted_image_uris
                .retain_with(|k, _| *k != im.blob_id, |_| {});
            nb.full_image_uris
                .retain_with(|k, _| *k != im.blob_id, |_| {});
            to_delete_remote.push(im.blob_id);
        }
        if let Some(tid) = im.thumb_blob_id
            && !still_referenced_blobs.contains(&tid)
            && !borrowed_from_other_note
        {
            nb.decrypted_image_uris
                .retain_with(|k, _| *k != tid, |_| {});
            to_delete_remote.push(tid);
        }
        if !to_delete_remote.is_empty() && store.live_mode.get_untracked() {
            // Defer remote blob deletion until the note PATCH succeeds so a failed
            // save or 409 conflict never orphans server-side image references (H4).
            nb.pending_blob_deletes.with(|map| {
                let entry = map.entry(note_id).or_default();
                for bid in to_delete_remote {
                    if !entry.contains(&bid) {
                        entry.push(bid);
                    }
                }
            });
            persist_offline_queue(store, store.active_workspace_id.get_untracked());
        }
        if nb.active_note_id.get_untracked() == Some(note_id) {
            nb.sync_md_source_draft_for_active();
        }
        nb.bump_structure();
        schedule_note_save(store, note_id);
        store.show_toast(store.tr("notebookImageDeletedToast"), OpsToastTone::Info);
    }
}

/// Finds `(note_id, block_id)` owning an encrypted image `image_id` inside the
/// active unlocked note (used by the full-screen Lightbox Obsidian menu).
pub fn find_owner_for_image(store: ClientStore, image_id: &str) -> Option<(Uuid, String)> {
    let nb = store.notebook;
    let active = nb.active_note_id.get_untracked()?;
    let note = nb.find_active_note(active)?;
    if note.is_locked_hidden() {
        return None;
    }
    for b in &note.payload.blocks {
        if let NoteBlock::Images { id, items, .. } = b
            && items.iter().any(|im| im.id == image_id)
        {
            return Some((note.id, id.clone()));
        }
    }
    None
}

/// Decodes the full-resolution decrypted PNG off the UI thread (fetching &
/// decrypting the full-res original blob on demand if not yet cached) and saves
/// it via the platform download / Photos library bridge.
pub fn save_notebook_image_to_device(store: ClientStore, item: NoteImageItem) {
    let nb = store.notebook;
    let sgen = store.session_generation.get_untracked();
    let filename = safe_notebook_image_filename(&item.caption, &item.id, item.blob_id);
    let fid = item.blob_id;
    let cached_full = nb.full_image_uris.get_untracked(&item.blob_id).or_else(|| {
        safe_notebook_local_preview_uri(
            store.live_mode.get_untracked(),
            item.local_preview_b64.as_deref(),
        )
        .map(|s| SharedString::from(s.to_string()))
    });
    let bctx = resolve_blob_owner_context_for_item(store, Some(&item), item.blob_id, "original");
    let ws_id = bctx.workspace_id;
    let owner_note_id = bctx.note_id;
    let active_view_note_id = nb.active_note_id.get_untracked();
    let base = store.api_base_url.get_untracked();
    let live = has_live_session(store);

    let still_authorized = move || -> bool {
        if store.session_generation.get_untracked() != sgen
            || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
            || !nb.is_unlocked_untracked()
            || owner_note_id.is_nil()
        {
            return false;
        }
        nb.notes.with_untracked(|all| {
            if let Some(n) = all.iter().find(|n| n.id == owner_note_id) {
                if !n.is_locked_hidden() {
                    return true;
                }
                if let Some(aid) = active_view_note_id
                    && aid != owner_note_id
                {
                    return all.iter().any(|cn| {
                        cn.id == aid
                            && !cn.is_locked_hidden()
                            && cn.payload.blocks.iter().any(|b| match b {
                                NoteBlock::Images { items, .. } => {
                                    items.iter().any(|im| im.blob_id == fid)
                                }
                                _ => false,
                            })
                    });
                }
                return false;
            }
            all.iter().any(|cn| {
                !cn.is_locked_hidden()
                    && cn.payload.blocks.iter().any(|b| match b {
                        NoteBlock::Images { items, .. } => items.iter().any(|im| im.blob_id == fid),
                        _ => false,
                    })
            })
        })
    };

    if !still_authorized() {
        return;
    }

    spawn_app(async move {
        let decoded: Option<(Vec<u8>, &'static str)> = if let Some(uri_str) = cached_full {
            let raw =
                decode_base64_data_uri_bytes_cooperative(uri_str.to_string(), still_authorized)
                    .await;
            if !still_authorized() {
                return;
            }
            raw.and_then(|mut buf| {
                let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&buf)?;
                Some((std::mem::take(&mut *buf), safe_mime))
            })
        } else if live {
            let url = format!(
                "{}/v1/notebooks/blobs/{fid}/content",
                base.trim_end_matches('/')
            );
            match fetch_authed_bytes_bounded_with_refresh(
                store,
                &base,
                url,
                HttpCache::NoStore,
                MAX_NOTEBOOK_IMAGE_BYTES,
            )
            .await
            {
                Ok(body) if still_authorized() => {
                    let nonce = item.nonce_b64.clone();
                    let dek = item.dek_b64.clone();
                    #[cfg(not(target_arch = "wasm32"))]
                    let dec: Option<(Vec<u8>, &'static str, String)> = run_cpu_task(move || {
                        let plain =
                            notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx).ok()?;
                        let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                        let uri = media::bytes_to_data_uri(safe_mime, &plain);
                        Some((plain, safe_mime, uri))
                    })
                    .await;
                    #[cfg(target_arch = "wasm32")]
                    let dec: Option<(Vec<u8>, &'static str, String)> = {
                        let plain_res = run_cpu_task(move || {
                            let plain =
                                notebook_crypto::decrypt_blob_bytes(&body, &nonce, &dek, &bctx)
                                    .ok()?;
                            let safe_mime = oarchat_ui::detect_safe_raster_image_mime(&plain)?;
                            Some((plain, safe_mime))
                        })
                        .await;
                        if let Some((plain, safe_mime)) = plain_res {
                            nsh_core::prelude::next_frame().await;
                            if still_authorized() {
                                let uri =
                                    media::bytes_to_data_uri_budgeted_wasm(safe_mime, &plain).await;
                                Some((plain, safe_mime, uri))
                            } else {
                                None
                            }
                        } else {
                            None
                        }
                    };
                    if let Some((plain, safe_mime, uri_str)) = dec {
                        // Re-check logout/vault-lock/single-note-relock before caching
                        // decrypted plaintext back into RAM (#009).
                        if !still_authorized() {
                            return;
                        }
                        let uri: SharedString = uri_str.into();
                        nb.full_image_uris.insert(fid, uri.clone(), uri.len());
                        Some((plain, safe_mime))
                    } else {
                        None
                    }
                }
                _ => None,
            }
        } else {
            None
        };
        // Re-check authorization before exporting decrypted bytes to disk/downloads (#009).
        if !still_authorized() {
            return;
        }
        let Some((bytes, safe_mime)) = decoded else {
            store.show_toast(store.tr("downloadFailed"), OpsToastTone::Error);
            return;
        };
        let saved =
            crate::live_api_ext::save_downloaded_bytes(store, filename, fid, safe_mime, bytes)
                .await;
        if saved && store.session_generation.get_untracked() == sgen {
            store.show_toast(
                store.tr("notebookCtxSavedImageToast"),
                OpsToastTone::Success,
            );
        }
    });
}
