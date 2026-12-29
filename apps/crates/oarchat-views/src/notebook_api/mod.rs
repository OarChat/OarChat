//! End-to-End Encrypted Notebook background crypto, EXIF-stripping image
//! pipeline, OS Keychain/Biometrics integration, and cloud sync API client.
//!
//! 240Hz guarantee:
//! - Argon2id key derivation, XChaCha20-Poly1305 encryption/decryption, and
//!   image decoding/downscaling/PNG re-encoding run strictly off the UI thread
//!   (`nsh_core::prelude::blocking` on native) so UI frame time stays < 4.16ms.

use crate::live_api::spawn_app;
use crate::live_api_ext::{
    authed_request_typed, fetch_authed_bytes_bounded_with_refresh, put_authed_bytes_with_refresh,
};
use crate::media;
use crate::notebook_state::{
    DecryptedNotebookFolder, DecryptedNotebookNote, NB_FOCUS_MD_SOURCE, NB_FOCUS_QUICK_TODO,
    NB_FOCUS_TAG_ADD, NB_FOCUS_TITLE, NotebookClientState, NotebookEditorMode,
    NotebookOfflineQueue, NotebookScopeFilter, NotebookSyncStatus, NotebookTextFieldKind,
    NotebookVaultStage, clear_persisted_notebook_offline_queue_for_workspace,
    clear_persisted_notebook_offline_queues_for_account, is_focusable_notebook_block,
    load_persisted_notebook_offline_queue, new_image_item_placeholder,
    remove_note_from_persisted_notebook_offline_queue, save_persisted_notebook_offline_queue,
};
use crate::state::ClientStore;
use chrono::Utc;
use nsh_core::platform::HttpCache;
use nsh_core::prelude::*;
use oarchat_core::{
    BlobCryptoContext, FolderCryptoContext, FolderPlaintextPayload, KdfParams,
    LiveMarkdownTransform, NoteBlock, NoteCryptoContext, NoteImageItem, NotePlaintextPayload,
    NotebookFolderColor, VaultSecrets, notebook_crypto,
};
use oarchat_protocol::models::SendMessageRequest;
use oarchat_protocol::notebook::{
    CreateNotebookBlobRequest, CreateNotebookFolderRequest, CreateNotebookNoteRequest,
    NotebookBlobDto, NotebookCardDto, NotebookChannelMemberKeysResponse, NotebookFolderDto,
    NotebookListResponse, NotebookMemberKeyDto, NotebookNoteDto, NotebookVaultDto,
    NotebookVaultResponse, ResetNotebookVaultRequest, SetNotebookNoteFolderRequest,
    SetupNotebookVaultRequest, ShareNotebookNoteRequest, UpdateNotebookFolderRequest,
    UpdateNotebookNoteRequest,
};
use oarchat_theme::OpsToastTone;
use serde_json::json;
use uuid::Uuid;

pub const MAX_NOTEBOOK_IMAGE_BYTES: usize = 50 * 1024 * 1024;
pub const MAX_NOTEBOOK_IMAGE_EDGE: u32 = 2560;
pub const NOTEBOOK_THUMB_EDGE: u32 = 640;
pub const MAX_NOTEBOOK_IMAGE_BATCH: usize = 10;

mod editor_ops;
mod folders;
mod media_pipeline;
mod sync;
mod vault;

pub use editor_ops::*;
pub use folders::*;
pub use media_pipeline::*;
pub use sync::*;
pub use vault::*;

#[inline]
pub(super) fn ensure_notebook_keychain_test_isolation() {
    #[cfg(test)]
    oarchat_nshm::enable_in_memory_credential_test_mode();
}

pub(crate) fn keychain_scope_for_account(uid: Uuid, origin: &str) -> String {
    let norm = crate::state::normalize_api_origin(origin);
    let src = if norm.is_empty() {
        origin.trim().trim_end_matches('/')
    } else {
        norm.as_str()
    };
    let (scheme, rest) = if let Some(r) = src.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = src.strip_prefix("http://") {
        ("http", r)
    } else {
        ("local", src)
    };
    let cleaned: String = rest
        .trim_end_matches('/')
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .take(54)
        .collect();
    let suffix = if cleaned.is_empty() {
        "local".to_string()
    } else {
        cleaned
    };
    format!("{uid}.{scheme}_{suffix}")
}

/// Legacy v1 scope format (`"{uid}.{host}"`) used only for root `https://{host}`
/// origins so existing biometric setups migrate seamlessly on read/has/clear (`S5B-5`).
pub(crate) fn legacy_keychain_scope_for_account(uid: Uuid, origin: &str) -> Option<String> {
    let norm = crate::state::normalize_api_origin(origin);
    let src = if norm.is_empty() {
        origin.trim().trim_end_matches('/')
    } else {
        norm.as_str()
    };
    let rest = src.strip_prefix("https://")?;
    if rest.is_empty() || rest.contains('/') {
        return None;
    }
    Some(format!("{uid}.{}", rest.to_ascii_lowercase()))
}

pub(super) fn keychain_scope_for(store: ClientStore) -> Option<String> {
    let uid = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())?;
    let origin = store.api_base_url.get_untracked();
    Some(keychain_scope_for_account(uid, &origin))
}

pub(super) fn legacy_keychain_scope_for(store: ClientStore) -> Option<String> {
    let uid = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())?;
    let origin = store.api_base_url.get_untracked();
    legacy_keychain_scope_for_account(uid, &origin)
}

pub(super) fn has_saved_keychain_key_with_legacy(scope: &str, legacy: Option<&str>) -> bool {
    ensure_notebook_keychain_test_isolation();
    if oarchat_nshm::has_saved_notebook_master_key(scope) {
        return true;
    }
    if let Some(leg) = legacy
        && leg != scope
    {
        return oarchat_nshm::has_saved_notebook_master_key(leg);
    }
    false
}

#[cfg(not(target_arch = "wasm32"))]
pub(super) fn load_keychain_key_with_legacy(scope: &str, legacy: Option<&str>) -> Option<[u8; 32]> {
    ensure_notebook_keychain_test_isolation();
    if let Ok(Some(mk)) = oarchat_nshm::load_notebook_master_key(scope) {
        return Some(mk);
    }
    if let Some(leg) = legacy
        && leg != scope
        && let Ok(Some(mk)) = oarchat_nshm::load_notebook_master_key(leg)
    {
        return Some(mk);
    }
    None
}

pub(super) fn notebook_owner_uid(store: ClientStore) -> Uuid {
    store
        .effective_current_user_id_untracked()
        .or_else(|| {
            store
                .notebook
                .vault_dto
                .with_untracked(|v| v.as_ref().map(|d| d.user_id))
        })
        .unwrap_or_default()
}

pub(super) fn has_live_session(store: ClientStore) -> bool {
    store.live_mode.get_untracked()
        && store
            .access_token
            .with_untracked(|t| t.as_ref().is_some_and(|s| !s.is_empty()))
}

pub(super) fn note_crypto_ctx(note: &DecryptedNotebookNote) -> NoteCryptoContext<'_> {
    NoteCryptoContext {
        workspace_id: note.workspace_id,
        note_id: note.id,
        owner_id: note.owner_id,
        scope: &note.scope,
        channel_id: note.channel_id,
        key_epoch: note.key_epoch,
        is_locked: note.is_locked,
    }
}

pub(super) fn folder_crypto_ctx(
    workspace_id: Uuid,
    folder_id: Uuid,
    owner_id: Uuid,
) -> FolderCryptoContext {
    FolderCryptoContext {
        workspace_id,
        folder_id,
        owner_id,
    }
}

pub(super) fn upsert_raw_note_dto(nb: NotebookClientState, dto: NotebookNoteDto) {
    nb.raw_encrypted_notes.with(|all| {
        if let Some(slot) = all.iter_mut().find(|n| n.id == dto.id) {
            *slot = dto;
        } else {
            all.push(dto);
        }
    });
}

pub(super) fn upsert_raw_folder_dto(nb: NotebookClientState, dto: NotebookFolderDto) {
    nb.raw_encrypted_folders.with(|all| {
        if let Some(slot) = all.iter_mut().find(|f| f.id == dto.id) {
            *slot = dto;
        } else {
            all.push(dto);
        }
    });
}

fn keychain_scope_seqs() -> &'static std::sync::Mutex<std::collections::HashMap<String, u64>> {
    static MAP: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, u64>>> =
        std::sync::OnceLock::new();
    MAP.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn next_keychain_scope_seq(scope: &str) -> u64 {
    let mut map = keychain_scope_seqs()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    let entry = map.entry(scope.to_string()).or_insert(0);
    *entry = entry.wrapping_add(1).max(1);
    *entry
}

fn is_keychain_scope_seq_latest(scope: &str, seq: u64) -> bool {
    let map = keychain_scope_seqs()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    map.get(scope).copied().unwrap_or(0) == seq
}

pub(super) fn bump_all_keychain_scope_seqs() {
    let mut map = keychain_scope_seqs()
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    for v in map.values_mut() {
        *v = v.wrapping_add(1).max(1);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn keychain_op_lock() -> &'static std::sync::Mutex<()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    LOCK.get_or_init(|| std::sync::Mutex::new(()))
}

/// Probes hardware biometric availability off the UI thread and updates
/// `nb.biometric_available` + `nb.touch_id_enabled` without blocking UI IPC.
pub fn probe_biometric_availability_async(store: ClientStore) {
    ensure_notebook_keychain_test_isolation();
    let nb = store.notebook;
    let sgen = store.session_generation.get_untracked();
    spawn_app(async move {
        let avail = run_cpu_task(|| {
            ensure_notebook_keychain_test_isolation();
            oarchat_nshm::is_biometric_available()
        })
        .await;
        if store.session_generation.get_untracked() != sgen {
            return;
        }
        batch(|| {
            nb.biometric_available.set(avail);
            if avail {
                nb.touch_id_enabled
                    .set(crate::notebook_state::load_persisted_touch_id_pref_flag());
            } else {
                nb.touch_id_enabled.set(false);
            }
        });
    });
}

/// Serializes Keychain clear operations against in-flight saves using per-scope
/// monotonic sequence numbers checked under `keychain_op_lock()`, preventing an
/// out-of-order earlier clear from deleting a newer saved Master Key (#050).
pub(super) fn clear_keychain_key_serialized_async(scope: String) {
    ensure_notebook_keychain_test_isolation();
    let op_seq = next_keychain_scope_seq(&scope);
    spawn_app(async move {
        let _ = run_cpu_task(move || {
            ensure_notebook_keychain_test_isolation();
            #[cfg(not(target_arch = "wasm32"))]
            let _guard = keychain_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            if is_keychain_scope_seq_latest(&scope, op_seq) {
                oarchat_nshm::clear_notebook_master_key(&scope);
            }
        })
        .await;
    });
}

pub(super) fn save_keychain_key_async(scope: Option<String>, mut mk: [u8; 32]) {
    ensure_notebook_keychain_test_isolation();
    let Some(sc) = scope else {
        zeroize::Zeroize::zeroize(&mut mk);
        return;
    };
    let op_seq = next_keychain_scope_seq(&sc);
    // Move Master Key into a heap-allocated `Zeroizing` box and immediately
    // wipe the caller stack copy so no non-zeroizing `[u8; 32]` copy sits in
    // the async state machine (#096).
    let key_box = Box::new(zeroize::Zeroizing::new(mk));
    zeroize::Zeroize::zeroize(&mut mk);
    spawn_app(async move {
        let _ = run_cpu_task(move || {
            ensure_notebook_keychain_test_isolation();
            #[cfg(not(target_arch = "wasm32"))]
            let _guard = keychain_op_lock().lock().unwrap_or_else(|e| e.into_inner());
            if is_keychain_scope_seq_latest(&sc, op_seq) && oarchat_nshm::is_biometric_available() {
                let _ = oarchat_nshm::save_notebook_master_key(&sc, &key_box);
            }
            drop(key_box);
        })
        .await;
    });
}

pub(super) fn snapshot_offline_queue(nb: NotebookClientState) -> NotebookOfflineQueue {
    NotebookOfflineQueue {
        pending_note_creates: nb.pending_offline_creates.with(|s| s.clone()),
        pending_note_saves: nb.pending_offline_saves.with(|s| s.clone()),
        pending_note_deletes: nb.pending_offline_deletes.with(|s| s.clone()),
        pending_note_trash_ops: nb.pending_note_trash_ops.with(|m| m.clone()),
        pending_folder_creates: nb.pending_folder_creates.with(|s| s.clone()),
        pending_folder_updates: nb.pending_folder_updates.with(|s| s.clone()),
        pending_folder_deletes: nb.pending_folder_deletes.with(|s| s.clone()),
        pending_note_folder_moves: nb.pending_note_folder_moves.with(|m| m.clone()),
        pending_blob_deletes: nb.pending_blob_deletes.with(|m| m.clone()),
    }
}

pub(super) fn persist_offline_queue(store: ClientStore, ws_id: Uuid) {
    if !store.live_mode.get_untracked() || ws_id.is_nil() {
        return;
    }
    let Some(uid) = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())
    else {
        return;
    };
    let origin = store.api_base_url.get_untracked();
    let q = snapshot_offline_queue(store.notebook);
    if store.notebook.hydrated_workspace.get() == Some(ws_id) {
        save_persisted_notebook_offline_queue(uid, &origin, ws_id, &q);
        return;
    }
    // Unhydrated workspace: NEVER overwrite an unloaded persisted queue with an
    // empty/partial in-memory snapshot; skip when empty or union-merge when
    // non-empty so prior offline work is never lost (W6-07).
    if q.is_empty() {
        return;
    }
    let mut merged = load_persisted_notebook_offline_queue(uid, &origin, ws_id);
    merged.pending_note_creates.extend(q.pending_note_creates);
    merged.pending_note_saves.extend(q.pending_note_saves);
    merged.pending_note_deletes.extend(q.pending_note_deletes);
    for (k, v) in q.pending_note_trash_ops {
        merged.pending_note_trash_ops.insert(k, v);
    }
    merged
        .pending_folder_creates
        .extend(q.pending_folder_creates);
    merged
        .pending_folder_updates
        .extend(q.pending_folder_updates);
    merged
        .pending_folder_deletes
        .extend(q.pending_folder_deletes);
    for (k, v) in q.pending_note_folder_moves {
        merged.pending_note_folder_moves.insert(k, v);
    }
    for (k, bids) in q.pending_blob_deletes {
        let entry = merged.pending_blob_deletes.entry(k).or_default();
        for bid in bids {
            if !entry.contains(&bid) {
                entry.push(bid);
            }
        }
    }
    save_persisted_notebook_offline_queue(uid, &origin, ws_id, &merged);
}

pub(super) fn clear_offline_queue_for_workspace(store: ClientStore, ws_id: Uuid) {
    let nb = store.notebook;
    nb.pending_offline_creates.with(|s| s.clear());
    nb.pending_offline_saves.with(|s| s.clear());
    nb.pending_offline_deletes.with(|s| s.clear());
    nb.pending_note_trash_ops.with(|m| m.clear());
    nb.pending_folder_creates.with(|s| s.clear());
    nb.pending_folder_updates.with(|s| s.clear());
    nb.pending_folder_deletes.with(|s| s.clear());
    nb.pending_note_folder_moves.with(|m| m.clear());
    nb.pending_blob_deletes.with(|m| m.clear());
    if let Some(uid) = store
        .current_user_id
        .get_untracked()
        .filter(|u| !u.is_nil())
    {
        let origin = store.api_base_url.get_untracked();
        save_persisted_notebook_offline_queue(
            uid,
            &origin,
            ws_id,
            &NotebookOfflineQueue::default(),
        );
    }
}

pub(super) fn clear_offline_queues_for_account(uid: Uuid, origin: &str) {
    clear_persisted_notebook_offline_queues_for_account(uid, origin);
}

pub(super) async fn run_cpu_task<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    #[cfg(not(target_arch = "wasm32"))]
    {
        nsh_core::prelude::blocking(f)
            .await
            .expect("notebook background crypto worker panicked")
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Yield a frame so the browser can paint any pending busy/loading state
        // before running synchronous WASM crypto work.
        nsh_core::prelude::next_frame().await;
        f()
    }
}

/// Derives a 32-byte Argon2id password KEK off the UI thread on native
/// (`blocking`) and in `<= 3.5ms` cooperative animation-frame slices on
/// `--target web` via `Argon2idStepper`, supporting immediate mid-KDF
/// cancellation (with automatic arena zeroization on drop) when
/// `should_continue()` becomes `false` (e.g. logout or session switch).
pub(super) async fn derive_password_kek_cooperative(
    password: String,
    salt: Vec<u8>,
    params: KdfParams,
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_variables))] should_continue: impl Fn() -> bool,
) -> Result<Option<[u8; 32]>, oarchat_core::NotebookCryptoError> {
    let password = zeroize::Zeroizing::new(password);
    #[cfg(not(target_arch = "wasm32"))]
    {
        run_cpu_task(move || {
            let res = notebook_crypto::derive_password_kek(&password, &salt, params);
            drop(password);
            res
        })
        .await
        .map(Some)
    }
    #[cfg(target_arch = "wasm32")]
    {
        // Yield a frame first so the busy indicator paints cleanly, then step
        // Argon2id in <= 3.5ms cooperative slices so animations/cancel remain
        // responsive even when unlocking desktop-created 64 MiB vaults on Web.
        nsh_core::prelude::next_frame().await;
        if !should_continue() {
            drop(password);
            return Ok(None);
        }
        // Absorb password into Argon2id H_0 and immediately zeroize & drop the
        // plaintext passphrase before spanning the multi-frame `.await` loop (#096).
        let stepper_res = notebook_crypto::Argon2idStepper::new(&password, &salt, params);
        drop(password);
        let mut stepper = stepper_res?;
        let perf = web_sys::window().and_then(|w| w.performance());
        let now_ms = || perf.as_ref().map_or_else(js_sys::Date::now, |p| p.now());
        let mut slice_start = now_ms();
        while !stepper.step(32) {
            if now_ms() - slice_start >= 3.5 {
                nsh_core::prelude::next_frame().await;
                if !should_continue() {
                    return Ok(None);
                }
                slice_start = now_ms();
            }
        }
        Ok(Some(stepper.finish()))
    }
}

/// Processes a batch of CPU-bound items off the UI thread on native and in
/// `<= 3.5ms` cooperative animation-frame slices on WebAssembly (`--target web`),
/// returning `None` if `should_continue` becomes `false` between slices.
pub(super) async fn run_cpu_sliced_vec<I, O>(
    items: Vec<I>,
    mut process: impl FnMut(I) -> Option<O> + Send + 'static,
    #[cfg_attr(not(target_arch = "wasm32"), allow(unused_variables))] should_continue: impl Fn() -> bool,
) -> Option<Vec<O>>
where
    I: Send + 'static,
    O: Send + 'static,
{
    #[cfg(not(target_arch = "wasm32"))]
    {
        let out = run_cpu_task(move || {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                if let Some(res) = process(item) {
                    out.push(res);
                }
            }
            out
        })
        .await;
        Some(out)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut out = Vec::with_capacity(items.len());
        let mut slice_start = js_sys::Date::now();
        for item in items {
            if js_sys::Date::now() - slice_start >= 3.5 {
                nsh_core::prelude::next_frame().await;
                if !should_continue() {
                    return None;
                }
                slice_start = js_sys::Date::now();
            }
            if let Some(res) = process(item) {
                out.push(res);
            }
        }
        Some(out)
    }
}

pub(super) fn build_locked_placeholder_note(dto: &NotebookNoteDto) -> DecryptedNotebookNote {
    DecryptedNotebookNote {
        id: dto.id,
        workspace_id: dto.workspace_id,
        owner_id: dto.owner_id,
        scope: dto.scope.clone(),
        channel_id: dto.channel_id,
        archived_channel_id: dto.archived_channel_id,
        folder_id: dto.folder_id,
        is_pinned: dto.is_pinned,
        is_starred: dto.is_starred,
        is_locked: dto.is_locked,
        unlocked_in_session: false,
        key_epoch: dto.key_epoch,
        version: dto.version,
        trashed_at: dto.trashed_at,
        created_at: dto.created_at,
        updated_at: dto.updated_at,
        member_count: dto.member_count,
        payload: NotePlaintextPayload {
            title: String::new(),
            tags: Vec::new(),
            blocks: Vec::new(),
        },
        dek: None,
    }
}

pub(super) fn decrypt_single_note_dto_with_status(
    dto: &NotebookNoteDto,
    secrets: &VaultSecrets,
    current_uid: Uuid,
    unlocked_in_session: bool,
) -> Option<(DecryptedNotebookNote, bool)> {
    if dto.is_locked && !unlocked_in_session {
        // Keep single-locked notes cryptographically undecrypted in RAM until
        // the user authenticates specifically for that note.
        let needs_rot = dto.scope == "private" && dto.archived_channel_id.is_some();
        return Some((build_locked_placeholder_note(dto), needs_rot));
    }
    let out = notebook_crypto::decrypt_note_payload_checked(dto, secrets, current_uid).ok()?;
    let needs_rot = out.needs_dek_rotation;
    Some((
        DecryptedNotebookNote {
            id: dto.id,
            workspace_id: dto.workspace_id,
            owner_id: dto.owner_id,
            scope: dto.scope.clone(),
            channel_id: dto.channel_id,
            archived_channel_id: dto.archived_channel_id,
            folder_id: dto.folder_id,
            is_pinned: dto.is_pinned,
            is_starred: dto.is_starred,
            is_locked: dto.is_locked,
            // Only record `unlocked_in_session` for notes that are actually locked;
            // ordinary unlocked notes must stay `false` so enabling single-note lock
            // on another device always prompts for re-authentication here (M1).
            unlocked_in_session: dto.is_locked && unlocked_in_session,
            key_epoch: dto.key_epoch,
            version: dto.version,
            trashed_at: dto.trashed_at,
            created_at: dto.created_at,
            updated_at: dto.updated_at,
            member_count: dto.member_count,
            payload: out.payload.clone(),
            dek: Some(out.dek),
        },
        needs_rot,
    ))
}

/// Offloads full decryption & FTS5 reindexing of notes and folders off the
/// Engine/UI thread so unlocking or hydrating never exceeds the 4.16ms frame
/// budget (`<= 4ms` cooperative slices on `--target web`), verifies
/// `(session_generation, active_workspace_id, secrets)` before commit, and
/// guards FTS5 writes with an atomic epoch so vault locking can never race with
/// late-arriving background index tasks.
pub(super) fn decrypt_raw_notes_into_store_async(
    store: ClientStore,
    raw_notes: Vec<NotebookNoteDto>,
    raw_folders: Vec<NotebookFolderDto>,
    secrets: VaultSecrets,
    ws_id: Uuid,
    sgen: u64,
) {
    decrypt_raw_notes_into_store_async_with_continuation(
        store,
        raw_notes,
        raw_folders,
        secrets,
        ws_id,
        sgen,
        None,
    );
}

pub(super) fn decrypt_raw_notes_into_store_async_with_continuation(
    store: ClientStore,
    raw_notes: Vec<NotebookNoteDto>,
    raw_folders: Vec<NotebookFolderDto>,
    secrets: VaultSecrets,
    ws_id: Uuid,
    sgen: u64,
    continuation_cursor: Option<(u64, i64)>,
) {
    let nb = store.notebook;
    let current_uid = notebook_owner_uid(store);
    let prev_unlocked: std::collections::HashSet<Uuid> = nb.notes.with_untracked(|all| {
        all.iter()
            .filter(|n| n.is_locked && n.unlocked_in_session)
            .map(|n| n.id)
            .collect()
    });
    // Snapshot existing note/folder IDs before async decryption so notes or
    // folders created and committed during decryption are never wiped (W3-F5).
    let prev_note_ids: std::collections::HashSet<Uuid> = nb
        .notes
        .with_untracked(|all| all.iter().map(|n| n.id).collect());
    let prev_folder_ids: std::collections::HashSet<Uuid> = nb
        .folders
        .with_untracked(|all| all.iter().map(|f| f.id).collect());
    // Snapshot `note_folder_move_gen` before async decryption so completed
    // `PUT /folder` moves (which do not bump `note.version`) survive full
    // hydration commits (W4a-F04).
    let prev_move_gens: std::collections::HashMap<Uuid, u64> =
        nb.note_folder_move_gen.with(|m| m.clone());
    let idx = nb.search_index.with(|i| i.clone());
    // Decouple full-decryption cancellation (`decrypt_gen`) from FTS5
    // `search_index.epoch` so concurrent folder rename/delete `reindex_all()`
    // never aborts hydration commits or page 51+ continuation (W6-10).
    let dgen = nb.decrypt_gen.with(|g| {
        *g = g.wrapping_add(1).max(1);
        *g
    });
    let expected_epoch = idx.bump_epoch();
    let rebuild_seq = idx.next_op_seq();
    spawn_app(async move {
        let raw_notes_c = raw_notes.clone();
        let raw_folders_c = raw_folders.clone();

        #[cfg(not(target_arch = "wasm32"))]
        let (decrypted, decrypted_folders, indexed_ok, rotation_needed_ids) = {
            let idx_c = idx.clone();
            run_cpu_task(move || {
                let mut dec_folders = Vec::with_capacity(raw_folders_c.len());
                for fdto in &raw_folders_c {
                    if let Ok(fp) = notebook_crypto::decrypt_folder_payload(fdto, &secrets) {
                        dec_folders.push(DecryptedNotebookFolder {
                            id: fdto.id,
                            workspace_id: fdto.workspace_id,
                            owner_id: fdto.owner_id,
                            parent_folder_id: fdto.parent_folder_id,
                            sort_order: fdto.sort_order,
                            version: fdto.version,
                            created_at: fdto.created_at,
                            updated_at: fdto.updated_at,
                            payload: fp,
                        });
                    }
                }
                dec_folders.sort_by(|a, b| {
                    a.sort_order
                        .cmp(&b.sort_order)
                        .then_with(|| a.created_at.cmp(&b.created_at))
                });
                let fnames: std::collections::HashMap<Uuid, String> = dec_folders
                    .iter()
                    .map(|f| (f.id, f.payload.name.clone()))
                    .collect();

                let mut dec_notes = Vec::with_capacity(raw_notes_c.len());
                let mut index_items = Vec::with_capacity(raw_notes_c.len());
                let mut rot_ids = std::collections::HashSet::new();
                for dto in &raw_notes_c {
                    let unlocked = !dto.is_locked || prev_unlocked.contains(&dto.id);
                    if let Some((n, needs_rot)) =
                        decrypt_single_note_dto_with_status(dto, &secrets, current_uid, unlocked)
                    {
                        if needs_rot {
                            rot_ids.insert(n.id);
                        }
                        if !n.is_trashed() && !n.is_locked_hidden() {
                            let fname = n.folder_id.and_then(|fid| fnames.get(&fid).cloned());
                            index_items.push((n.id, n.payload.clone(), fname));
                        }
                        dec_notes.push(n);
                    }
                }
                let indexed_ok =
                    idx_c.replace_all_checked_sequenced(expected_epoch, rebuild_seq, &index_items);
                dec_notes.sort_by(|a, b| {
                    b.is_pinned
                        .cmp(&a.is_pinned)
                        .then_with(|| b.updated_at.cmp(&a.updated_at))
                });
                (dec_notes, dec_folders, indexed_ok, rot_ids)
            })
            .await
        };

        #[cfg(target_arch = "wasm32")]
        let (decrypted, decrypted_folders, indexed_ok, rotation_needed_ids) = {
            let mut dec_folders = Vec::with_capacity(raw_folders_c.len());
            let mut slice_start = js_sys::Date::now();
            for fdto in &raw_folders_c {
                if js_sys::Date::now() - slice_start >= 3.5 {
                    nsh_core::prelude::next_frame().await;
                    if store.session_generation.get_untracked() != sgen
                        || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                        || nb.secrets.with(|s| s.is_none())
                        || nb.decrypt_gen.get() != dgen
                    {
                        return;
                    }
                    slice_start = js_sys::Date::now();
                }
                if let Ok(fp) = notebook_crypto::decrypt_folder_payload(fdto, &secrets) {
                    dec_folders.push(DecryptedNotebookFolder {
                        id: fdto.id,
                        workspace_id: fdto.workspace_id,
                        owner_id: fdto.owner_id,
                        parent_folder_id: fdto.parent_folder_id,
                        sort_order: fdto.sort_order,
                        version: fdto.version,
                        created_at: fdto.created_at,
                        updated_at: fdto.updated_at,
                        payload: fp,
                    });
                }
            }
            dec_folders.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            let fnames: std::collections::HashMap<Uuid, String> = dec_folders
                .iter()
                .map(|f| (f.id, f.payload.name.clone()))
                .collect();

            let mut dec_notes = Vec::with_capacity(raw_notes_c.len());
            let mut index_items = Vec::with_capacity(raw_notes_c.len());
            let mut rot_ids = std::collections::HashSet::new();
            for dto in &raw_notes_c {
                if js_sys::Date::now() - slice_start >= 3.5 {
                    nsh_core::prelude::next_frame().await;
                    if store.session_generation.get_untracked() != sgen
                        || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                        || nb.secrets.with(|s| s.is_none())
                        || nb.decrypt_gen.get() != dgen
                    {
                        return;
                    }
                    slice_start = js_sys::Date::now();
                }
                let unlocked = dto.is_locked && prev_unlocked.contains(&dto.id);
                if let Some((n, needs_rot)) =
                    decrypt_single_note_dto_with_status(dto, &secrets, current_uid, unlocked)
                {
                    if needs_rot {
                        rot_ids.insert(n.id);
                    }
                    if !n.is_trashed() && !n.is_locked_hidden() {
                        let fname = n.folder_id.and_then(|fid| fnames.get(&fid).cloned());
                        index_items.push((n.id, n.payload.clone(), fname));
                    }
                    dec_notes.push(n);
                }
            }
            // Cooperatively rebuild the full-text search index in <= 3.5ms slices
            // while preserving atomic epoch cancellation and note_op_seq ordering (#9, W2b-02).
            // If a concurrent `reindex_all()` bumped `idx.epoch`, skip finishing
            // this stale index write and trigger a post-commit `reindex_all()` (W6-10).
            let mut indexed_ok = idx.begin_replace_checked_sequenced(expected_epoch, rebuild_seq);
            if indexed_ok {
                for (nid, payload, fname) in &index_items {
                    if js_sys::Date::now() - slice_start >= 3.5 {
                        nsh_core::prelude::next_frame().await;
                        if store.session_generation.get_untracked() != sgen
                            || (!ws_id.is_nil()
                                && store.active_workspace_id.get_untracked() != ws_id)
                            || nb.secrets.with(|s| s.is_none())
                            || nb.decrypt_gen.get() != dgen
                        {
                            return;
                        }
                        slice_start = js_sys::Date::now();
                    }
                    if !idx.append_index_entry_checked_sequenced(
                        expected_epoch,
                        rebuild_seq,
                        *nid,
                        payload,
                        fname.as_deref(),
                    ) {
                        indexed_ok = false;
                        break;
                    }
                }
            }
            if indexed_ok {
                indexed_ok = idx.finish_replace_checked(expected_epoch);
            }
            dec_notes.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
            (dec_notes, dec_folders, indexed_ok, rot_ids)
        };

        if store.session_generation.get_untracked() != sgen || nb.secrets.with(|s| s.is_none()) {
            return;
        }
        let ws_switched = !ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id;
        if ws_switched || nb.decrypt_gen.get() != dgen {
            // If we exited early ONLY because the user switched workspaces while
            // `nb.secrets` is already installed and vault was not yet marked
            // Unlocked (and NOT in RecoveryOptional, W4a-F03), converge to
            // Unlocked and hydrate the new workspace (W3-F4).
            if ws_switched
                && !nb.is_unlocked_untracked()
                && nb.vault_stage.get_untracked() != NotebookVaultStage::RecoveryOptional
            {
                batch(|| {
                    nb.vault_stage.set(NotebookVaultStage::Unlocked);
                    nb.error_text.set(None);
                    nb.failed_attempts.set(0);
                });
                if store.live_mode.get_untracked() && has_live_session(store) {
                    hydrate_notebook(store);
                }
            }
            return;
        }
        let (mut decrypted, mut decrypted_folders) = (decrypted, decrypted_folders);
        let mut raw_notes = raw_notes;
        let mut raw_folders = raw_folders;

        // Preserve any concurrent active edits, debounced typing, in-flight
        // creates/saves/shares, offline queues, completed higher-version edits
        // (including PATCHes that landed on `raw_encrypted_notes` while
        // `nb.notes` was still empty, W4a-F01), completed folder moves
        // (W4a-F04), newly created notes/folders, and newly unlocked
        // single-locked notes (#010, W3-F5).
        let mut dirty_note_ids: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
        nb.save_debounce_gen
            .with(|m| dirty_note_ids.extend(m.keys().copied()));
        nb.in_flight_creates
            .with(|s| dirty_note_ids.extend(s.iter().copied()));
        nb.in_flight_saves.with(|m| {
            dirty_note_ids.extend(
                m.iter()
                    .filter(|&(_, &(_, entry_ws))| ws_id.is_nil() || entry_ws == ws_id)
                    .map(|(&nid, _)| nid),
            );
        });
        nb.in_flight_shares
            .with(|s| dirty_note_ids.extend(s.iter().copied()));
        nb.pending_resave_after_save
            .with(|s| dirty_note_ids.extend(s.iter().copied()));
        nb.pending_offline_creates
            .with(|s| dirty_note_ids.extend(s.iter().copied()));
        nb.pending_offline_saves
            .with(|s| dirty_note_ids.extend(s.iter().copied()));
        let dirty_md_note = nb.md_source_dirty_note.get();
        if let Some(md_id) = dirty_md_note {
            dirty_note_ids.insert(md_id);
        }
        let mut deleting_notes: std::collections::HashSet<Uuid> =
            nb.pending_offline_deletes.with(|s| s.clone());
        nb.in_flight_deletes
            .with(|s| deleting_notes.extend(s.iter().copied()));

        let live_notes = nb.notes.get_untracked();
        let live_raws = nb.raw_encrypted_notes.with(|r| r.clone());
        let mut live_merged_ids: std::collections::HashSet<Uuid> = std::collections::HashSet::new();
        for live_n in &live_notes {
            let nid = live_n.id;
            if deleting_notes.contains(&nid) {
                continue;
            }
            let is_dirty = dirty_note_ids.contains(&nid);
            let is_newly_created = !prev_note_ids.contains(&nid);
            let mut keep_live_note = false;
            if let Some(slot) = decrypted.iter_mut().find(|n| n.id == nid) {
                if is_dirty || live_n.version > slot.version {
                    *slot = live_n.clone();
                    keep_live_note = true;
                } else if live_n.is_locked
                    && live_n.unlocked_in_session
                    && !slot.unlocked_in_session
                    && live_n.version == slot.version
                {
                    slot.payload = live_n.payload.clone();
                    slot.dek = live_n.dek;
                    slot.unlocked_in_session = true;
                    nb.index_decrypted_note_async(slot);
                }
            } else if is_dirty || is_newly_created {
                decrypted.push(live_n.clone());
                keep_live_note = true;
            }
            if keep_live_note {
                live_merged_ids.insert(nid);
                nb.index_decrypted_note_async(live_n);
                if let Some(live_r) = live_raws.iter().find(|r| r.id == nid) {
                    if let Some(raw_slot) = raw_notes.iter_mut().find(|r| r.id == nid) {
                        if is_dirty || live_r.version >= raw_slot.version {
                            *raw_slot = live_r.clone();
                        }
                    } else {
                        raw_notes.push(live_r.clone());
                    }
                }
            }
        }
        // W4a-F01: An in-flight PATCH may complete while `nb.notes` is still
        // empty (right after unlock/hydration start), advancing ONLY
        // `nb.raw_encrypted_notes`. Merge higher-version `live_raws` entries
        // so we never regress version/ciphertext and trigger false 409s.
        let mut redecrypt_newer_raws: Vec<NotebookNoteDto> = Vec::new();
        for live_r in &live_raws {
            let nid = live_r.id;
            if deleting_notes.contains(&nid) || live_merged_ids.contains(&nid) {
                continue;
            }
            if let Some(raw_slot) = raw_notes.iter_mut().find(|r| r.id == nid)
                && live_r.version > raw_slot.version
            {
                let same_ct = live_r.ciphertext_b64 == raw_slot.ciphertext_b64
                    && live_r.ciphertext_nonce_b64 == raw_slot.ciphertext_nonce_b64;
                *raw_slot = live_r.clone();
                if same_ct {
                    if let Some(slot) = decrypted.iter_mut().find(|n| n.id == nid) {
                        slot.version = live_r.version;
                        slot.updated_at = live_r.updated_at;
                        slot.is_pinned = live_r.is_pinned;
                        slot.is_starred = live_r.is_starred;
                        slot.is_locked = live_r.is_locked;
                        slot.folder_id = live_r.folder_id;
                        slot.trashed_at = live_r.trashed_at;
                    }
                } else {
                    redecrypt_newer_raws.push(live_r.clone());
                }
            }
        }
        if !redecrypt_newer_raws.is_empty()
            && let Some(sec_now) = nb.secrets.with(|s| s.clone())
        {
            let redec = run_cpu_task(move || {
                let mut out = Vec::with_capacity(redecrypt_newer_raws.len());
                for dto in redecrypt_newer_raws {
                    if dto.is_locked {
                        let needs_rot = dto.scope == "private" && dto.archived_channel_id.is_some();
                        out.push((
                            DecryptedNotebookNote {
                                id: dto.id,
                                workspace_id: dto.workspace_id,
                                owner_id: dto.owner_id,
                                scope: dto.scope,
                                channel_id: dto.channel_id,
                                archived_channel_id: dto.archived_channel_id,
                                folder_id: dto.folder_id,
                                is_pinned: dto.is_pinned,
                                is_starred: dto.is_starred,
                                is_locked: true,
                                unlocked_in_session: false,
                                key_epoch: dto.key_epoch,
                                version: dto.version,
                                trashed_at: dto.trashed_at,
                                created_at: dto.created_at,
                                updated_at: dto.updated_at,
                                member_count: dto.member_count,
                                payload: NotePlaintextPayload::default(),
                                dek: None,
                            },
                            needs_rot,
                        ));
                    } else if let Ok(dec_out) =
                        notebook_crypto::decrypt_note_payload_checked(&dto, &sec_now, current_uid)
                    {
                        out.push((
                            DecryptedNotebookNote {
                                id: dto.id,
                                workspace_id: dto.workspace_id,
                                owner_id: dto.owner_id,
                                scope: dto.scope,
                                channel_id: dto.channel_id,
                                archived_channel_id: dto.archived_channel_id,
                                folder_id: dto.folder_id,
                                is_pinned: dto.is_pinned,
                                is_starred: dto.is_starred,
                                is_locked: false,
                                unlocked_in_session: false,
                                key_epoch: dto.key_epoch,
                                version: dto.version,
                                trashed_at: dto.trashed_at,
                                created_at: dto.created_at,
                                updated_at: dto.updated_at,
                                member_count: dto.member_count,
                                payload: dec_out.payload.clone(),
                                dek: Some(dec_out.dek),
                            },
                            dec_out.needs_dek_rotation,
                        ));
                    }
                }
                out
            })
            .await;
            if store.session_generation.get_untracked() != sgen
                || (!ws_id.is_nil() && store.active_workspace_id.get_untracked() != ws_id)
                || nb.secrets.with(|s| s.is_none())
                || idx.current_epoch() != expected_epoch
            {
                return;
            }
            nb.notes_needing_dek_rotation.with(|s| {
                s.extend(rotation_needed_ids.iter().copied());
            });
            for (n, needs_rot) in redec {
                nb.notes_needing_dek_rotation.with(|s| {
                    if needs_rot {
                        s.insert(n.id);
                    } else {
                        s.remove(&n.id);
                    }
                });
                nb.index_decrypted_note_async(&n);
                if let Some(slot) = decrypted.iter_mut().find(|x| x.id == n.id) {
                    *slot = n;
                } else {
                    decrypted.push(n);
                }
            }
        } else {
            nb.notes_needing_dek_rotation.with(|s| {
                s.extend(rotation_needed_ids.iter().copied());
            });
        }
        if !deleting_notes.is_empty() {
            decrypted.retain(|n| !deleting_notes.contains(&n.id));
            raw_notes.retain(|r| !deleting_notes.contains(&r.id));
        }
        let pending_trash = nb.pending_note_trash_ops.with(|m| m.clone());
        if !pending_trash.is_empty() {
            let now = Utc::now();
            for n in &mut decrypted {
                if let Some(&want_trash) = pending_trash.get(&n.id) {
                    n.trashed_at = want_trash.then_some(now);
                }
            }
            for r in &mut raw_notes {
                if let Some(&want_trash) = pending_trash.get(&r.id) {
                    r.trashed_at = want_trash.then_some(now);
                }
            }
        }
        let pending_moves = nb.pending_note_folder_moves.with(|m| m.clone());
        let in_flight_moves: std::collections::HashSet<Uuid> = nb
            .in_flight_note_folder_moves
            .with(|m| m.keys().copied().collect());
        let cur_move_gens = nb.note_folder_move_gen.with(|m| m.clone());
        let has_completed_moves = cur_move_gens
            .iter()
            .any(|(nid, g)| prev_move_gens.get(nid) != Some(g));
        if !pending_moves.is_empty() || !in_flight_moves.is_empty() || has_completed_moves {
            for n in &mut decrypted {
                let move_gen_changed = cur_move_gens.get(&n.id) != prev_move_gens.get(&n.id);
                if let Some(&target_fid) = pending_moves.get(&n.id) {
                    if n.folder_id != target_fid {
                        n.folder_id = target_fid;
                        nb.index_decrypted_note_async(n);
                    }
                } else if (in_flight_moves.contains(&n.id) || move_gen_changed)
                    && let Some(new_fid) = live_notes
                        .iter()
                        .find(|x| x.id == n.id)
                        .map(|x| x.folder_id)
                        .or_else(|| live_raws.iter().find(|x| x.id == n.id).map(|x| x.folder_id))
                    && n.folder_id != new_fid
                {
                    n.folder_id = new_fid;
                    nb.index_decrypted_note_async(n);
                }
            }
            for r in &mut raw_notes {
                let move_gen_changed = cur_move_gens.get(&r.id) != prev_move_gens.get(&r.id);
                if let Some(&target_fid) = pending_moves.get(&r.id) {
                    r.folder_id = target_fid;
                } else if (in_flight_moves.contains(&r.id) || move_gen_changed)
                    && let Some(new_fid) = live_notes
                        .iter()
                        .find(|x| x.id == r.id)
                        .map(|x| x.folder_id)
                        .or_else(|| live_raws.iter().find(|x| x.id == r.id).map(|x| x.folder_id))
                {
                    r.folder_id = new_fid;
                }
            }
        }

        let mut keep_live_folders: std::collections::HashSet<Uuid> =
            std::collections::HashSet::new();
        nb.pending_folder_creates
            .with(|s| keep_live_folders.extend(s.iter().copied()));
        nb.pending_folder_updates
            .with(|s| keep_live_folders.extend(s.iter().copied()));
        let live_in_flight_folders: std::collections::HashSet<Uuid> = nb
            .in_flight_folder_ops
            .with(|m| m.keys().copied().collect());
        keep_live_folders.extend(live_in_flight_folders.iter().copied());
        let mut del_live_folders: std::collections::HashSet<Uuid> =
            nb.pending_folder_deletes.with(|s| s.clone());
        nb.in_flight_folder_deletes
            .with(|m| del_live_folders.extend(m.keys().copied()));
        let live_dec_folders = nb.folders.get_untracked();
        let live_raw_folders = nb.raw_encrypted_folders.with(|f| f.clone());
        for &fid in &live_in_flight_folders {
            if !nb.pending_folder_creates.with(|s| s.contains(&fid))
                && !live_dec_folders.iter().any(|f| f.id == fid)
            {
                del_live_folders.insert(fid);
            }
        }
        let mut folders_mutated = false;
        for lf in &live_dec_folders {
            let fid = lf.id;
            if del_live_folders.contains(&fid) {
                continue;
            }
            let is_pending = keep_live_folders.contains(&fid);
            let is_newly_created = !prev_folder_ids.contains(&fid);
            let mut keep_folder = false;
            if let Some(slot) = decrypted_folders.iter_mut().find(|f| f.id == fid) {
                if (is_pending && lf.version >= slot.version) || lf.version > slot.version {
                    *slot = lf.clone();
                    keep_folder = true;
                }
            } else if is_pending || is_newly_created {
                decrypted_folders.push(lf.clone());
                keep_folder = true;
            }
            if keep_folder {
                folders_mutated = true;
                if let Some(lrf) = live_raw_folders.iter().find(|f| f.id == fid) {
                    if let Some(slot) = raw_folders.iter_mut().find(|f| f.id == fid) {
                        if (is_pending && lrf.version >= slot.version) || lrf.version > slot.version
                        {
                            *slot = lrf.clone();
                        }
                    } else {
                        raw_folders.push(lrf.clone());
                    }
                }
            }
        }
        if !del_live_folders.is_empty() {
            decrypted_folders.retain(|f| !del_live_folders.contains(&f.id));
            raw_folders.retain(|f| !del_live_folders.contains(&f.id));
            folders_mutated = true;
        }
        if folders_mutated {
            decrypted_folders.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
        }
        decrypted.sort_by(|a, b| {
            b.is_pinned
                .cmp(&a.is_pinned)
                .then_with(|| b.updated_at.cmp(&a.updated_at))
        });

        let prev_active = nb.active_note_id.get_untracked();
        let next_active = prev_active
            .filter(|id| decrypted.iter().any(|n| n.id == *id))
            .or_else(|| decrypted.iter().find(|n| !n.is_trashed()).map(|n| n.id))
            .or_else(|| decrypted.first().map(|n| n.id));
        let preserve_active_md_draft = next_active.is_some()
            && next_active == prev_active
            && (dirty_md_note == next_active
                || (nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource
                    && next_active.is_some_and(|aid| dirty_note_ids.contains(&aid))));
        let valid_folder_ids: std::collections::HashSet<Uuid> =
            decrypted_folders.iter().map(|f| f.id).collect();
        nb.raw_encrypted_notes.replace(raw_notes);
        nb.raw_encrypted_folders.replace(raw_folders);
        batch(|| {
            if let NotebookScopeFilter::Folder(fid) = nb.scope_filter.get_untracked()
                && !valid_folder_ids.contains(&fid)
            {
                nb.scope_filter.set(NotebookScopeFilter::All);
            }
            if let Some(fid) = nb.mobile_active_folder_id.get_untracked()
                && !valid_folder_ids.contains(&fid)
            {
                nb.mobile_active_folder_id.set(None);
            }
            nb.folders.set(decrypted_folders);
            nb.notes.set(decrypted);
            nb.active_note_id.set(next_active);
            // Never overwrite `RecoveryOptional` (preserve recovery confirmation
            // screen & prevent leaking unuploaded `pending_recovery_code`, W4a-F03),
            // and never unconditionally clear `nb.busy` (vault ops own `busy`, W4a-F02).
            if nb.vault_stage.get_untracked() != NotebookVaultStage::RecoveryOptional {
                nb.vault_stage.set(NotebookVaultStage::Unlocked);
            }
            nb.sync_status.set(NotebookSyncStatus::Synced);
            nb.error_text.set(None);
            nb.failed_attempts.set(0);
            nb.bump_structure();
        });
        nb.sync_active_note_to_filtered();
        if !preserve_active_md_draft {
            nb.sync_md_source_draft_for_active();
        }
        if !indexed_ok || idx.current_epoch() != expected_epoch {
            // Concurrent folder rename/delete bumped `search_index.epoch` while
            // full decryption was running: schedule a clean reindex over the
            // newly committed notes/folders (W6-10).
            nb.reindex_all();
        }
        flush_pending_offline_saves(store);
        resume_pending_conflict_image_reencryptions(store);
        // Serialize page 51+ continuation AFTER pages 1..=50 have committed so
        // concurrent continuation deltas are never wiped by `nb.notes.set` (#011, W2b-11).
        if let Some((hgen, next_cur)) = continuation_cursor {
            continue_paginated_notebook_hydration(store, ws_id, sgen, hgen, next_cur);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn decode_file_uri_handles_utf8_spaces_and_rejects_unsafe_uris() {
        assert_eq!(
            decode_file_uri_to_path("file:///tmp/%E7%AC%94%E8%AE%B0%202026.md"),
            Some(std::path::PathBuf::from("/tmp/笔记 2026.md"))
        );
        assert_eq!(
            decode_file_uri_to_path("file://localhost/tmp/ok.png"),
            Some(std::path::PathBuf::from("/tmp/ok.png"))
        );
        assert_eq!(
            decode_file_uri_to_path("/plain/path/no-scheme.png"),
            None,
            "bare paths without file:// must be rejected"
        );
        assert_eq!(
            decode_file_uri_to_path("file://attacker.example/share/secret.png"),
            None,
            "non-empty / UNC authorities must be rejected"
        );
        assert_eq!(
            decode_file_uri_to_path("file:///tmp/../etc/passwd"),
            None,
            "parent-dir traversal must be rejected"
        );
    }

    #[test]
    fn keychain_scope_binds_user_and_origin_without_nil_fallback() {
        let uid = Uuid::from_u128(0x1111_2222_3333_4444_5555_6666_7777_8888);
        let s1 = keychain_scope_for_account(uid, "https://chat.acme.dev/");
        let s2 = keychain_scope_for_account(uid, "https://chat.acme.dev");
        let s3 = keychain_scope_for_account(uid, "https://other.acme.dev");
        let s_http = keychain_scope_for_account(uid, "http://chat.acme.dev");
        let s_sub = keychain_scope_for_account(uid, "https://chat.acme.dev/tenant-b");
        assert_eq!(s1, s2);
        assert_ne!(s1, s3);
        assert_ne!(s1, s_http);
        assert_ne!(s1, s_sub);
        assert!(s1.contains(&uid.to_string()));
        assert_eq!(
            legacy_keychain_scope_for_account(uid, "https://chat.acme.dev/").as_deref(),
            Some(format!("{uid}.chat.acme.dev").as_str())
        );
        assert!(legacy_keychain_scope_for_account(uid, "http://chat.acme.dev").is_none());
        assert!(legacy_keychain_scope_for_account(uid, "https://chat.acme.dev/sub").is_none());
    }

    #[test]
    fn image_pipeline_binds_blob_aad_redacts_debug_and_keeps_full_res_distinct() {
        // Synthesize an 800x600 RGBA PNG (> 640px thumb edge) so full-res and thumb differ!
        let mut rgba = vec![0u8; 800 * 600 * 4];
        for (i, chunk) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            chunk[0] = (i % 251) as u8;
            chunk[1] = ((i / 3) % 239) as u8;
            chunk[2] = ((i / 7) % 223) as u8;
            chunk[3] = 255;
        }
        let png = encode_clean_png(800, 600, &rgba).expect("encode test png");
        let ws = Uuid::new_v4();
        let nid = Uuid::new_v4();
        let prep = strip_exif_and_encrypt_image_for_note(&png, "test.png", ws, nid)
            .expect("strip EXIF and encrypt image");

        assert_eq!(prep.width, 800);
        assert_eq!(prep.height, 600);
        assert!(prep.orig_data_uri.starts_with("data:image/png;base64,"));
        assert!(prep.preview_data_uri.starts_with("data:image/png;base64,"));
        assert_ne!(
            prep.orig_data_uri, prep.preview_data_uri,
            "full-res orig_data_uri must NOT be collapsed to 640px thumbnail"
        );
        assert!(!prep.thumb_cipher.is_empty());

        // Debug representation must NEVER leak dek_b64 (P2 secret redaction)
        let dbg = format!("{prep:?}");
        assert!(!dbg.contains(&prep.dek_b64));
        assert!(dbg.contains("[REDACTED]"));

        // Blob ciphertext MUST verify against exact BlobCryptoContext AAD and fail on mismatch
        let ctx_ok = BlobCryptoContext {
            workspace_id: ws,
            note_id: nid,
            blob_id: prep.orig_blob_id,
            kind: "original",
        };
        let plain = notebook_crypto::decrypt_blob_bytes(
            &prep.orig_cipher,
            &prep.orig_nonce_b64,
            &prep.dek_b64,
            &ctx_ok,
        )
        .expect("decrypt with exact AAD");
        assert!(!plain.is_empty());

        let ctx_wrong_note = BlobCryptoContext {
            workspace_id: ws,
            note_id: Uuid::new_v4(),
            blob_id: prep.orig_blob_id,
            kind: "original",
        };
        assert!(
            notebook_crypto::decrypt_blob_bytes(
                &prep.orig_cipher,
                &prep.orig_nonce_b64,
                &prep.dek_b64,
                &ctx_wrong_note,
            )
            .is_err(),
            "blob decryption must reject cross-note AAD swap"
        );
    }

    #[test]
    fn keychain_scope_seq_rejects_out_of_order_clear_after_save() {
        let scope = format!("test-scope-{}", Uuid::new_v4());
        let other_scope = format!("test-other-{}", Uuid::new_v4());

        let clear_seq = next_keychain_scope_seq(&scope);
        let save_seq = next_keychain_scope_seq(&scope);
        let other_seq = next_keychain_scope_seq(&other_scope);

        assert!(save_seq > clear_seq);
        assert!(
            !is_keychain_scope_seq_latest(&scope, clear_seq),
            "earlier clear must NOT execute after a newer save on the same scope (#050)"
        );
        assert!(
            is_keychain_scope_seq_latest(&scope, save_seq),
            "latest save on scope must be allowed"
        );
        assert!(
            is_keychain_scope_seq_latest(&other_scope, other_seq),
            "independent scope must not be invalidated by another scope's ops"
        );

        bump_all_keychain_scope_seqs();
        assert!(
            !is_keychain_scope_seq_latest(&scope, save_seq),
            "logout/reset bump must invalidate all prior per-scope ops"
        );
        assert!(!is_keychain_scope_seq_latest(&other_scope, other_seq));
    }
}
