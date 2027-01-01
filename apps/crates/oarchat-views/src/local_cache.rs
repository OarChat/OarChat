//! Off-UI-thread Local-First SQLite WAL Cache & Durable Offline Outbox.
use crate::live_api::{channel_from_dto, message_from_dto, message_from_dto_at, spawn_app};
use crate::state::{
    AttachmentItem, ChatMessageItem, ClientStore, DraftMention, LinkPreviewItem,
    draft_mentions_from_dtos, draft_mentions_to_dtos,
};
use chrono::Utc;
use nsh_core::prelude::batch;
use oarchat_core::{CredentialStore, LocalDraftRecord, OutboxEntry};
use oarchat_i18n::api_error_text::api_error_text;
use oarchat_protocol::WorkspaceBillingDto;
use oarchat_protocol::models::{
    AttachmentRequest, ChannelCategoryDto, ChannelDto, DraftDto, FileDto, LaterItemDto, MentionDto,
    MessageDto, PinnedMessageDto, SavedItemDto, SendMessageRequest, ThreadSummaryDto,
    WorkspaceMemberDto,
};
use oarchat_theme::OpsToastTone;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
const LINK_PREVIEWS_CACHE_PREF_KEY: &str = "oarchat.link_previews.v1";
#[cfg(not(target_arch = "wasm32"))]
const SUMMARY_CACHE_KEYS_PREF_KEY: &str = "oarchat.summary_cache_keys.v1";
#[cfg(not(target_arch = "wasm32"))]
const WORKSPACE_SUMMARY_PREF_PREFIXES: [&str; 8] = [
    "members", "threads", "mentions", "saved", "later", "files", "billing", "cats",
];
const MAX_PERSISTED_LINK_PREVIEWS: usize = 256;
const LINK_PREVIEW_DISK_TTL_SECS: i64 = 7 * 86_400;

fn is_clearable_summary_pref_key(key: &str) -> bool {
    key.starts_with("oarchat.pinned.")
        || key.starts_with("oarchat.threads.")
        || key.starts_with("oarchat.mentions.")
        || key.starts_with("oarchat.saved.")
        || key.starts_with("oarchat.later.")
        || key.starts_with("oarchat.files.")
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn merge_notebook_notes_in_map(
    by_ws: &mut std::collections::HashMap<
        Uuid,
        std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookNoteDto>,
    >,
    deleted: &mut HashSet<Uuid>,
    incoming: Vec<oarchat_protocol::notebook::NotebookNoteDto>,
) -> Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookNoteDto>)> {
    let mut touched_ws: HashSet<Uuid> = HashSet::new();
    for note in incoming {
        deleted.remove(&note.id);
        let ws = note.workspace_id;
        by_ws.entry(ws).or_default().insert(note.id, note);
        touched_ws.insert(ws);
    }
    touched_ws
        .into_iter()
        .map(|ws| {
            let list = by_ws
                .get(&ws)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            (ws, list)
        })
        .collect()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn merge_notebook_folders_in_map(
    by_ws: &mut std::collections::HashMap<
        Uuid,
        std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookFolderDto>,
    >,
    deleted: &mut HashSet<Uuid>,
    incoming: Vec<oarchat_protocol::notebook::NotebookFolderDto>,
) -> Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookFolderDto>)> {
    let mut touched_ws: HashSet<Uuid> = HashSet::new();
    for folder in incoming {
        deleted.remove(&folder.id);
        let ws = folder.workspace_id;
        by_ws.entry(ws).or_default().insert(folder.id, folder);
        touched_ws.insert(ws);
    }
    touched_ws
        .into_iter()
        .map(|ws| {
            let list = by_ws
                .get(&ws)
                .map(|m| m.values().cloned().collect())
                .unwrap_or_default();
            (ws, list)
        })
        .collect()
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn remove_notebook_note_in_map(
    by_ws: &mut std::collections::HashMap<
        Uuid,
        std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookNoteDto>,
    >,
    deleted: &mut HashSet<Uuid>,
    workspace_id: Uuid,
    note_id: Uuid,
) -> Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookNoteDto>)> {
    deleted.insert(note_id);
    let mut out = Vec::new();
    if !workspace_id.is_nil() {
        if let Some(m) = by_ws.get_mut(&workspace_id) {
            m.remove(&note_id);
            out.push((workspace_id, m.values().cloned().collect()));
        }
    } else {
        for (&ws, m) in by_ws.iter_mut() {
            if m.remove(&note_id).is_some() {
                out.push((ws, m.values().cloned().collect()));
            }
        }
    }
    out
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
pub(crate) fn remove_notebook_folder_in_map(
    by_ws: &mut std::collections::HashMap<
        Uuid,
        std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookFolderDto>,
    >,
    deleted: &mut HashSet<Uuid>,
    workspace_id: Uuid,
    folder_id: Uuid,
) -> Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookFolderDto>)> {
    deleted.insert(folder_id);
    let mut out = Vec::new();
    if !workspace_id.is_nil() {
        if let Some(m) = by_ws.get_mut(&workspace_id) {
            m.remove(&folder_id);
            out.push((workspace_id, m.values().cloned().collect()));
        }
    } else {
        for (&ws, m) in by_ws.iter_mut() {
            if m.remove(&folder_id).is_some() {
                out.push((ws, m.values().cloned().collect()));
            }
        }
    }
    out
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn is_web_message_cache_idb_key(key: &str) -> bool {
    key == "link_previews"
        || key.starts_with("ch_msgs:")
        || key.starts_with("thread_replies:")
        || key.starts_with("ch_pinned:")
        || key.starts_with("ws_files:")
        || key.starts_with("ws_threads:")
        || key.starts_with("ws_mentions:")
        || key.starts_with("ws_saved:")
        || key.starts_with("ws_later:")
        || key.starts_with("issues_cache.")
        || is_clearable_summary_pref_key(key)
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn upsert_channel_dto_if_cached_in_map(
    channel_dtos: &mut std::collections::HashMap<Uuid, Vec<MessageDto>>,
    deleted_message_ids: &HashSet<Uuid>,
    write_superseded: bool,
    channel_id: Uuid,
    dto: MessageDto,
) -> Option<Vec<MessageDto>> {
    if write_superseded || dto.parent_id.is_some() || deleted_message_ids.contains(&dto.id) {
        return None;
    }
    let entry = channel_dtos.get_mut(&channel_id)?;
    let incoming_id = dto.id;
    entry.retain(|d| d.id != incoming_id && !deleted_message_ids.contains(&d.id));
    entry.push(dto);
    entry.sort_by_key(|d| (d.seq, d.created_at));
    if entry.len() > 80 {
        let drop_n = entry.len() - 80;
        entry.drain(0..drop_n);
    }
    Some(entry.clone())
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn is_web_notebook_cache_idb_key(key: &str) -> bool {
    key.starts_with("nb_vault.") || key.starts_with("nb_notes.") || key.starts_with("nb_folders.")
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn should_drop_staged_web_idb_write(
    key: &str,
    enqueued_gen: u64,
    cache_clear_gen: u64,
    deleted_key_gens: &std::collections::HashMap<String, u64>,
) -> bool {
    if is_web_message_cache_idb_key(key) && cache_clear_gen > 0 && enqueued_gen <= cache_clear_gen {
        return true;
    }
    if deleted_key_gens
        .get(key)
        .is_some_and(|&deleted_gen| deleted_gen > 0 && enqueued_gen <= deleted_gen)
    {
        return true;
    }
    false
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn should_drop_staged_web_idb_write_with_nb(
    key: &str,
    enqueued_gen: u64,
    cache_clear_gen: u64,
    notebook_clear_gen: u64,
    deleted_key_gens: &std::collections::HashMap<String, u64>,
) -> bool {
    if is_web_notebook_cache_idb_key(key)
        && notebook_clear_gen > 0
        && enqueued_gen <= notebook_clear_gen
    {
        return true;
    }
    should_drop_staged_web_idb_write(key, enqueued_gen, cache_clear_gen, deleted_key_gens)
}

#[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
fn record_web_idb_deleted_key_gen(
    deleted_key_gens: &mut std::collections::HashMap<String, u64>,
    key: String,
    mutation_gen: u64,
    cache_clear_gen: u64,
) {
    let slot = deleted_key_gens.entry(key).or_insert(0);
    *slot = (*slot).max(mutation_gen);
    if deleted_key_gens.len() > 512 {
        deleted_key_gens.retain(|k, g| !(is_web_message_cache_idb_key(k) && *g <= cache_clear_gen));
    }
    if deleted_key_gens.len() > 512 {
        let mut gens: Vec<u64> = deleted_key_gens.values().copied().collect();
        gens.sort_unstable();
        let cutoff = gens[gens.len() / 2];
        deleted_key_gens.retain(|_, g| *g > cutoff);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PersistedLinkPreviewRecord {
    pub url: String,
    pub host: String,
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub site_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_image_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote_avatar_path: Option<String>,
    pub cached_at_ts: i64,
}

fn upsert_persisted_link_preview_vec(
    records: &mut Vec<PersistedLinkPreviewRecord>,
    rec: PersistedLinkPreviewRecord,
    now_ts: i64,
) {
    let min_ts = now_ts - LINK_PREVIEW_DISK_TTL_SECS;
    records.retain(|r| r.cached_at_ts >= min_ts && r.url != rec.url);
    records.push(rec);
    if records.len() > MAX_PERSISTED_LINK_PREVIEWS {
        let drop_n = records.len() - MAX_PERSISTED_LINK_PREVIEWS;
        records.drain(..drop_n);
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn decode_persisted_link_previews(
    raw: Option<&str>,
    now_ts: i64,
) -> Vec<PersistedLinkPreviewRecord> {
    let Some(raw) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let min_ts = now_ts - LINK_PREVIEW_DISK_TTL_SECS;
    serde_json::from_str::<Vec<PersistedLinkPreviewRecord>>(raw)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| !r.url.is_empty() && r.cached_at_ts >= min_ts)
        .collect()
}

macro_rules! cfg_items {
    (native => { $($ni:item)* } web => { $($wi:item)* }) => {
        $(#[cfg(not(target_arch = "wasm32"))] $ni)*
        $(#[cfg(target_arch = "wasm32")] $wi)*
    };
}
macro_rules! dual_target {
    (native => $nb:block, web => $wb:block) => {{
        #[cfg(not(target_arch = "wasm32"))]
        $nb
        #[cfg(target_arch = "wasm32")]
        $wb
    }};
}

macro_rules! compact_items { ($($i:item)*) => { $($i)* }; }
compact_items! {
    static SESSION_GENERATION: AtomicU64 = AtomicU64::new(1);
    static CACHE_OP_SEQ: AtomicU64 = AtomicU64::new(0);
    static OUTBOX_FLUSH_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
    pub fn current_session_generation() -> u64 { SESSION_GENERATION.load(Ordering::SeqCst) }
    pub fn bump_session_generation() -> u64 { SESSION_GENERATION.fetch_add(1, Ordering::SeqCst) + 1 }
    pub fn next_cache_op_seq() -> u64 { CACHE_OP_SEQ.fetch_add(1, Ordering::SeqCst) + 1 }
    struct OutboxFlushGuard;
    impl Drop for OutboxFlushGuard {
        fn drop(&mut self) { OUTBOX_FLUSH_IN_FLIGHT.store(false, Ordering::SeqCst); }
    }
    fn sort_msgs(msgs: &mut [ChatMessageItem]) {
        msgs.sort_by_key(|m| (m.channel_id, if m.pending_outbox { i64::MAX } else { m.seq }, m.created_at));
    }
}

cfg_items! {
    native => {
        use oarchat_core::{KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY, LocalStore, store::SqliteLocalStore};
        use oarchat_protocol::models::ReactionDto;
        use std::collections::{BTreeMap, BTreeSet};
        use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
        static PENDING_WIPE_GEN: AtomicU64 = AtomicU64::new(0);
        static PENDING_NOTEBOOK_CLEAR_SEQ: AtomicU64 = AtomicU64::new(0);
        static NATIVE_SQLITE: OnceLock<Option<Arc<SqliteLocalStore>>> = OnceLock::new();
        struct CredentialIoState {
            last_applied_gen: u64,
            last_saved_gen: u64,
            dirty_creds: Option<(u64, oarchat_core::StoredCredentials)>,
            retry_scheduled: bool,
        }
        static CREDENTIAL_IO_LOCK: Mutex<CredentialIoState> = Mutex::new(CredentialIoState {
            last_applied_gen: 0,
            last_saved_gen: 0,
            dirty_creds: None,
            retry_scheduled: false,
        });
        static LEGACY_DRIFT_MIGRATION_STARTED: AtomicBool = AtomicBool::new(false);
        static UNSYNCED_CRED_WRITE_MEM: AtomicBool = AtomicBool::new(false);
        const CACHE_OWNER_PREF_KEY: &str = "oarchat.cache_owner_user_id";
        const CACHE_ORIGIN_PREF_KEY: &str = "oarchat.cache_owner_origin";
        const LEGACY_OUTBOX_ADOPTED_KEY: &str = "oarchat.nsh_legacy_outbox_adopted_v1";
        const MAX_SQLITE_MESSAGES_PER_CHANNEL: usize = 1000;
        fn persist_unsynced_cred_marker(dirty: bool) {
            UNSYNCED_CRED_WRITE_MEM.store(dirty, Ordering::SeqCst);
            if let Some(db) = native_store() {
                let _ = db.set_preference(
                    KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY,
                    if dirty { "1" } else { "" },
                );
            }
        }
        #[cfg(target_os = "android")]
        fn try_deferred_legacy_drift_migration_for_owner<S: LocalStore>(
            cands: &[std::path::PathBuf],
            db: &S,
            uid: Uuid,
        ) {
            if cands.iter().any(|p| p.exists()) {
                let _ = oarchat_core::legacy_migration::migrate_legacy_drift_from_candidates_matching_user(
                    cands, db, uid,
                );
            }
        }
        #[derive(Clone, Debug, Default, PartialEq, Eq)]
        struct DesiredCacheBinding {
            sgen: u64,
            owner: Option<Uuid>,
            origin: Option<String>,
        }
        static DESIRED_CACHE_BINDING: Mutex<DesiredCacheBinding> = Mutex::new(DesiredCacheBinding {
            sgen: 0,
            owner: None,
            origin: None,
        });
        #[derive(Default)]
        struct LocalDbIoState {
            last_gen: u64,
            last_wiped_gen: u64,
            verified_owner: Option<Uuid>,
            verified_origin: Option<String>,
            legacy_outbox_adopted: bool,
            workspace_channels_seq: BTreeMap<Uuid, u64>,
            channel_purge_seq: BTreeMap<Uuid, u64>,
            channel_live_seq: BTreeMap<Uuid, u64>,
            tracked_summary_pref_keys: BTreeSet<String>,
            notebook_clear_seq: u64,
            notebook_vault_seq: BTreeMap<Uuid, u64>,
            notebook_ws_notes_replace_seq: BTreeMap<Uuid, u64>,
            notebook_ws_notes_latest_seq: BTreeMap<Uuid, u64>,
            notebook_ws_folders_replace_seq: BTreeMap<Uuid, u64>,
            notebook_ws_folders_latest_seq: BTreeMap<Uuid, u64>,
            notebook_note_seq: BTreeMap<Uuid, u64>,
            notebook_folder_seq: BTreeMap<Uuid, u64>,
        }
        static LOCAL_DB_IO_LOCK: Mutex<LocalDbIoState> = Mutex::new(LocalDbIoState {
            last_gen: 0,
            last_wiped_gen: 0,
            verified_owner: None,
            verified_origin: None,
            legacy_outbox_adopted: false,
            workspace_channels_seq: BTreeMap::new(),
            channel_purge_seq: BTreeMap::new(),
            channel_live_seq: BTreeMap::new(),
            tracked_summary_pref_keys: BTreeSet::new(),
            notebook_clear_seq: 0,
            notebook_vault_seq: BTreeMap::new(),
            notebook_ws_notes_replace_seq: BTreeMap::new(),
            notebook_ws_notes_latest_seq: BTreeMap::new(),
            notebook_ws_folders_replace_seq: BTreeMap::new(),
            notebook_ws_folders_latest_seq: BTreeMap::new(),
            notebook_note_seq: BTreeMap::new(),
            notebook_folder_seq: BTreeMap::new(),
        });
        fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
        fn db_pref<S: LocalStore>(db: &S, key: &str) -> Option<String> { db.get_preference(key).ok().flatten() }
        fn clear_io_seq_maps(io: &mut LocalDbIoState) {
            io.workspace_channels_seq.clear();
            io.channel_purge_seq.clear();
            io.channel_live_seq.clear();
            io.tracked_summary_pref_keys.clear();
            io.notebook_clear_seq = PENDING_NOTEBOOK_CLEAR_SEQ.load(Ordering::SeqCst);
            io.notebook_vault_seq.clear();
            io.notebook_ws_notes_replace_seq.clear();
            io.notebook_ws_notes_latest_seq.clear();
            io.notebook_ws_folders_replace_seq.clear();
            io.notebook_ws_folders_latest_seq.clear();
            io.notebook_note_seq.clear();
            io.notebook_folder_seq.clear();
        }
        fn ensure_pending_notebook_clear_applied_with<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            pending_seq: u64,
        ) {
            if io.notebook_clear_seq < pending_seq {
                let _ = db.clear_notebook_cache();
                io.notebook_clear_seq = pending_seq;
                io.notebook_vault_seq.clear();
                io.notebook_ws_notes_replace_seq.clear();
                io.notebook_ws_notes_latest_seq.clear();
                io.notebook_ws_folders_replace_seq.clear();
                io.notebook_ws_folders_latest_seq.clear();
                io.notebook_note_seq.clear();
                io.notebook_folder_seq.clear();
            }
        }
        fn ensure_pending_notebook_clear_applied<S: LocalStore>(io: &mut LocalDbIoState, db: &S) {
            ensure_pending_notebook_clear_applied_with(
                io,
                db,
                PENDING_NOTEBOOK_CLEAR_SEQ.load(Ordering::SeqCst),
            );
        }
        fn record_native_summary_pref_key<S: LocalStore>(io: &mut LocalDbIoState, db: &S, key: &str) {
            if !is_clearable_summary_pref_key(key) {
                return;
            }
            if !io.tracked_summary_pref_keys.insert(key.to_string()) {
                return;
            }
            let mut keys: BTreeSet<String> = db
                .get_preference(SUMMARY_CACHE_KEYS_PREF_KEY)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default()
                .into_iter()
                .filter(|k| is_clearable_summary_pref_key(k))
                .collect();
            keys.extend(io.tracked_summary_pref_keys.iter().cloned());
            if let Ok(encoded) = serde_json::to_string(&keys.into_iter().collect::<Vec<_>>()) {
                let _ = db.set_preference(SUMMARY_CACHE_KEYS_PREF_KEY, &encoded);
            }
        }
        fn ensure_pending_wipe_applied_with<S: LocalStore>(io: &mut LocalDbIoState, db: &S, pending: u64) -> bool {
            if io.last_wiped_gen < pending {
                if db.clear_all().is_err() {
                    return false;
                }
                io.last_wiped_gen = pending;
                io.verified_owner = None;
                io.verified_origin = None;
                io.legacy_outbox_adopted = false;
                clear_io_seq_maps(io);
            }
            true
        }
        fn ensure_pending_wipe_applied<S: LocalStore>(io: &mut LocalDbIoState, db: &S) -> bool {
            ensure_pending_wipe_applied_with(io, db, PENDING_WIPE_GEN.load(Ordering::SeqCst))
        }
        fn ensure_cache_state_ready_for_owner<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            owner: Option<Uuid>,
        ) -> bool {
            let Some(uid) = owner else {
                return matches!(db.get_preference(CACHE_OWNER_PREF_KEY), Ok(None));
            };
            if io.verified_owner == Some(uid) && io.legacy_outbox_adopted { return true; }
            let Ok(raw_stored) = db.get_preference(CACHE_OWNER_PREF_KEY) else { return false };
            let stored = raw_stored.as_deref().and_then(|s| Uuid::parse_str(s.trim()).ok());
            if raw_stored.is_some() && stored != Some(uid) {
                if db.reset_for_owner(CACHE_OWNER_PREF_KEY, &uid.to_string(), LEGACY_OUTBOX_ADOPTED_KEY).is_err() {
                    return false;
                }
                let _ = db.set_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY, "1");
                io.verified_owner = Some(uid);
                io.verified_origin = None;
                io.legacy_outbox_adopted = true;
                clear_io_seq_maps(io);
                return true;
            }
            if raw_stored.is_none() {
                // Fail-closed (M6): if the SQLite DB already contains unowned cached data
                // or came from an unowned legacy Drift migration, wipe it instead of
                // letting the first authenticated account adopt another user's drafts/outbox.
                let Ok(migrated) = db.get_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY) else {
                    return false;
                };
                let has_unowned = db.has_any_user_data().unwrap_or(true)
                    || migrated.as_deref() == Some("1");
                if has_unowned {
                    if db
                        .reset_for_owner(
                            CACHE_OWNER_PREF_KEY,
                            &uid.to_string(),
                            LEGACY_OUTBOX_ADOPTED_KEY,
                        )
                        .is_err()
                    {
                        return false;
                    }
                    let _ = db.set_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY, "1");
                    io.verified_owner = Some(uid);
                    io.verified_origin = None;
                    io.legacy_outbox_adopted = true;
                    clear_io_seq_maps(io);
                    return true;
                }
                if db.set_preference(CACHE_OWNER_PREF_KEY, &uid.to_string()).is_err()
                    || db.set_preference(LEGACY_OUTBOX_ADOPTED_KEY, "1").is_err()
                {
                    return false;
                }
                // On Android upgrades where legacy Flutter secure storage could not be
                // decrypted at cold boot (e.g. EncryptedSharedPreferences), migration is
                // deferred until the first authenticated owner binds so drafts/outbox
                // belonging to `uid` are recovered before closing the migration gate.
                #[cfg(target_os = "android")]
                if !crate::state::is_boot_signed_out() {
                    let cands = oarchat_nshm::legacy_drift_candidate_paths();
                    try_deferred_legacy_drift_migration_for_owner(&cands, db, uid);
                }
                if db.set_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY, "1").is_err() {
                    return false;
                }
            }
            io.verified_owner = Some(uid);
            io.legacy_outbox_adopted = true;
            true
        }
        #[allow(clippy::too_many_arguments)]
        fn prepare_session_io_with<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            sgen: u64,
            owner: Option<Uuid>,
            is_write: bool,
            current_gen: impl Fn() -> u64,
            pending_wipe_gen: impl Fn() -> u64,
            desired_owner: impl Fn() -> (u64, Option<Uuid>),
        ) -> bool {
            if sgen != current_gen() || (is_write && sgen < io.last_gen) {
                return false;
            }
            let pending = pending_wipe_gen();
            if pending > sgen || sgen != current_gen() {
                return false;
            }
            let effective_owner = owner.or_else(|| {
                let (dg, du) = desired_owner();
                (dg == sgen).then_some(du).flatten()
            });
            if !ensure_pending_wipe_applied_with(io, db, pending) {
                return false;
            }
            if sgen != current_gen() || pending_wipe_gen() > sgen || (is_write && sgen < io.last_gen) {
                return false;
            }
            if !ensure_cache_state_ready_for_owner(io, db, effective_owner) {
                return false;
            }
            if sgen != current_gen() || pending_wipe_gen() > sgen {
                return false;
            }
            if is_write {
                io.last_gen = sgen;
            }
            true
        }
        fn ensure_cache_origin_matches<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            origin: Option<&str>,
            effective_owner: Option<Uuid>,
        ) -> bool {
            let normalized = origin
                .map(crate::state::normalize_api_origin)
                .filter(|s| !s.is_empty());
            let Some(origin) = normalized else {
                // If an authenticated owner operates without an origin while the DB is
                // already stamped to a specific API origin, fail closed instead of
                // skipping origin isolation.
                if effective_owner.is_some() {
                    let Ok(raw_stored) = db.get_preference(CACHE_ORIGIN_PREF_KEY) else {
                        return false;
                    };
                    if raw_stored
                        .as_deref()
                        .map(crate::state::normalize_api_origin)
                        .is_some_and(|s| !s.is_empty())
                    {
                        return false;
                    }
                }
                return true;
            };
            if io.verified_origin.as_deref() == Some(origin.as_str()) {
                return true;
            }
            let Ok(raw_stored) = db.get_preference(CACHE_ORIGIN_PREF_KEY) else {
                return false;
            };
            let stored = raw_stored
                .as_deref()
                .map(crate::state::normalize_api_origin)
                .filter(|s| !s.is_empty());
            if let Some(ref existing) = stored
                && existing != &origin
            {
                let reset_ok = match effective_owner.or(io.verified_owner) {
                    Some(uid) => db
                        .reset_for_owner(
                            CACHE_OWNER_PREF_KEY,
                            &uid.to_string(),
                            LEGACY_OUTBOX_ADOPTED_KEY,
                        )
                        .is_ok(),
                    None => db.clear_all().is_ok(),
                };
                if !reset_ok {
                    return false;
                }
                clear_io_seq_maps(io);
            }
            if stored.as_deref() != Some(origin.as_str())
                && db.set_preference(CACHE_ORIGIN_PREF_KEY, &origin).is_err()
            {
                return false;
            }
            io.verified_origin = Some(origin);
            true
        }
        #[allow(clippy::too_many_arguments)]
        fn prepare_session_io_with_origin<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            sgen: u64,
            owner: Option<Uuid>,
            explicit_origin: Option<&str>,
            is_write: bool,
            current_gen: impl Fn() -> u64,
            pending_wipe_gen: impl Fn() -> u64,
            desired_binding: impl Fn() -> DesiredCacheBinding,
        ) -> bool {
            let binding = desired_binding();
            let bound_owner = (binding.sgen == sgen).then_some(binding.owner).flatten();
            let bound_origin = (binding.sgen == sgen)
                .then(|| binding.origin.clone())
                .flatten();
            if owner.is_some() && bound_owner.is_some() && owner != bound_owner {
                return false;
            }
            let explicit_norm = explicit_origin
                .map(crate::state::normalize_api_origin)
                .filter(|s| !s.is_empty());
            if explicit_norm.is_some() && bound_origin.is_some() && explicit_norm != bound_origin {
                return false;
            }
            let effective_origin = explicit_norm.or(bound_origin);
            if !prepare_session_io_with(
                io,
                db,
                sgen,
                owner,
                is_write,
                &current_gen,
                &pending_wipe_gen,
                || (binding.sgen, binding.owner),
            ) {
                return false;
            }
            let effective_owner = owner.or(bound_owner);
            if !ensure_cache_origin_matches(
                io,
                db,
                effective_origin.as_deref(),
                effective_owner,
            ) {
                return false;
            }
            sgen == current_gen() && pending_wipe_gen() <= sgen
        }
        fn prepare_native_session_io(
            io: &mut LocalDbIoState,
            db: &SqliteLocalStore,
            sgen: u64,
            owner: Option<Uuid>,
            explicit_origin: Option<&str>,
            is_write: bool,
        ) -> bool {
            prepare_session_io_with_origin(
                io,
                db,
                sgen,
                owner,
                explicit_origin,
                is_write,
                current_session_generation,
                || PENDING_WIPE_GEN.load(Ordering::SeqCst),
                || lock_unpoisoned(&DESIRED_CACHE_BINDING).clone(),
            )
        }
        fn mark_channel_live(io: &mut LocalDbIoState, channel_id: Uuid, seq: u64) {
            let entry = io.channel_live_seq.entry(channel_id).or_insert(0);
            *entry = (*entry).max(seq);
        }
        fn is_channel_write_superseded(io: &LocalDbIoState, channel_id: Uuid, seq: u64) -> bool {
            io.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
        }
        fn is_channel_currently_purged(io: &LocalDbIoState, channel_id: Uuid) -> bool {
            let p = io.channel_purge_seq.get(&channel_id).copied().unwrap_or(0);
            p > 0 && p > io.channel_live_seq.get(&channel_id).copied().unwrap_or(0)
        }
        fn is_channel_purge_superseded(io: &LocalDbIoState, channel_id: Uuid, seq: u64) -> bool {
            io.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq
                || io.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
        }
        fn apply_native_channel_rejoin(io: &mut LocalDbIoState, channel_id: Uuid, seq: u64) -> bool {
            if is_channel_write_superseded(io, channel_id, seq) {
                return false;
            }
            mark_channel_live(io, channel_id, seq);
            true
        }
        fn apply_native_workspace_channel_sync_with_policy<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            workspace_id: Uuid,
            dtos: Vec<ChannelDto>,
            seq: u64,
            preserve_hidden_direct: bool,
        ) -> bool {
            if io.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return false;
            }
            let mut filtered: Vec<ChannelDto> = dtos
                .into_iter()
                .filter(|d| d.workspace_id == workspace_id && !is_channel_write_superseded(io, d.id, seq))
                .collect();
            let snapshot_ids: HashSet<Uuid> = filtered.iter().map(|d| d.id).collect();
            // Never let an older workspace snapshot purge a channel that already received
            // newer live writes (e.g., joined or drafted after this request was initiated).
            let existing = db.list_channels(workspace_id).unwrap_or_default();
            let existing_ids: HashSet<Uuid> = existing.iter().map(|ch| ch.id).collect();
            for ch in existing {
                if !snapshot_ids.contains(&ch.id) && !is_channel_write_superseded(io, ch.id, seq) {
                    if io.channel_live_seq.get(&ch.id).copied().unwrap_or(0) > seq {
                        filtered.push(ch);
                    } else if preserve_hidden_direct && (ch.kind == "direct" || ch.kind == "dm") {
                        // A direct channel omitted from a live workspace channel sync without an
                        // explicit `channel.revoked` / workspace revocation may simply be hidden
                        // (e.g. from another device or prior to cold start). Remove only the
                        // sidebar listing row while preserving offline history, draft, and outbox.
                        let _ = db.remove_channel_listing(ch.id);
                    }
                }
            }
            let Ok(removed) = db.sync_workspace_channels(workspace_id, &filtered) else {
                return false;
            };
            io.workspace_channels_seq.insert(workspace_id, seq);
            // Passive list refreshes of already-present, unpurged channels must NOT advance
            // `channel_live_seq`; only newly-added or post-purge channels (plus explicit
            // rejoins / live channel writes) advance `channel_live_seq`.
            for id in snapshot_ids {
                let was_purged = io.channel_purge_seq.get(&id).copied().unwrap_or(0);
                let prev_live = io.channel_live_seq.get(&id).copied().unwrap_or(0);
                if !existing_ids.contains(&id) || was_purged > prev_live {
                    mark_channel_live(io, id, seq);
                }
            }
            for cid in removed {
                let entry = io.channel_purge_seq.entry(cid).or_insert(0);
                *entry = (*entry).max(seq);
                let pinned_key = format!("oarchat.pinned.{cid}");
                let _ = db.set_preference(&pinned_key, "");
                io.tracked_summary_pref_keys.remove(&pinned_key);
                purge_channel_from_native_summary_prefs(io, db, cid);
            }
            true
        }
        /// Filters every persisted workspace summary preference (`oarchat.{threads,mentions,
        /// saved,later,files}.<ws>`) in SQLite so a revoked/removed channel cannot leak via
        /// workspace rail snapshots or cached file metadata (F-6c591bc095).
        fn purge_channel_from_native_summary_prefs<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
        ) {
            let mut keys: BTreeSet<String> = io.tracked_summary_pref_keys.clone();
            if let Ok(Some(raw_idx)) = db.get_preference(SUMMARY_CACHE_KEYS_PREF_KEY)
                && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw_idx)
            {
                for k in parsed {
                    if is_clearable_summary_pref_key(&k) {
                        keys.insert(k);
                    }
                }
            }
            for key in keys {
                let Ok(Some(raw)) = db.get_preference(&key) else {
                    continue;
                };
                if raw.trim().is_empty() {
                    continue;
                }
                let updated: Option<String> = if key.starts_with("oarchat.threads.") {
                    serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| d.parent.channel_id != channel_id);
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.mentions.") {
                    serde_json::from_str::<Vec<MentionDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.saved.") {
                    serde_json::from_str::<Vec<SavedItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.later.") {
                    serde_json::from_str::<Vec<LaterItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.files.") {
                    serde_json::from_str::<Vec<FileDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| d.channel_id != Some(channel_id));
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else {
                    None
                };
                if let Some(next_json) = updated {
                    let _ = db.set_preference(&key, &next_json);
                    if next_json.is_empty() {
                        io.tracked_summary_pref_keys.remove(&key);
                    }
                }
            }
        }
        fn collect_native_summary_pref_keys<S: LocalStore>(
            io: &LocalDbIoState,
            db: &S,
            extra_channel_id: Option<Uuid>,
        ) -> BTreeSet<String> {
            let mut keys: BTreeSet<String> = io.tracked_summary_pref_keys.clone();
            if let Ok(Some(raw_idx)) = db.get_preference(SUMMARY_CACHE_KEYS_PREF_KEY)
                && let Ok(parsed) = serde_json::from_str::<Vec<String>>(&raw_idx)
            {
                for k in parsed {
                    if is_clearable_summary_pref_key(&k) {
                        keys.insert(k);
                    }
                }
            }
            for ws_id in io.workspace_channels_seq.keys() {
                for prefix in ["threads", "mentions", "saved", "later", "files"] {
                    keys.insert(format!("oarchat.{prefix}.{ws_id}"));
                }
            }
            for cid in io.channel_live_seq.keys() {
                keys.insert(format!("oarchat.pinned.{cid}"));
            }
            if let Some(cid) = extra_channel_id
                && !cid.is_nil()
            {
                keys.insert(format!("oarchat.pinned.{cid}"));
            }
            keys
        }
        fn scrub_message_from_native_summary_prefs<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            message_id: Uuid,
        ) {
            let keys = collect_native_summary_pref_keys(io, db, None);
            for key in keys {
                let Ok(Some(raw)) = db.get_preference(&key) else {
                    continue;
                };
                if raw.trim().is_empty() {
                    continue;
                }
                let updated: Option<String> = if key.starts_with("oarchat.pinned.") {
                    serde_json::from_str::<Vec<PinnedMessageDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|p| {
                                p.message.id != message_id && p.message.parent_id != Some(message_id)
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.threads.") {
                    serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let mut changed = false;
                            let before = list.len();
                            list.retain(|d| d.parent.id != message_id);
                            if list.len() != before {
                                changed = true;
                            }
                            for d in &mut list {
                                if d.last_reply_id == Some(message_id) {
                                    d.last_reply_id = None;
                                    d.last_reply_text.clear();
                                    d.last_reply_attachment_kind = None;
                                    changed = true;
                                }
                            }
                            changed.then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.mentions.") {
                    serde_json::from_str::<Vec<MentionDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.id != message_id && d.message.parent_id != Some(message_id)
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.saved.") {
                    serde_json::from_str::<Vec<SavedItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.id != message_id && d.message.parent_id != Some(message_id)
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.later.") {
                    serde_json::from_str::<Vec<LaterItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.id != message_id && d.message.parent_id != Some(message_id)
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.files.") {
                    serde_json::from_str::<Vec<FileDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message_id != Some(message_id) && d.parent_id != Some(message_id)
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else {
                    None
                };
                if let Some(next_json) = updated {
                    let _ = db.set_preference(&key, &next_json);
                    if next_json.is_empty() {
                        io.tracked_summary_pref_keys.remove(&key);
                    }
                }
            }
        }
        fn scrub_cleared_channel_from_native_summary_prefs<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
            max_seq: i64,
            cleared_ids: &HashSet<Uuid>,
            any_newer_remaining: bool,
        ) {
            let keys = collect_native_summary_pref_keys(io, db, Some(channel_id));
            let pinned_target = format!("oarchat.pinned.{channel_id}");
            for key in keys {
                if key.starts_with("oarchat.pinned.") && key != pinned_target {
                    continue;
                }
                let Ok(Some(raw)) = db.get_preference(&key) else {
                    continue;
                };
                if raw.trim().is_empty() {
                    continue;
                }
                let updated: Option<String> = if key == pinned_target {
                    serde_json::from_str::<Vec<PinnedMessageDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|p| {
                                p.message.channel_id != channel_id || p.message.seq > max_seq
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.threads.") {
                    serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.parent.channel_id != channel_id || d.parent.seq > max_seq
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.mentions.") {
                    serde_json::from_str::<Vec<MentionDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.channel_id != channel_id || d.message.seq > max_seq
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.saved.") {
                    serde_json::from_str::<Vec<SavedItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.channel_id != channel_id || d.message.seq > max_seq
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.later.") {
                    serde_json::from_str::<Vec<LaterItemDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                d.message.channel_id != channel_id || d.message.seq > max_seq
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else if key.starts_with("oarchat.files.") {
                    serde_json::from_str::<Vec<FileDto>>(&raw)
                        .ok()
                        .and_then(|mut list| {
                            let before = list.len();
                            list.retain(|d| {
                                if d.channel_id != Some(channel_id) {
                                    return true;
                                }
                                if d.message_id.is_some_and(|id| cleared_ids.contains(&id))
                                    || d.parent_id.is_some_and(|id| cleared_ids.contains(&id))
                                {
                                    return false;
                                }
                                any_newer_remaining || d.message_id.is_none()
                            });
                            (list.len() != before).then(|| {
                                if list.is_empty() {
                                    String::new()
                                } else {
                                    serde_json::to_string(&list).unwrap_or_default()
                                }
                            })
                        })
                } else {
                    None
                };
                if let Some(next_json) = updated {
                    let _ = db.set_preference(&key, &next_json);
                    if next_json.is_empty() {
                        io.tracked_summary_pref_keys.remove(&key);
                    }
                }
            }
        }
        fn apply_native_workspace_purge<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            workspace_id: Uuid,
            seq: u64,
        ) -> bool {
            if !apply_native_workspace_channel_sync_with_policy(
                io,
                db,
                workspace_id,
                Vec::new(),
                seq,
                false,
            ) {
                return false;
            }
            for prefix in WORKSPACE_SUMMARY_PREF_PREFIXES {
                let key = format!("oarchat.{prefix}.{workspace_id}");
                let _ = db.set_preference(&key, "");
                io.tracked_summary_pref_keys.remove(&key);
            }
            ensure_pending_notebook_clear_applied(io, db);
            for map in [
                &mut io.notebook_ws_notes_replace_seq,
                &mut io.notebook_ws_notes_latest_seq,
                &mut io.notebook_ws_folders_replace_seq,
                &mut io.notebook_ws_folders_latest_seq,
            ] {
                let e = map.entry(workspace_id).or_insert(0);
                *e = (*e).max(seq);
            }
            let _ = db.purge_workspace_notebook_cache(workspace_id);
            let _ = db.replace_workspace_issues_cache(workspace_id, &[]);
            true
        }

        pub(crate) fn redact_restricted_cards_in_message_dto(dto: &mut MessageDto) -> bool {
            let Some(obj) = dto.body.as_object_mut() else {
                return false;
            };
            let mut changed = false;
            if let Some(mon_val) = obj.get("monitor_card") {
                let already_redacted = mon_val
                    .get("redacted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    && mon_val.get("node_name").is_none()
                    && mon_val.get("title").and_then(|v| v.as_str()) == Some("");
                if !already_redacted
                    && let Ok(redacted) = serde_json::to_value(
                        oarchat_protocol::MonitorCardDto::redacted_placeholder(),
                    )
                {
                    obj.insert("monitor_card".to_string(), redacted);
                    changed = true;
                }
            }
            if let Some(an_val) = obj.get("analytics_card") {
                let already_redacted = an_val
                    .get("redacted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    && an_val.get("site_name").is_none()
                    && an_val.get("title").and_then(|v| v.as_str()) == Some("");
                if !already_redacted
                    && let Ok(redacted) = serde_json::to_value(
                        oarchat_protocol::AnalyticsCardDto::redacted_placeholder(),
                    )
                {
                    obj.insert("analytics_card".to_string(), redacted);
                    changed = true;
                }
            }
            if let Some(iss_val) = obj.get("issue_card")
                && let Ok(card) = serde_json::from_value::<oarchat_protocol::IssueCardDto>(iss_val.clone())
                && card.is_restricted_for_guest()
                && !card.redacted
                && let Ok(redacted) = serde_json::to_value(oarchat_protocol::IssueCardDto::redacted_placeholder())
            {
                obj.insert("issue_card".to_string(), redacted);
                changed = true;
            }
            changed
        }

        pub(crate) fn apply_native_guest_card_scrub<S: LocalStore>(
            db: &S,
            workspace_id: Uuid,
        ) -> usize {
            let mut scrubbed_total = 0usize;
            if let Ok(channels) = db.list_channels(workspace_id) {
                for ch in channels {
                    // Scrub EVERY cached message row for this channel (including thread replies
                    // where `parent_id IS NOT NULL`, with no `10_000` cap).
                    if let Ok(mut msgs) = db.list_all_channel_messages(ch.id) {
                        let mut modified = Vec::new();
                        for msg in &mut msgs {
                            if redact_restricted_cards_in_message_dto(msg) {
                                modified.push(msg.clone());
                            }
                        }
                        if !modified.is_empty() {
                            scrubbed_total += modified.len();
                            let _ = db.upsert_messages(&modified);
                        }
                    }
                    let pinned_key = format!("oarchat.pinned.{}", ch.id);
                    if let Ok(Some(raw)) = db.get_preference(&pinned_key)
                        && !raw.trim().is_empty()
                        && let Ok(mut list) = serde_json::from_str::<Vec<PinnedMessageDto>>(&raw)
                    {
                        let mut chg = 0usize;
                        for p in &mut list {
                            if redact_restricted_cards_in_message_dto(&mut p.message) {
                                chg += 1;
                            }
                        }
                        if chg > 0
                            && let Ok(json) = serde_json::to_string(&list)
                        {
                            scrubbed_total += chg;
                            let _ = db.set_preference(&pinned_key, &json);
                        }
                    }
                }
            }
            let threads_key = format!("oarchat.threads.{workspace_id}");
            if let Ok(Some(raw)) = db.get_preference(&threads_key)
                && !raw.trim().is_empty()
                && let Ok(mut list) = serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw)
            {
                let mut chg = 0usize;
                for d in &mut list {
                    if redact_restricted_cards_in_message_dto(&mut d.parent) {
                        chg += 1;
                    }
                }
                if chg > 0
                    && let Ok(json) = serde_json::to_string(&list)
                {
                    scrubbed_total += chg;
                    let _ = db.set_preference(&threads_key, &json);
                }
            }
            let mentions_key = format!("oarchat.mentions.{workspace_id}");
            if let Ok(Some(raw)) = db.get_preference(&mentions_key)
                && !raw.trim().is_empty()
                && let Ok(mut list) = serde_json::from_str::<Vec<MentionDto>>(&raw)
            {
                let mut chg = 0usize;
                for d in &mut list {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        chg += 1;
                    }
                }
                if chg > 0
                    && let Ok(json) = serde_json::to_string(&list)
                {
                    scrubbed_total += chg;
                    let _ = db.set_preference(&mentions_key, &json);
                }
            }
            let saved_key = format!("oarchat.saved.{workspace_id}");
            if let Ok(Some(raw)) = db.get_preference(&saved_key)
                && !raw.trim().is_empty()
                && let Ok(mut list) = serde_json::from_str::<Vec<SavedItemDto>>(&raw)
            {
                let mut chg = 0usize;
                for d in &mut list {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        chg += 1;
                    }
                }
                if chg > 0
                    && let Ok(json) = serde_json::to_string(&list)
                {
                    scrubbed_total += chg;
                    let _ = db.set_preference(&saved_key, &json);
                }
            }
            let later_key = format!("oarchat.later.{workspace_id}");
            if let Ok(Some(raw)) = db.get_preference(&later_key)
                && !raw.trim().is_empty()
                && let Ok(mut list) = serde_json::from_str::<Vec<LaterItemDto>>(&raw)
            {
                let mut chg = 0usize;
                for d in &mut list {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        chg += 1;
                    }
                }
                if chg > 0
                    && let Ok(json) = serde_json::to_string(&list)
                {
                    scrubbed_total += chg;
                    let _ = db.set_preference(&later_key, &json);
                }
            }
            // Unconditionally purge cached internal/Beacon/Triage issues for this workspace on
            // Guest downgrade (even if existing rows fail to deserialize) so warm-start hydration
            // never replays pre-downgrade Member issue data.
            let _ = db.replace_workspace_issues_cache(workspace_id, &[]);
            scrubbed_total
        }
        #[cfg(test)]
        fn apply_native_workspace_channel_sync<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            workspace_id: Uuid,
            dtos: Vec<ChannelDto>,
            seq: u64,
        ) -> bool {
            apply_native_workspace_channel_sync_with_policy(io, db, workspace_id, dtos, seq, true)
        }
        fn apply_native_channel_purge<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
            seq: u64,
        ) -> bool {
            if is_channel_purge_superseded(io, channel_id, seq) {
                return false;
            }
            io.channel_purge_seq.insert(channel_id, seq);
            let pinned_key = format!("oarchat.pinned.{channel_id}");
            let _ = db.set_preference(&pinned_key, "");
            io.tracked_summary_pref_keys.remove(&pinned_key);
            purge_channel_from_native_summary_prefs(io, db, channel_id);
            db.purge_channel(channel_id).is_ok()
        }
        fn apply_native_channel_hide<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
            seq: u64,
        ) -> bool {
            if io.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq {
                return false;
            }
            db.remove_channel_listing(channel_id).is_ok()
        }
        fn apply_native_messages_upsert<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
            dtos: &[MessageDto],
            seq: u64,
        ) -> bool {
            if is_channel_write_superseded(io, channel_id, seq) {
                return false;
            }
            mark_channel_live(io, channel_id, seq);
            if db.upsert_messages(dtos).is_ok() {
                let _ = db.prune_channel_messages(channel_id, MAX_SQLITE_MESSAGES_PER_CHANNEL);
                return true;
            }
            false
        }
        fn apply_native_draft_write<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            channel_id: Uuid,
            rec: Option<&LocalDraftRecord>,
            seq: u64,
        ) -> bool {
            if is_channel_write_superseded(io, channel_id, seq) {
                return false;
            }
            match rec {
                Some(r) => {
                    mark_channel_live(io, channel_id, seq);
                    if r.owner_user_id.is_none() && io.verified_owner.is_some() {
                        let mut owned = r.clone();
                        owned.owner_user_id = io.verified_owner;
                        db.save_draft(&owned).is_ok()
                    } else {
                        db.save_draft(r).is_ok()
                    }
                }
                None => db.delete_draft(channel_id).is_ok(),
            }
        }
        #[cfg(test)]
        fn clear_native_message_cache_with<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: Option<&S>,
            sgen: u64,
            owner: Option<Uuid>,
            current_gen: impl Fn() -> u64,
            pending_wipe_gen: impl Fn() -> u64,
            desired_owner: impl Fn() -> (u64, Option<Uuid>),
        ) -> Result<(), String> {
            clear_native_message_cache_with_origin(
                io,
                db,
                sgen,
                owner,
                current_gen,
                pending_wipe_gen,
                || {
                    let (dg, du) = desired_owner();
                    DesiredCacheBinding {
                        sgen: dg,
                        owner: du,
                        origin: None,
                    }
                },
            )
        }
        #[allow(clippy::too_many_arguments)]
        fn clear_native_message_cache_with_origin<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: Option<&S>,
            sgen: u64,
            owner: Option<Uuid>,
            current_gen: impl Fn() -> u64,
            pending_wipe_gen: impl Fn() -> u64,
            desired_binding: impl Fn() -> DesiredCacheBinding,
        ) -> Result<(), String> {
            let Some(db) = db else {
                return Err("local cache storage unavailable".to_string());
            };
            if !prepare_session_io_with_origin(
                io,
                db,
                sgen,
                owner,
                None,
                true,
                current_gen,
                pending_wipe_gen,
                desired_binding,
            ) {
                return Err("local cache session state unavailable".to_string());
            }
            db.clear_message_cache().map_err(|e| e.to_string())?;
            let _ = db.clear_issues_cache();
            let _ = db.set_preference(LINK_PREVIEWS_CACHE_PREF_KEY, "");
            let mut summary_keys: BTreeSet<String> = db
                .get_preference(SUMMARY_CACHE_KEYS_PREF_KEY)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Vec<String>>(&raw).ok())
                .unwrap_or_default()
                .into_iter()
                .filter(|k| is_clearable_summary_pref_key(k))
                .collect();
            summary_keys.extend(io.tracked_summary_pref_keys.iter().cloned());
            for ws_id in io.workspace_channels_seq.keys() {
                for prefix in ["threads", "mentions", "saved", "later", "files"] {
                    summary_keys.insert(format!("oarchat.{prefix}.{ws_id}"));
                }
            }
            for cid in io
                .channel_live_seq
                .keys()
                .chain(io.channel_purge_seq.keys())
            {
                summary_keys.insert(format!("oarchat.pinned.{cid}"));
            }
            for key in summary_keys {
                if is_clearable_summary_pref_key(&key) {
                    let _ = db.set_preference(&key, "");
                }
            }
            let _ = db.set_preference(SUMMARY_CACHE_KEYS_PREF_KEY, "");
            io.tracked_summary_pref_keys.clear();
            Ok(())
        }
        fn apply_native_outbox_enqueue<S: LocalStore>(
            io: &mut LocalDbIoState,
            db: &S,
            entry: &OutboxEntry,
            seq: u64,
        ) -> bool {
            if is_channel_write_superseded(io, entry.channel_id, seq) {
                return false;
            }
            mark_channel_live(io, entry.channel_id, seq);
            db.enqueue_outbox(entry).is_ok()
        }
        fn native_store() -> Option<Arc<SqliteLocalStore>> {
            NATIVE_SQLITE.get_or_init(|| {
                #[cfg(test)]
                let dir = std::env::temp_dir().join(format!(
                    "oarchat-nsh-test-cache-{}",
                    std::process::id()
                ));
                #[cfg(not(test))]
                let dir = {
                    oarchat_nshm::migrate_macos_sandbox_data_if_needed();
                    oarchat_nshm::platform_app_data_dir()?
                };
                #[cfg(unix)]
                {
                    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
                    let mut builder = std::fs::DirBuilder::new();
                    builder.recursive(true).mode(0o700);
                    builder.create(&dir).ok()?;
                    // Fail closed if tightening directory permissions fails (M44).
                    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).ok()?;
                }
                #[cfg(not(unix))]
                {
                    std::fs::create_dir_all(&dir).ok()?;
                }
                SqliteLocalStore::open(&dir.join("oarchat_nsh.sqlite")).ok().map(Arc::new)
            }).clone()
        }
        fn spawn_native_write_io(
            sgen: u64,
            owner: Option<Uuid>,
            f: impl FnOnce(&SqliteLocalStore, &mut LocalDbIoState) + Send + 'static,
        ) {
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(move || {
                    let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                    let Some(db) = native_store() else { return };
                    if prepare_native_session_io(&mut io, &db, sgen, owner, None, true) {
                        f(&db, &mut io);
                    }
                }).await;
            });
        }
        fn upsert_native_messages(sgen: u64, seq: u64, channel_id: Uuid, dtos: Vec<MessageDto>) {
            spawn_native_write_io(sgen, None, move |db, io| {
                let _ = apply_native_messages_upsert(io, db, channel_id, &dtos, seq);
            });
        }
        async fn read_native_user<T: Default + Send + 'static>(
            sgen: u64, uid: Option<Uuid>, origin: String,
            f: impl FnOnce(&SqliteLocalStore, MutexGuard<'_, LocalDbIoState>) -> T + Send + 'static,
        ) -> T {
            nsh_core::prelude::blocking(move || {
                let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                let Some(db) = native_store() else { return T::default() };
                let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                if !prepare_native_session_io(&mut io, &db, sgen, uid, origin_opt, false)
                    || (uid.is_none() && !matches!(db.get_preference(CACHE_OWNER_PREF_KEY), Ok(None)))
                {
                    return T::default();
                }
                f(&db, io)
            }).await.unwrap_or_default()
        }
        fn item_to_dto(
            channel_id: Uuid,
            m: ChatMessageItem,
            preserved_body: Option<&serde_json::Value>,
        ) -> MessageDto {
            let atts: Vec<_> = m.attachments.iter().map(|a| {
                let mut obj = json!({ "file_id": a.id, "name": a.name, "mime": a.mime, "size": a.size_bytes, "thumbhash": a.thumbhash });
                if let (Some(w), Some(h), Some(map)) = (a.width, a.height, obj.as_object_mut()) {
                    map.insert("width".into(), json!(w));
                    map.insert("height".into(), json!(h));
                }
                obj
            }).collect();
            let mut body = json!({ "text": m.body, "attachments": atts });
            if let Some(map) = body.as_object_mut() {
                if let Some(q) = &m.reply_to {
                    map.insert("reply_to".into(), json!({ "message_id": q.message_id, "sender_id": q.sender_id, "sender_name": q.sender_name, "text": q.text, "attachment_count": q.attachment_count }));
                }
                if let Some(prev) = preserved_body.and_then(|v| v.as_object()) {
                    for key in [
                        "card",
                        "email_meta",
                        "internal_only",
                        "only_visible_to_user_id",
                        "icon_emoji",
                        "avatar_file_id",
                        "meeting",
                        "notebook_card",
                        "analytics_card",
                        "monitor_card",
                        "issue_card",
                        "blocks",
                    ] {
                        if let Some(val) = prev.get(key) {
                            map.insert(key.to_string(), val.clone());
                        }
                    }
                }
            }
            let reactions = m.reactions.into_iter().map(|r| ReactionDto { emoji: r.emoji, count: r.count as i64, mine: r.mine }).collect();
            MessageDto {
                id: m.id, channel_id, parent_id: m.parent_id, sender_id: m.sender_id.unwrap_or_else(Uuid::nil),
                sender_name: m.sender_name, webhook: m.is_webhook, seq: m.seq, body, client_msg_id: m.id,
                created_at: m.created_at, edited_at: m.edited_at.or_else(|| m.edited.then_some(m.created_at)), reactions,
                mentions: Vec::new(), reply_count: m.reply_count as i64, rank: None, pinned: m.pinned, saved: m.saved,
            }
        }
    }
    web => {
        use crate::state::ChannelItem;
        type WorkspaceChannelDtoUpdates = Vec<(Uuid, Option<Vec<ChannelDto>>)>;
        type WorkspaceCategoryDtoUpdates = Vec<(Uuid, Vec<ChannelCategoryDto>)>;
        type ChannelRemovalCacheUpdates =
            (WorkspaceChannelDtoUpdates, WorkspaceCategoryDtoUpdates);
        pub(crate) fn redact_restricted_cards_in_message_dto(dto: &mut MessageDto) -> bool {
            let Some(obj) = dto.body.as_object_mut() else {
                return false;
            };
            let mut changed = false;
            if let Some(mon_val) = obj.get("monitor_card") {
                let already_redacted = mon_val
                    .get("redacted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    && mon_val.get("node_name").is_none()
                    && mon_val.get("title").and_then(|v| v.as_str()) == Some("");
                if !already_redacted
                    && let Ok(redacted) = serde_json::to_value(
                        oarchat_protocol::MonitorCardDto::redacted_placeholder(),
                    )
                {
                    obj.insert("monitor_card".to_string(), redacted);
                    changed = true;
                }
            }
            if let Some(an_val) = obj.get("analytics_card") {
                let already_redacted = an_val
                    .get("redacted")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false)
                    && an_val.get("site_name").is_none()
                    && an_val.get("title").and_then(|v| v.as_str()) == Some("");
                if !already_redacted
                    && let Ok(redacted) = serde_json::to_value(
                        oarchat_protocol::AnalyticsCardDto::redacted_placeholder(),
                    )
                {
                    obj.insert("analytics_card".to_string(), redacted);
                    changed = true;
                }
            }
            if let Some(iss_val) = obj.get("issue_card")
                && let Ok(card) = serde_json::from_value::<oarchat_protocol::IssueCardDto>(iss_val.clone())
                && card.is_restricted_for_guest()
                && !card.redacted
                && let Ok(redacted) = serde_json::to_value(oarchat_protocol::IssueCardDto::redacted_placeholder())
            {
                obj.insert("issue_card".to_string(), redacted);
                changed = true;
            }
            changed
        }

        #[derive(Default)]
        struct WebSessionCache {
            owner_user_id: Option<Uuid>,
            owner_origin: Option<String>,
            workspace_channels: std::collections::HashMap<Uuid, Vec<ChannelItem>>,
            workspace_channel_dtos: std::collections::HashMap<Uuid, Vec<ChannelDto>>,
            workspace_categories: std::collections::HashMap<Uuid, Vec<ChannelCategoryDto>>,
            workspace_members: std::collections::HashMap<Uuid, Vec<WorkspaceMemberDto>>,
            workspace_threads: std::collections::HashMap<Uuid, Vec<ThreadSummaryDto>>,
            workspace_mentions: std::collections::HashMap<Uuid, Vec<MentionDto>>,
            workspace_saved: std::collections::HashMap<Uuid, Vec<SavedItemDto>>,
            workspace_later: std::collections::HashMap<Uuid, Vec<LaterItemDto>>,
            workspace_files: std::collections::HashMap<Uuid, Vec<FileDto>>,
            workspace_billing: std::collections::HashMap<Uuid, WorkspaceBillingDto>,
            channel_pinned: std::collections::HashMap<Uuid, Vec<PinnedMessageDto>>,
            user_prefs_json: Option<serde_json::Value>,
            channels: std::collections::HashMap<Uuid, Vec<ChatMessageItem>>,
            channel_dtos: std::collections::HashMap<Uuid, Vec<MessageDto>>,
            thread_replies: std::collections::HashMap<Uuid, Vec<ChatMessageItem>>,
            thread_lru: std::collections::VecDeque<Uuid>,
            deleted_message_ids: std::collections::HashSet<Uuid>,
            channel_lru: std::collections::VecDeque<Uuid>,
            outbox: Vec<OutboxEntry>,
            drafts: std::collections::HashMap<Uuid, LocalDraftRecord>,
            link_previews: Vec<PersistedLinkPreviewRecord>,
            workspace_channels_seq: std::collections::HashMap<Uuid, u64>,
            channel_purge_seq: std::collections::HashMap<Uuid, u64>,
            channel_live_seq: std::collections::HashMap<Uuid, u64>,
            notebook_notes: std::collections::HashMap<
                Uuid,
                std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookNoteDto>,
            >,
            notebook_folders: std::collections::HashMap<
                Uuid,
                std::collections::HashMap<Uuid, oarchat_protocol::notebook::NotebookFolderDto>,
            >,
            notebook_notes_loaded: HashSet<Uuid>,
            notebook_folders_loaded: HashSet<Uuid>,
            notebook_deleted_notes: HashSet<Uuid>,
            notebook_deleted_folders: HashSet<Uuid>,
            notebook_notes_replace_gen: std::collections::HashMap<Uuid, u64>,
            notebook_folders_replace_gen: std::collections::HashMap<Uuid, u64>,
            notebook_clear_gen: u64,
            issues_cache: std::collections::HashMap<Uuid, Vec<oarchat_protocol::IssueDto>>,
        }
        impl WebSessionCache {
            fn mark_live(&mut self, channel_id: Uuid, seq: u64) {
                let e = self.channel_live_seq.entry(channel_id).or_insert(0);
                *e = (*e).max(seq);
            }
            fn write_superseded(&self, channel_id: Uuid, seq: u64) -> bool {
                self.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
            }
            fn is_channel_purged(&self, channel_id: Uuid) -> bool {
                let p = self.channel_purge_seq.get(&channel_id).copied().unwrap_or(0);
                p > 0 && p > self.channel_live_seq.get(&channel_id).copied().unwrap_or(0)
            }
            fn insert_channel_messages(&mut self, channel_id: Uuid, items: Vec<ChatMessageItem>, seq: u64) {
                if self.write_superseded(channel_id, seq) { return; }
                self.mark_live(channel_id, seq);
                self.channel_lru.retain(|&id| id != channel_id);
                self.channel_lru.push_back(channel_id);
                let filtered: Vec<ChatMessageItem> = items
                    .into_iter()
                    .filter(|m| {
                        !self.deleted_message_ids.contains(&m.id)
                            && !m.parent_id.is_some_and(|p| self.deleted_message_ids.contains(&p))
                    })
                    .collect();
                self.channels.insert(channel_id, filtered);
                while self.channels.len() > 12 {
                    let Some(oldest) = self.channel_lru.pop_front() else { break };
                    self.channels.remove(&oldest);
                }
            }
            fn upsert_confirmed_message_if_cached(
                &mut self,
                channel_id: Uuid,
                item: ChatMessageItem,
                seq: u64,
            ) {
                if self.write_superseded(channel_id, seq) || item.pending_outbox {
                    return;
                }
                if self.deleted_message_ids.contains(&item.id)
                    || item
                        .parent_id
                        .is_some_and(|p| self.deleted_message_ids.contains(&p))
                {
                    return;
                }
                if let Some(pid) = item.parent_id {
                    if !self.thread_replies.contains_key(&pid) {
                        return;
                    }
                    self.mark_live(channel_id, seq);
                    if let Some(replies) = self.thread_replies.get_mut(&pid) {
                        replies.retain(|m| {
                            m.id != item.id
                                && item
                                    .client_key
                                    .is_none_or(|ck| m.id != ck && m.client_key != Some(ck))
                        });
                        replies.push(item);
                        sort_msgs(replies);
                        if replies.len() > 120 {
                            let drop_n = replies.len() - 120;
                            replies.drain(0..drop_n);
                        }
                    }
                    return;
                }
                if !self.channels.contains_key(&channel_id) {
                    return;
                }
                self.mark_live(channel_id, seq);
                if let Some(list) = self.channels.get_mut(&channel_id) {
                    list.retain(|m| {
                        m.id != item.id
                            && item
                                .client_key
                                .is_none_or(|ck| m.id != ck && m.client_key != Some(ck))
                    });
                    list.push(item);
                    sort_msgs(list);
                    if list.len() > 80 {
                        let drop_n = list.len() - 80;
                        list.drain(0..drop_n);
                    }
                }
            }
            fn insert_thread_replies(&mut self, root_id: Uuid, channel_id: Uuid, items: Vec<ChatMessageItem>, seq: u64) {
                if !channel_id.is_nil() && self.write_superseded(channel_id, seq) {
                    return;
                }
                if !channel_id.is_nil() {
                    self.mark_live(channel_id, seq);
                }
                self.thread_lru.retain(|&id| id != root_id);
                self.thread_lru.push_back(root_id);
                let filtered: Vec<ChatMessageItem> = items
                    .into_iter()
                    .filter(|m| {
                        !m.pending_outbox
                            && !self.deleted_message_ids.contains(&m.id)
                            && !self.deleted_message_ids.contains(&root_id)
                    })
                    .collect();
                self.thread_replies.insert(root_id, filtered);
                while self.thread_replies.len() > 16 {
                    let Some(oldest) = self.thread_lru.pop_front() else { break };
                    self.thread_replies.remove(&oldest);
                }
            }
            #[allow(clippy::type_complexity)]
            fn delete_message(
                &mut self,
                message_id: Uuid,
            ) -> (
                WebChannelPurgeDelta,
                Vec<(Uuid, Option<Vec<PinnedMessageDto>>)>,
                Vec<(Uuid, Option<Vec<ChannelDto>>)>,
                Vec<(Uuid, i64)>,
            ) {
                self.deleted_message_ids.insert(message_id);
                let mut removed_thread_roots: HashSet<Uuid> = HashSet::from([message_id]);
                self.thread_replies.remove(&message_id);
                self.thread_lru.retain(|&id| id != message_id);
                for replies in self.thread_replies.values_mut() {
                    replies.retain(|m| m.id != message_id && m.parent_id != Some(message_id));
                }
                let mut deleted_root_seqs: Vec<(Uuid, i64)> = Vec::new();
                for (&cid, msgs) in self.channels.iter_mut() {
                    for m in msgs.iter() {
                        if m.id == message_id && m.parent_id.is_none() && m.seq > 0 {
                            deleted_root_seqs.push((cid, m.seq));
                        }
                        if m.parent_id == Some(message_id) {
                            self.deleted_message_ids.insert(m.id);
                        }
                    }
                    msgs.retain(|m| m.id != message_id && m.parent_id != Some(message_id));
                }
                for (&cid, dtos) in self.channel_dtos.iter() {
                    for d in dtos {
                        if d.id == message_id && d.parent_id.is_none() && d.seq > 0 {
                            deleted_root_seqs.push((cid, d.seq));
                        }
                        if d.parent_id == Some(message_id) {
                            self.deleted_message_ids.insert(d.id);
                        }
                    }
                }
                let mut updated_pinned = Vec::new();
                let mut empty_pinned = Vec::new();
                for (&cid, list) in self.channel_pinned.iter_mut() {
                    let before = list.len();
                    list.retain(|p| p.message.id != message_id && p.message.parent_id != Some(message_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_pinned.push(cid);
                            updated_pinned.push((cid, None));
                        } else {
                            updated_pinned.push((cid, Some(list.clone())));
                        }
                    }
                }
                for cid in empty_pinned {
                    self.channel_pinned.remove(&cid);
                }
                let mut updated_threads = Vec::new();
                let mut empty_threads = Vec::new();
                for (&ws_id, list) in self.workspace_threads.iter_mut() {
                    let mut changed = false;
                    let before = list.len();
                    list.retain(|d| d.parent.id != message_id);
                    if list.len() != before {
                        changed = true;
                        removed_thread_roots.insert(message_id);
                    }
                    for d in list.iter_mut() {
                        if d.last_reply_id == Some(message_id) {
                            d.last_reply_id = None;
                            d.last_reply_text.clear();
                            d.last_reply_attachment_kind = None;
                            changed = true;
                        }
                    }
                    if changed {
                        if list.is_empty() {
                            empty_threads.push(ws_id);
                            updated_threads.push((ws_id, None));
                        } else {
                            updated_threads.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_threads {
                    self.workspace_threads.remove(&ws_id);
                }
                let mut updated_mentions = Vec::new();
                let mut empty_mentions = Vec::new();
                for (&ws_id, list) in self.workspace_mentions.iter_mut() {
                    let before = list.len();
                    list.retain(|m| m.message.id != message_id && m.message.parent_id != Some(message_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_mentions.push(ws_id);
                            updated_mentions.push((ws_id, None));
                        } else {
                            updated_mentions.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_mentions {
                    self.workspace_mentions.remove(&ws_id);
                }
                let mut updated_saved = Vec::new();
                let mut empty_saved = Vec::new();
                for (&ws_id, list) in self.workspace_saved.iter_mut() {
                    let before = list.len();
                    list.retain(|s| s.message.id != message_id && s.message.parent_id != Some(message_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_saved.push(ws_id);
                            updated_saved.push((ws_id, None));
                        } else {
                            updated_saved.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_saved {
                    self.workspace_saved.remove(&ws_id);
                }
                let mut updated_later = Vec::new();
                let mut empty_later = Vec::new();
                for (&ws_id, list) in self.workspace_later.iter_mut() {
                    let before = list.len();
                    list.retain(|l| l.message.id != message_id && l.message.parent_id != Some(message_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_later.push(ws_id);
                            updated_later.push((ws_id, None));
                        } else {
                            updated_later.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_later {
                    self.workspace_later.remove(&ws_id);
                }
                let mut updated_files = Vec::new();
                let mut empty_files = Vec::new();
                for (&ws_id, list) in self.workspace_files.iter_mut() {
                    let before = list.len();
                    list.retain(|f| f.message_id != Some(message_id) && f.parent_id != Some(message_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_files.push(ws_id);
                            updated_files.push((ws_id, None));
                        } else {
                            updated_files.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_files {
                    self.workspace_files.remove(&ws_id);
                }
                let mut updated_ws_dtos = Vec::new();
                if !deleted_root_seqs.is_empty() {
                    for list in self.workspace_channels.values_mut() {
                        for ch in list.iter_mut() {
                            if deleted_root_seqs.iter().any(|&(cid, seq)| {
                                ch.id == cid
                                    && ch.last_message_preview.as_ref().is_some_and(|p| p.seq == seq)
                            }) {
                                ch.last_message_preview = None;
                            }
                        }
                    }
                    for (&ws_id, list) in self.workspace_channel_dtos.iter_mut() {
                        let mut changed = false;
                        for ch in list.iter_mut() {
                            if deleted_root_seqs.iter().any(|&(cid, seq)| {
                                ch.id == cid
                                    && ch.last_message_preview.as_ref().is_some_and(|p| p.seq == seq)
                            }) {
                                ch.last_message_preview = None;
                                changed = true;
                            }
                        }
                        if changed {
                            updated_ws_dtos.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                (
                    WebChannelPurgeDelta {
                        removed_thread_roots: removed_thread_roots.into_iter().collect(),
                        updated_threads,
                        updated_mentions,
                        updated_saved,
                        updated_later,
                        updated_files,
                    },
                    updated_pinned,
                    updated_ws_dtos,
                    deleted_root_seqs,
                )
            }
            fn upsert_channel_dtos(&mut self, channel_id: Uuid, mut dtos: Vec<MessageDto>, seq: u64) -> Option<Vec<MessageDto>> {
                if self.write_superseded(channel_id, seq) {
                    return None;
                }
                dtos.retain(|d| {
                    d.parent_id.is_none()
                        && !self.deleted_message_ids.contains(&d.id)
                });
                if dtos.is_empty() && !self.channel_dtos.contains_key(&channel_id) {
                    return None;
                }
                let entry = self.channel_dtos.entry(channel_id).or_default();
                let incoming_ids: HashSet<Uuid> = dtos.iter().map(|d| d.id).collect();
                entry.retain(|d| !incoming_ids.contains(&d.id) && !self.deleted_message_ids.contains(&d.id));
                entry.extend(dtos);
                entry.sort_by_key(|d| (d.seq, d.created_at));
                if entry.len() > 80 {
                    let drop_n = entry.len() - 80;
                    entry.drain(0..drop_n);
                }
                Some(entry.clone())
            }
            fn upsert_channel_dto_if_cached(
                &mut self,
                channel_id: Uuid,
                dto: MessageDto,
                seq: u64,
            ) -> Option<Vec<MessageDto>> {
                let superseded = self.write_superseded(channel_id, seq);
                let updated = upsert_channel_dto_if_cached_in_map(
                    &mut self.channel_dtos,
                    &self.deleted_message_ids,
                    superseded,
                    channel_id,
                    dto,
                );
                if updated.is_some() {
                    self.mark_live(channel_id, seq);
                }
                updated
            }
            #[allow(clippy::type_complexity)]
            fn clear_channel_messages_up_to(
                &mut self,
                channel_id: Uuid,
                max_seq: i64,
            ) -> (
                WebChannelPurgeDelta,
                Option<Option<Vec<PinnedMessageDto>>>,
                Vec<(Uuid, Option<Vec<ChannelDto>>)>,
                HashSet<Uuid>,
                bool,
            ) {
                let mut cleared_ids: HashSet<Uuid> = HashSet::new();
                let mut any_newer_remaining = false;
                if let Some(list) = self.channels.get_mut(&channel_id) {
                    for m in list.iter() {
                        if !m.pending_outbox && m.seq <= max_seq {
                            cleared_ids.insert(m.id);
                        } else if !m.pending_outbox && m.seq > max_seq {
                            any_newer_remaining = true;
                        }
                    }
                    list.retain(|m| m.pending_outbox || m.seq > max_seq);
                }
                if let Some(list) = self.channel_dtos.get_mut(&channel_id) {
                    for d in list.iter() {
                        if d.seq <= max_seq {
                            cleared_ids.insert(d.id);
                        } else {
                            any_newer_remaining = true;
                        }
                    }
                    list.retain(|m| m.seq > max_seq);
                }
                let mut removed_thread_roots: HashSet<Uuid> = HashSet::new();
                let mut empty_reply_roots: Vec<Uuid> = Vec::new();
                for (&root_id, replies) in self.thread_replies.iter_mut() {
                    let before = replies.len();
                    for m in replies.iter() {
                        if m.channel_id == channel_id && !m.pending_outbox && m.seq <= max_seq {
                            cleared_ids.insert(m.id);
                        }
                    }
                    replies.retain(|m| m.channel_id != channel_id || m.pending_outbox || m.seq > max_seq);
                    if replies.len() != before && replies.is_empty() {
                        empty_reply_roots.push(root_id);
                        removed_thread_roots.insert(root_id);
                    }
                }
                for root_id in empty_reply_roots {
                    self.thread_replies.remove(&root_id);
                }
                let mut updated_pinned = None;
                let mut remove_pinned = false;
                if let Some(list) = self.channel_pinned.get_mut(&channel_id) {
                    let before = list.len();
                    list.retain(|p| p.message.channel_id != channel_id || p.message.seq > max_seq);
                    if list.len() != before {
                        if list.is_empty() {
                            remove_pinned = true;
                            updated_pinned = Some(None);
                        } else {
                            updated_pinned = Some(Some(list.clone()));
                        }
                    }
                }
                if remove_pinned {
                    self.channel_pinned.remove(&channel_id);
                }
                let mut updated_threads = Vec::new();
                let mut empty_threads = Vec::new();
                for (&ws_id, list) in self.workspace_threads.iter_mut() {
                    let before = list.len();
                    for t in list.iter() {
                        if t.parent.channel_id == channel_id && t.parent.seq <= max_seq {
                            cleared_ids.insert(t.parent.id);
                            removed_thread_roots.insert(t.parent.id);
                        }
                    }
                    list.retain(|t| t.parent.channel_id != channel_id || t.parent.seq > max_seq);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_threads.push(ws_id);
                            updated_threads.push((ws_id, None));
                        } else {
                            updated_threads.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_threads {
                    self.workspace_threads.remove(&ws_id);
                }
                for root_id in &removed_thread_roots {
                    self.thread_replies.remove(root_id);
                }
                self.thread_lru.retain(|id| !removed_thread_roots.contains(id));
                let mut updated_mentions = Vec::new();
                let mut empty_mentions = Vec::new();
                for (&ws_id, list) in self.workspace_mentions.iter_mut() {
                    let before = list.len();
                    list.retain(|m| m.message.channel_id != channel_id || m.message.seq > max_seq);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_mentions.push(ws_id);
                            updated_mentions.push((ws_id, None));
                        } else {
                            updated_mentions.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_mentions {
                    self.workspace_mentions.remove(&ws_id);
                }
                let mut updated_saved = Vec::new();
                let mut empty_saved = Vec::new();
                for (&ws_id, list) in self.workspace_saved.iter_mut() {
                    let before = list.len();
                    list.retain(|s| s.message.channel_id != channel_id || s.message.seq > max_seq);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_saved.push(ws_id);
                            updated_saved.push((ws_id, None));
                        } else {
                            updated_saved.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_saved {
                    self.workspace_saved.remove(&ws_id);
                }
                let mut updated_later = Vec::new();
                let mut empty_later = Vec::new();
                for (&ws_id, list) in self.workspace_later.iter_mut() {
                    let before = list.len();
                    list.retain(|l| l.message.channel_id != channel_id || l.message.seq > max_seq);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_later.push(ws_id);
                            updated_later.push((ws_id, None));
                        } else {
                            updated_later.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_later {
                    self.workspace_later.remove(&ws_id);
                }
                let mut updated_files = Vec::new();
                let mut empty_files = Vec::new();
                for (&ws_id, list) in self.workspace_files.iter_mut() {
                    let before = list.len();
                    list.retain(|f| {
                        if f.channel_id != Some(channel_id) {
                            return true;
                        }
                        if f.message_id.is_some_and(|id| cleared_ids.contains(&id))
                            || f.parent_id.is_some_and(|id| cleared_ids.contains(&id))
                        {
                            return false;
                        }
                        any_newer_remaining || f.message_id.is_none()
                    });
                    if list.len() != before {
                        if list.is_empty() {
                            empty_files.push(ws_id);
                            updated_files.push((ws_id, None));
                        } else {
                            updated_files.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_files {
                    self.workspace_files.remove(&ws_id);
                }
                for list in self.workspace_channels.values_mut() {
                    for ch in list.iter_mut() {
                        if ch.id == channel_id {
                            ch.cleared_before_seq = ch.cleared_before_seq.max(max_seq);
                            if ch.last_seq <= ch.cleared_before_seq {
                                ch.last_message_preview = None;
                                ch.last_message_at = None;
                                ch.unread_count = 0;
                                ch.mention_count = 0;
                            } else if ch
                                .last_message_preview
                                .as_ref()
                                .is_some_and(|p| p.seq <= ch.cleared_before_seq)
                            {
                                ch.last_message_preview = None;
                            }
                        }
                    }
                }
                let mut updated_ws_dtos = Vec::new();
                for (&ws_id, list) in self.workspace_channel_dtos.iter_mut() {
                    let mut changed = false;
                    for ch in list.iter_mut() {
                        if ch.id == channel_id {
                            if max_seq > ch.cleared_before_seq {
                                ch.cleared_before_seq = max_seq;
                                changed = true;
                            }
                            if ch.last_seq <= ch.cleared_before_seq {
                                if ch.last_message_preview.is_some()
                                    || ch.last_message_at.is_some()
                                    || ch.unread_count != 0
                                    || ch.unread_mention_count != 0
                                {
                                    ch.last_message_preview = None;
                                    ch.last_message_at = None;
                                    ch.unread_count = 0;
                                    ch.unread_mention_count = 0;
                                    changed = true;
                                }
                            } else if ch
                                .last_message_preview
                                .as_ref()
                                .is_some_and(|p| p.seq <= ch.cleared_before_seq)
                            {
                                ch.last_message_preview = None;
                                changed = true;
                            }
                        }
                    }
                    if changed {
                        updated_ws_dtos.push((ws_id, Some(list.clone())));
                    }
                }
                (
                    WebChannelPurgeDelta {
                        removed_thread_roots: removed_thread_roots.into_iter().collect(),
                        updated_threads,
                        updated_mentions,
                        updated_saved,
                        updated_later,
                        updated_files,
                    },
                    updated_pinned,
                    updated_ws_dtos,
                    cleared_ids,
                    any_newer_remaining,
                )
            }
            fn purge_channel_entries(&mut self, channel_id: Uuid) -> WebChannelPurgeDelta {
                let mut removed_thread_roots: HashSet<Uuid> = HashSet::new();
                if let Some(msgs) = self.channels.remove(&channel_id) {
                    for m in msgs {
                        removed_thread_roots.insert(m.id);
                    }
                }
                if let Some(dtos) = self.channel_dtos.remove(&channel_id) {
                    for d in dtos {
                        removed_thread_roots.insert(d.id);
                    }
                }
                for (&root_id, replies) in &self.thread_replies {
                    if replies.iter().any(|m| m.channel_id == channel_id) {
                        removed_thread_roots.insert(root_id);
                    }
                }
                let mut updated_threads = Vec::new();
                let mut empty_threads = Vec::new();
                for (&ws_id, list) in self.workspace_threads.iter_mut() {
                    let before = list.len();
                    for t in list.iter() {
                        if t.parent.channel_id == channel_id {
                            removed_thread_roots.insert(t.parent.id);
                        }
                    }
                    list.retain(|t| t.parent.channel_id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_threads.push(ws_id);
                            updated_threads.push((ws_id, None));
                        } else {
                            updated_threads.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_threads {
                    self.workspace_threads.remove(&ws_id);
                }
                for root_id in &removed_thread_roots {
                    self.thread_replies.remove(root_id);
                }
                self.thread_lru.retain(|id| !removed_thread_roots.contains(id));

                let mut updated_mentions = Vec::new();
                let mut empty_mentions = Vec::new();
                for (&ws_id, list) in self.workspace_mentions.iter_mut() {
                    let before = list.len();
                    list.retain(|m| m.message.channel_id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_mentions.push(ws_id);
                            updated_mentions.push((ws_id, None));
                        } else {
                            updated_mentions.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_mentions {
                    self.workspace_mentions.remove(&ws_id);
                }

                let mut updated_saved = Vec::new();
                let mut empty_saved = Vec::new();
                for (&ws_id, list) in self.workspace_saved.iter_mut() {
                    let before = list.len();
                    list.retain(|s| s.message.channel_id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_saved.push(ws_id);
                            updated_saved.push((ws_id, None));
                        } else {
                            updated_saved.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_saved {
                    self.workspace_saved.remove(&ws_id);
                }

                let mut updated_later = Vec::new();
                let mut empty_later = Vec::new();
                for (&ws_id, list) in self.workspace_later.iter_mut() {
                    let before = list.len();
                    list.retain(|l| l.message.channel_id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_later.push(ws_id);
                            updated_later.push((ws_id, None));
                        } else {
                            updated_later.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_later {
                    self.workspace_later.remove(&ws_id);
                }

                let mut updated_files = Vec::new();
                let mut empty_files = Vec::new();
                for (&ws_id, list) in self.workspace_files.iter_mut() {
                    let before = list.len();
                    list.retain(|f| f.channel_id != Some(channel_id));
                    if list.len() != before {
                        if list.is_empty() {
                            empty_files.push(ws_id);
                            updated_files.push((ws_id, None));
                        } else {
                            updated_files.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_files {
                    self.workspace_files.remove(&ws_id);
                }

                self.channel_pinned.remove(&channel_id);
                self.channel_lru.retain(|&id| id != channel_id);
                self.drafts.remove(&channel_id);
                self.outbox.retain(|e| e.channel_id != channel_id);

                WebChannelPurgeDelta {
                    removed_thread_roots: removed_thread_roots.into_iter().collect(),
                    updated_threads,
                    updated_mentions,
                    updated_saved,
                    updated_later,
                    updated_files,
                }
            }
            fn hide_channel(
                &mut self,
                channel_id: Uuid,
                seq: u64,
            ) -> ChannelRemovalCacheUpdates {
                if self.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq {
                    return (Vec::new(), Vec::new());
                }
                self.workspace_channels.retain(|_, list| {
                    list.retain(|ch| ch.id != channel_id);
                    !list.is_empty()
                });
                let mut updated_ws_dtos = Vec::new();
                let mut empty_ws = Vec::new();
                for (&ws_id, list) in self.workspace_channel_dtos.iter_mut() {
                    let before = list.len();
                    list.retain(|ch| ch.id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_ws.push(ws_id);
                            updated_ws_dtos.push((ws_id, None));
                        } else {
                            updated_ws_dtos.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_ws {
                    self.workspace_channel_dtos.remove(&ws_id);
                }
                let mut updated_cats = Vec::new();
                for (&ws_id, cats) in self.workspace_categories.iter_mut() {
                    let mut changed = false;
                    for cat in cats.iter_mut() {
                        let before = cat.channel_ids.len();
                        cat.channel_ids.retain(|id| *id != channel_id);
                        if cat.channel_ids.len() != before {
                            changed = true;
                        }
                    }
                    if changed {
                        updated_cats.push((ws_id, cats.clone()));
                    }
                }
                (updated_ws_dtos, updated_cats)
            }
            fn purge_channel(
                &mut self,
                channel_id: Uuid,
                seq: u64,
            ) -> (ChannelRemovalCacheUpdates, WebChannelPurgeDelta) {
                if self.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq
                    || self.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
                {
                    return ((Vec::new(), Vec::new()), WebChannelPurgeDelta::default());
                }
                self.channel_purge_seq.insert(channel_id, seq);
                let delta = self.purge_channel_entries(channel_id);
                self.workspace_channels.retain(|_, list| {
                    list.retain(|ch| ch.id != channel_id);
                    !list.is_empty()
                });
                let mut updated_ws_dtos = Vec::new();
                let mut empty_ws = Vec::new();
                for (&ws_id, list) in self.workspace_channel_dtos.iter_mut() {
                    let before = list.len();
                    list.retain(|ch| ch.id != channel_id);
                    if list.len() != before {
                        if list.is_empty() {
                            empty_ws.push(ws_id);
                            updated_ws_dtos.push((ws_id, None));
                        } else {
                            updated_ws_dtos.push((ws_id, Some(list.clone())));
                        }
                    }
                }
                for ws_id in empty_ws {
                    self.workspace_channel_dtos.remove(&ws_id);
                }
                let mut updated_cats = Vec::new();
                for (&ws_id, cats) in self.workspace_categories.iter_mut() {
                    let mut changed = false;
                    for cat in cats.iter_mut() {
                        let before = cat.channel_ids.len();
                        cat.channel_ids.retain(|id| *id != channel_id);
                        if cat.channel_ids.len() != before {
                            changed = true;
                        }
                    }
                    if changed {
                        updated_cats.push((ws_id, cats.clone()));
                    }
                }
                ((updated_ws_dtos, updated_cats), delta)
            }
            fn matches_session(&self, uid: Option<Uuid>, origin: Option<&str>) -> bool {
                let user_ok = self.owner_user_id.is_none() || self.owner_user_id == uid;
                let origin_ok = match (self.owner_origin.as_deref(), origin.filter(|s| !s.is_empty())) {
                    (Some(a), Some(b)) => a == b,
                    (Some(_), None) => false,
                    _ => true,
                };
                user_ok && origin_ok
            }
        }
        #[derive(Default)]
        struct WebChannelPurgeDelta {
            removed_thread_roots: Vec<Uuid>,
            updated_threads: Vec<(Uuid, Option<Vec<ThreadSummaryDto>>)>,
            updated_mentions: Vec<(Uuid, Option<Vec<MentionDto>>)>,
            updated_saved: Vec<(Uuid, Option<Vec<SavedItemDto>>)>,
            updated_later: Vec<(Uuid, Option<Vec<LaterItemDto>>)>,
            updated_files: Vec<(Uuid, Option<Vec<FileDto>>)>,
        }
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        struct WebIdbOwner {
            user_id: Uuid,
            origin: String,
        }
        const WEB_IDB_NAME: &str = "oarchat_cache_v1";
        const WEB_IDB_STORE: &str = "kv";
        const WEB_IDB_OWNER_KEY: &str = "owner";

        struct PendingIdbPut {
            sgen: u64,
            enqueued_gen: u64,
            uid: Uuid,
            origin: String,
            serialize: Box<dyn FnOnce() -> Option<String>>,
        }

        thread_local! {
            static WEB_CACHE: std::cell::RefCell<WebSessionCache> = std::cell::RefCell::new(WebSessionCache::default());
            static WEB_OWNER_PAIR: std::cell::RefCell<Option<(Uuid, String)>> = const { std::cell::RefCell::new(None) };
            static WEB_IDB_DB: std::cell::RefCell<Option<web_sys::IdbDatabase>> = const { std::cell::RefCell::new(None) };
            static WEB_IDB_OWNER: std::cell::RefCell<Option<WebIdbOwner>> = const { std::cell::RefCell::new(None) };
            static WEB_IDB_OWNER_GATE: std::cell::RefCell<Option<Vec<std::task::Waker>>> = const { std::cell::RefCell::new(None) };
            static WEB_PENDING_WIPE_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
            static WEB_LAST_WIPED_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
            static WEB_IDB_PENDING_PUTS: std::cell::RefCell<std::collections::HashMap<String, PendingIdbPut>> = std::cell::RefCell::new(std::collections::HashMap::new());
            static WEB_IDB_FLUSH_STATE: std::cell::Cell<(u64, bool)> = const { std::cell::Cell::new((0, false)) };
            static WEB_IDB_MUTATION_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
            static WEB_IDB_CACHE_CLEAR_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
            static WEB_IDB_NOTEBOOK_CLEAR_GEN: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
            static WEB_IDB_DELETED_KEY_GENS: std::cell::RefCell<std::collections::HashMap<String, u64>> = std::cell::RefCell::new(std::collections::HashMap::new());
            static WEB_IDB_FLUSHED_KEY_GENS: std::cell::RefCell<std::collections::HashMap<String, u64>> = std::cell::RefCell::new(std::collections::HashMap::new());
            static WEB_IDB_INFLIGHT_FLUSH_GENS: std::cell::RefCell<std::collections::HashMap<String, u64>> = std::cell::RefCell::new(std::collections::HashMap::new());
        }

        fn next_web_idb_mutation_gen() -> u64 {
            WEB_IDB_MUTATION_GEN.with(|c| {
                let next = c.get().saturating_add(1);
                c.set(next);
                next
            })
        }

        async fn idb_await_request(req: web_sys::IdbRequest) -> Option<wasm_bindgen::JsValue> {
            use std::cell::RefCell;
            use std::future::Future;
            use std::pin::Pin;
            use std::rc::Rc;
            use std::task::{Context, Poll, Waker};
            use wasm_bindgen::closure::Closure;

            type ReqCbs = (Closure<dyn FnMut(web_sys::Event)>, Closure<dyn FnMut(web_sys::Event)>);
            struct State {
                done: Option<Option<wasm_bindgen::JsValue>>,
                waker: Option<Waker>,
                cbs: Option<ReqCbs>,
                req: web_sys::IdbRequest,
            }
            struct ReqFut(Rc<RefCell<State>>);
            impl Future for ReqFut {
                type Output = Option<wasm_bindgen::JsValue>;
                fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                    let mut st = self.0.borrow_mut();
                    if let Some(res) = st.done.take() {
                        st.req.set_onsuccess(None);
                        st.req.set_onerror(None);
                        st.cbs = None;
                        Poll::Ready(res)
                    } else {
                        st.waker = Some(cx.waker().clone());
                        Poll::Pending
                    }
                }
            }
            impl Drop for ReqFut {
                fn drop(&mut self) {
                    let mut st = self.0.borrow_mut();
                    st.req.set_onsuccess(None);
                    st.req.set_onerror(None);
                    st.cbs = None;
                }
            }

            let state = Rc::new(RefCell::new(State {
                done: None,
                waker: None,
                cbs: None,
                req: req.clone(),
            }));
            let st_ok = Rc::clone(&state);
            let req_ok = req.clone();
            let on_ok = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let val = req_ok.result().ok();
                let mut st = st_ok.borrow_mut();
                st.done = Some(val);
                if let Some(w) = st.waker.take() {
                    w.wake();
                }
            });
            let st_err = Rc::clone(&state);
            let on_err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let mut st = st_err.borrow_mut();
                st.done = Some(None);
                if let Some(w) = st.waker.take() {
                    w.wake();
                }
            });
            use wasm_bindgen::JsCast as _;
            req.set_onsuccess(Some(on_ok.as_ref().unchecked_ref()));
            req.set_onerror(Some(on_err.as_ref().unchecked_ref()));
            state.borrow_mut().cbs = Some((on_ok, on_err));
            ReqFut(state).await
        }

        async fn idb_open() -> Option<web_sys::IdbDatabase> {
            use wasm_bindgen::JsCast as _;
            use wasm_bindgen::closure::Closure;
            if let Some(db) = WEB_IDB_DB.with(|cell| cell.borrow().clone()) {
                return Some(db);
            }
            let win = web_sys::window()?;
            let factory = win.indexed_db().ok().flatten()?;
            let open_req = factory.open_with_u32(WEB_IDB_NAME, 1).ok()?;
            let open_upg = open_req.clone();
            let on_upgrade = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                if let Ok(val) = open_upg.result()
                    && let Ok(db) = val.dyn_into::<web_sys::IdbDatabase>()
                    && !db.object_store_names().contains(WEB_IDB_STORE)
                {
                    let _ = db.create_object_store(WEB_IDB_STORE);
                }
            });
            struct OpenUpgradeGuard {
                req: web_sys::IdbOpenDbRequest,
                _cb: Closure<dyn FnMut(web_sys::Event)>,
            }
            impl Drop for OpenUpgradeGuard {
                fn drop(&mut self) {
                    self.req.set_onupgradeneeded(None);
                }
            }
            open_req.set_onupgradeneeded(Some(on_upgrade.as_ref().unchecked_ref()));
            let _upgrade_guard = OpenUpgradeGuard {
                req: open_req.clone(),
                _cb: on_upgrade,
            };
            let req_base: web_sys::IdbRequest = open_req.clone().unchecked_into();
            let res = idb_await_request(req_base).await;
            drop(_upgrade_guard);
            let db: web_sys::IdbDatabase = res?.dyn_into().ok()?;
            WEB_IDB_DB.with(|cell| *cell.borrow_mut() = Some(db.clone()));
            Some(db)
        }

        async fn idb_await_tx(tx: web_sys::IdbTransaction) -> bool {
            use std::cell::RefCell;
            use std::future::Future;
            use std::pin::Pin;
            use std::rc::Rc;
            use std::task::{Context, Poll, Waker};
            use wasm_bindgen::JsCast as _;
            use wasm_bindgen::closure::Closure;

            type TxCbs = (
                Closure<dyn FnMut(web_sys::Event)>,
                Closure<dyn FnMut(web_sys::Event)>,
                Closure<dyn FnMut(web_sys::Event)>,
            );
            struct TxState {
                done: Option<bool>,
                waker: Option<Waker>,
                cbs: Option<TxCbs>,
                tx: web_sys::IdbTransaction,
            }
            struct TxFut(Rc<RefCell<TxState>>);
            impl Future for TxFut {
                type Output = bool;
                fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                    let mut st = self.0.borrow_mut();
                    if let Some(ok) = st.done.take() {
                        st.tx.set_oncomplete(None);
                        st.tx.set_onerror(None);
                        st.tx.set_onabort(None);
                        st.cbs = None;
                        Poll::Ready(ok)
                    } else {
                        st.waker = Some(cx.waker().clone());
                        Poll::Pending
                    }
                }
            }
            impl Drop for TxFut {
                fn drop(&mut self) {
                    let mut st = self.0.borrow_mut();
                    st.tx.set_oncomplete(None);
                    st.tx.set_onerror(None);
                    st.tx.set_onabort(None);
                    st.cbs = None;
                }
            }

            let state = Rc::new(RefCell::new(TxState {
                done: None,
                waker: None,
                cbs: None,
                tx: tx.clone(),
            }));
            let finish = |st_rc: &Rc<RefCell<TxState>>, ok: bool| {
                let mut st = st_rc.borrow_mut();
                if st.done.is_none() {
                    st.done = Some(ok);
                    if let Some(w) = st.waker.take() {
                        w.wake();
                    }
                }
            };
            let st_ok = Rc::clone(&state);
            let on_complete = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                finish(&st_ok, true);
            });
            let st_err = Rc::clone(&state);
            let on_error = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                finish(&st_err, false);
            });
            let st_abort = Rc::clone(&state);
            let on_abort = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                finish(&st_abort, false);
            });
            tx.set_oncomplete(Some(on_complete.as_ref().unchecked_ref()));
            tx.set_onerror(Some(on_error.as_ref().unchecked_ref()));
            tx.set_onabort(Some(on_abort.as_ref().unchecked_ref()));
            state.borrow_mut().cbs = Some((on_complete, on_error, on_abort));
            TxFut(state).await
        }

        fn idb_owner_matches_js(val: &wasm_bindgen::JsValue, expected: &WebIdbOwner) -> bool {
            val.as_string()
                .and_then(|raw| serde_json::from_str::<WebIdbOwner>(&raw).ok())
                .is_some_and(|stored| {
                    stored.user_id == expected.user_id
                        && crate::state::normalize_api_origin(&stored.origin) == expected.origin
                })
        }

        /// Reads a value only if `WEB_IDB_OWNER_KEY` matches the active tab's bound
        /// `(uid, origin)` inside the SAME snapshot-isolated `Readonly` IndexedDB transaction,
        /// preventing cross-tab stale-owner reads (F-ef9e49ee8d).
        async fn idb_get_str_for_owner(uid: Uuid, origin: &str, key: &str) -> Option<String> {
            let norm = crate::state::normalize_api_origin(origin);
            if uid.is_nil() || norm.is_empty() {
                return None;
            }
            let expected = WebIdbOwner {
                user_id: uid,
                origin: norm,
            };
            let db = idb_open().await?;
            let tx = db
                .transaction_with_str_and_mode(WEB_IDB_STORE, web_sys::IdbTransactionMode::Readonly)
                .ok()?;
            let store = tx.object_store(WEB_IDB_STORE).ok()?;
            let owner_req = store
                .get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY))
                .ok()?;
            let val_req = store.get(&wasm_bindgen::JsValue::from_str(key)).ok()?;
            if !idb_await_tx(tx).await {
                return None;
            }
            let owner_val = owner_req.result().ok()?;
            if !idb_owner_matches_js(&owner_val, &expected) {
                WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                return None;
            }
            val_req.result().ok().and_then(|v| v.as_string())
        }

        async fn idb_get_str(key: &str) -> Option<String> {
            let (uid, origin) = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone())?;
            idb_get_str_for_owner(uid, &origin, key).await
        }

        /// RAII guard that detaches JS event handlers from `IdbRequest` handles BEFORE
        /// dropping the backing `Closure` values, keeping async IndexedDB helpers
        /// cancellation-safe if their future is dropped mid-transaction.
        struct IdbRequestCallbacksGuard {
            reqs: Vec<web_sys::IdbRequest>,
            _closures: Vec<wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>>,
        }
        impl IdbRequestCallbacksGuard {
            fn new() -> Self {
                Self {
                    reqs: Vec::new(),
                    _closures: Vec::new(),
                }
            }
            fn attach_success_and_error(
                &mut self,
                req: web_sys::IdbRequest,
                on_ok: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
                on_err: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
            ) {
                use wasm_bindgen::JsCast as _;
                req.set_onsuccess(Some(on_ok.as_ref().unchecked_ref()));
                req.set_onerror(Some(on_err.as_ref().unchecked_ref()));
                self.reqs.push(req);
                self._closures.push(on_ok);
                self._closures.push(on_err);
            }
            fn attach_keys_and_owner_err(
                &mut self,
                keys_req: web_sys::IdbRequest,
                owner_req: web_sys::IdbRequest,
                on_keys_ok: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
                on_err: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::Event)>,
            ) {
                use wasm_bindgen::JsCast as _;
                keys_req.set_onsuccess(Some(on_keys_ok.as_ref().unchecked_ref()));
                keys_req.set_onerror(Some(on_err.as_ref().unchecked_ref()));
                owner_req.set_onerror(Some(on_err.as_ref().unchecked_ref()));
                self.reqs.push(keys_req);
                self.reqs.push(owner_req);
                self._closures.push(on_keys_ok);
                self._closures.push(on_err);
            }
        }
        impl Drop for IdbRequestCallbacksGuard {
            fn drop(&mut self) {
                for req in &self.reqs {
                    req.set_onsuccess(None);
                    req.set_onerror(None);
                }
            }
        }

        /// Atomically verifies persisted `WEB_IDB_OWNER_KEY` inside a single `Readwrite`
        /// IndexedDB transaction before writing `entries`, aborting the transaction if
        /// another tab switched accounts, and verifying `tx.oncomplete` (F-ef9e49ee8d, F-48e62c76cb).
        async fn idb_put_batch_for_owner(
            uid: Uuid,
            origin: &str,
            entries: &[(String, String)],
        ) -> bool {
            use std::cell::Cell;
            use std::rc::Rc;
            use wasm_bindgen::closure::Closure;

            if entries.is_empty() {
                return true;
            }
            let norm = crate::state::normalize_api_origin(origin);
            if uid.is_nil() || norm.is_empty() {
                return false;
            }
            let expected = WebIdbOwner {
                user_id: uid,
                origin: norm,
            };
            let Some(db) = idb_open().await else { return false };
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readwrite,
            ) else {
                return false;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
            let Ok(owner_req) = store.get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY)) else {
                return false;
            };
            let entries_owned: Vec<(String, String)> = entries.to_vec();
            let write_failed = Rc::new(Cell::new(false));
            let wf_cb = Rc::clone(&write_failed);
            let tx_cb = tx.clone();
            let store_cb = store.clone();
            let owner_req_cb = owner_req.clone();
            let on_owner_ok = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let matches = owner_req_cb
                    .result()
                    .ok()
                    .is_some_and(|v| idb_owner_matches_js(&v, &expected));
                if !matches {
                    WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                    wf_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                }
                for (k, v) in &entries_owned {
                    if store_cb
                        .put_with_key(
                            &wasm_bindgen::JsValue::from_str(v),
                            &wasm_bindgen::JsValue::from_str(k),
                        )
                        .is_err()
                    {
                        wf_cb.set(true);
                        let _ = tx_cb.abort();
                        return;
                    }
                }
            });
            let wf_err = Rc::clone(&write_failed);
            let tx_err = tx.clone();
            let on_owner_err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                wf_err.set(true);
                let _ = tx_err.abort();
            });
            let mut cb_guard = IdbRequestCallbacksGuard::new();
            cb_guard.attach_success_and_error(owner_req, on_owner_ok, on_owner_err);
            let committed = idb_await_tx(tx).await;
            drop(cb_guard);
            committed && !write_failed.get()
        }

        /// Atomically verifies persisted `WEB_IDB_OWNER_KEY` inside a single `Readwrite`
        /// transaction before deleting `key`, checking `tx.oncomplete` (F-ef9e49ee8d, F-48e62c76cb).
        async fn idb_delete_for_owner(uid: Uuid, origin: &str, key: &str) -> bool {
            use std::cell::Cell;
            use std::rc::Rc;
            use wasm_bindgen::closure::Closure;

            let norm = crate::state::normalize_api_origin(origin);
            if uid.is_nil() || norm.is_empty() {
                return false;
            }
            let expected = WebIdbOwner {
                user_id: uid,
                origin: norm,
            };
            let Some(db) = idb_open().await else { return false };
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readwrite,
            ) else {
                return false;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
            let Ok(owner_req) = store.get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY)) else {
                return false;
            };
            let key_owned = key.to_string();
            let failed = Rc::new(Cell::new(false));
            let f_cb = Rc::clone(&failed);
            let tx_cb = tx.clone();
            let store_cb = store.clone();
            let owner_req_cb = owner_req.clone();
            let on_owner_ok = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let matches = owner_req_cb
                    .result()
                    .ok()
                    .is_some_and(|v| idb_owner_matches_js(&v, &expected));
                if !matches {
                    WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                }
                if store_cb
                    .delete(&wasm_bindgen::JsValue::from_str(&key_owned))
                    .is_err()
                {
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                }
            });
            let f_err = Rc::clone(&failed);
            let tx_err = tx.clone();
            let on_owner_err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                f_err.set(true);
                let _ = tx_err.abort();
            });
            let mut cb_guard = IdbRequestCallbacksGuard::new();
            cb_guard.attach_success_and_error(owner_req, on_owner_ok, on_owner_err);
            let committed = idb_await_tx(tx).await;
            drop(cb_guard);
            committed && !failed.get()
        }

        async fn idb_clear_all_for_wipe(max_sgen: Option<u64>) -> bool {
            WEB_IDB_PENDING_PUTS.with(|cell| {
                let mut map = cell.borrow_mut();
                match max_sgen {
                    Some(limit) => map.retain(|_, p| p.sgen > limit),
                    None => map.clear(),
                }
            });
            // Preserve `WEB_IDB_DELETED_KEY_GENS` across wipes: `WEB_IDB_MUTATION_GEN` is
            // strictly monotonic across sessions (and the map is bounded at 512 entries), so
            // an old session's wipe never erases a newer session's pending delete generation
            // while older records can never match newer higher `enqueued_gen` writes.
            WEB_IDB_FLUSHED_KEY_GENS.with(|cell| cell.borrow_mut().clear());
            WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
            let Some(db) = idb_open().await else { return false };
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readwrite,
            ) else {
                return false;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
            if store.clear().is_err() {
                let _ = tx.abort();
                return false;
            }
            idb_await_tx(tx).await
        }

        async fn idb_delete_matching_keys(
            sgen: u64,
            pred: impl Fn(&str) -> bool + 'static,
        ) -> bool {
            use std::cell::Cell;
            use std::rc::Rc;
            use wasm_bindgen::closure::Closure;

            let Some((uid, origin)) = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone()) else {
                return false;
            };
            let norm = crate::state::normalize_api_origin(&origin);
            if uid.is_nil() || norm.is_empty() {
                return false;
            }
            let expected = WebIdbOwner {
                user_id: uid,
                origin: norm,
            };
            let Some(db) = idb_open().await else { return false };
            if current_session_generation() != sgen {
                return false;
            }
            // Read keys + verify owner in one Readwrite transaction, then delete matching keys
            // synchronously inside `onsuccess` and await full transaction commit (F-48e62c76cb,
            // F-ef9e49ee8d).
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readwrite,
            ) else {
                return false;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
            let Ok(owner_req) = store.get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY)) else {
                return false;
            };
            let Ok(keys_req) = store.get_all_keys() else { return false };
            let failed = Rc::new(Cell::new(false));
            let f_cb = Rc::clone(&failed);
            let tx_cb = tx.clone();
            let store_cb = store.clone();
            let owner_req_cb = owner_req.clone();
            let keys_req_cb = keys_req.clone();
            let pred_rc: Rc<dyn Fn(&str) -> bool> = Rc::new(pred);
            // Note: IndexedDB guarantees requests queued on the same transaction fire their
            // `onsuccess` handlers in exact FIFO submission order (`owner_req` then `keys_req`).
            let on_keys_ok = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                if current_session_generation() != sgen {
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                }
                let matches = owner_req_cb
                    .result()
                    .ok()
                    .is_some_and(|v| idb_owner_matches_js(&v, &expected));
                if !matches {
                    WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                }
                let Ok(keys_val) = keys_req_cb.result() else {
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                };
                let arr = js_sys::Array::from(&keys_val);
                for item in arr.iter() {
                    if let Some(k) = item.as_string()
                        && k != WEB_IDB_OWNER_KEY
                        && pred_rc(&k)
                        && store_cb
                            .delete(&wasm_bindgen::JsValue::from_str(&k))
                            .is_err()
                    {
                        f_cb.set(true);
                        let _ = tx_cb.abort();
                        return;
                    }
                }
            });
            let f_err = Rc::clone(&failed);
            let tx_err = tx.clone();
            let on_err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                f_err.set(true);
                let _ = tx_err.abort();
            });
            let mut cb_guard = IdbRequestCallbacksGuard::new();
            cb_guard.attach_keys_and_owner_err(keys_req, owner_req, on_keys_ok, on_err);
            let committed = idb_await_tx(tx).await;
            drop(cb_guard);
            committed && !failed.get() && current_session_generation() == sgen
        }

        async fn web_apply_pending_wipe_under_gate() -> bool {
            loop {
                let pending = WEB_PENDING_WIPE_GEN.with(|c| c.get());
                let last = WEB_LAST_WIPED_GEN.with(|c| c.get());
                if last >= pending {
                    return true;
                }
                // Fail closed: do NOT advance `WEB_LAST_WIPED_GEN` if IndexedDB clear/commit
                // fails transiently (F-48e62c76cb).
                if !idb_clear_all_for_wipe(Some(pending)).await {
                    return false;
                }
                crate::live_api_ext::web_media_cache_purge().await;
                WEB_LAST_WIPED_GEN.with(|c| c.set(c.get().max(pending)));
            }
        }

        async fn acquire_idb_owner_gate() -> OwnerGateGuard {
            use std::future::Future;
            use std::pin::Pin;
            use std::task::{Context, Poll};

            struct GateFut;
            impl Future for GateFut {
                type Output = OwnerGateGuard;
                fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
                    WEB_IDB_OWNER_GATE.with(|cell| {
                        let mut slot = cell.borrow_mut();
                        if let Some(wakers) = slot.as_mut() {
                            wakers.push(cx.waker().clone());
                            Poll::Pending
                        } else {
                            *slot = Some(Vec::new());
                            Poll::Ready(OwnerGateGuard)
                        }
                    })
                }
            }
            GateFut.await
        }
        struct OwnerGateGuard;
        impl Drop for OwnerGateGuard {
            fn drop(&mut self) {
                let wakers = WEB_IDB_OWNER_GATE
                    .with(|cell| cell.borrow_mut().take())
                    .unwrap_or_default();
                for w in wakers {
                    w.wake();
                }
            }
        }

        async fn idb_ensure_owner(uid: Uuid, origin: &str, write: bool) -> bool {
            use std::cell::Cell;
            use std::rc::Rc;
            use wasm_bindgen::closure::Closure;

            let norm = crate::state::normalize_api_origin(origin);
            if uid.is_nil() || norm.is_empty() {
                return false;
            }
            let expected = WebIdbOwner {
                user_id: uid,
                origin: norm.clone(),
            };
            // Always verify against IndexedDB (never trust stale thread-local `WEB_IDB_OWNER`
            // across tabs) and fail closed on any wipe or transaction error (F-ef9e49ee8d,
            // F-48e62c76cb).
            let _gate = acquire_idb_owner_gate().await;
            if !web_apply_pending_wipe_under_gate().await {
                return false;
            }
            let current_pair_matches = WEB_OWNER_PAIR.with(|cell| {
                cell.borrow()
                    .as_ref()
                    .is_some_and(|(u, o)| *u == uid && crate::state::normalize_api_origin(o) == norm)
            });
            if write && !current_pair_matches {
                return false;
            }
            let Some(db) = idb_open().await else { return false };
            if !write {
                let Ok(tx) = db.transaction_with_str_and_mode(
                    WEB_IDB_STORE,
                    web_sys::IdbTransactionMode::Readonly,
                ) else {
                    return false;
                };
                let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
                let Ok(req) = store.get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY)) else {
                    return false;
                };
                if !idb_await_tx(tx).await {
                    return false;
                }
                let ok = req
                    .result()
                    .ok()
                    .is_some_and(|v| idb_owner_matches_js(&v, &expected));
                if ok {
                    WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = Some(expected));
                } else {
                    WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                }
                return ok;
            }
            // Write ownership check + atomic clear & claim in a single exclusive Readwrite
            // transaction so concurrent tabs cannot race ownership or observe half-wiped data.
            let Ok(owner_json) = serde_json::to_string(&expected) else {
                return false;
            };
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readwrite,
            ) else {
                return false;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return false };
            let Ok(owner_req) = store.get(&wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY)) else {
                return false;
            };
            let expected_cb = expected.clone();
            let cleared_other_owner = Rc::new(Cell::new(false));
            let failed = Rc::new(Cell::new(false));
            let co_cb = Rc::clone(&cleared_other_owner);
            let f_cb = Rc::clone(&failed);
            let tx_cb = tx.clone();
            let store_cb = store.clone();
            let owner_req_cb = owner_req.clone();
            let on_owner_ok = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                let matches = owner_req_cb
                    .result()
                    .ok()
                    .is_some_and(|v| idb_owner_matches_js(&v, &expected_cb));
                if matches {
                    return;
                }
                let still_matches = WEB_OWNER_PAIR.with(|cell| {
                    cell.borrow().as_ref().is_some_and(|(u, o)| {
                        *u == expected_cb.user_id
                            && crate::state::normalize_api_origin(o) == expected_cb.origin
                    })
                });
                if !still_matches {
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                    return;
                }
                co_cb.set(true);
                if store_cb.clear().is_err()
                    || store_cb
                        .put_with_key(
                            &wasm_bindgen::JsValue::from_str(&owner_json),
                            &wasm_bindgen::JsValue::from_str(WEB_IDB_OWNER_KEY),
                        )
                        .is_err()
                {
                    f_cb.set(true);
                    let _ = tx_cb.abort();
                }
            });
            let f_err = Rc::clone(&failed);
            let tx_err = tx.clone();
            let on_owner_err = Closure::<dyn FnMut(web_sys::Event)>::new(move |_ev: web_sys::Event| {
                f_err.set(true);
                let _ = tx_err.abort();
            });
            let mut cb_guard = IdbRequestCallbacksGuard::new();
            cb_guard.attach_success_and_error(owner_req, on_owner_ok, on_owner_err);
            let committed = idb_await_tx(tx).await;
            drop(cb_guard);
            if !committed || failed.get() {
                WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
                return false;
            }
            if cleared_other_owner.get() {
                let limit = current_session_generation().saturating_sub(1);
                WEB_IDB_PENDING_PUTS.with(|cell| {
                    cell.borrow_mut().retain(|_, p| p.sgen > limit);
                });
                WEB_IDB_FLUSHED_KEY_GENS.with(|cell| cell.borrow_mut().clear());
                crate::live_api_ext::web_media_cache_purge().await;
            }
            WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = Some(expected));
            true
        }

        fn web_idb_spawn_put_json<T: Serialize + 'static>(key: String, val: T) {
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            let Some((uid, origin)) = owner else { return };
            web_idb_spawn_put_json_with_owner(sgen, uid, origin, key, val);
        }

        fn web_idb_spawn_put_json_with_owner<T: Serialize + 'static>(
            sgen: u64,
            uid: Uuid,
            origin: String,
            key: String,
            val: T,
        ) {
            let enqueued_gen = next_web_idb_mutation_gen();
            WEB_IDB_PENDING_PUTS.with(|cell| {
                cell.borrow_mut().insert(
                    key,
                    PendingIdbPut {
                        sgen,
                        enqueued_gen,
                        uid,
                        origin,
                        serialize: Box::new(move || serde_json::to_string(&val).ok()),
                    },
                );
            });
            let should_spawn = WEB_IDB_FLUSH_STATE.with(|c| {
                let (seq, running) = c.get();
                c.set((seq.wrapping_add(1), true));
                !running
            });
            if should_spawn {
                spawn_app(async move {
                    loop {
                        let my_seq = WEB_IDB_FLUSH_STATE.with(|c| c.get().0);
                        nsh_core::prelude::timer(std::time::Duration::from_millis(250)).await;
                        let batch = WEB_IDB_PENDING_PUTS.with(|cell| {
                            let mut map = cell.borrow_mut();
                            if map.is_empty() {
                                Vec::new()
                            } else {
                                map.drain().collect::<Vec<_>>()
                            }
                        });
                        if !batch.is_empty() {
                            struct ClearInflightFlushGuard;
                            impl Drop for ClearInflightFlushGuard {
                                fn drop(&mut self) {
                                    WEB_IDB_INFLIGHT_FLUSH_GENS
                                        .with(|cell| cell.borrow_mut().clear());
                                }
                            }
                            let cur_sgen = current_session_generation();
                            WEB_IDB_INFLIGHT_FLUSH_GENS.with(|cell| {
                                let mut map = cell.borrow_mut();
                                map.clear();
                                for (k, p) in &batch {
                                    if p.sgen == cur_sgen {
                                        map.insert(k.clone(), p.enqueued_gen);
                                    }
                                }
                            });
                            let _inflight_guard = ClearInflightFlushGuard;
                            let mut ready: Vec<(String, u64, String)> = Vec::with_capacity(batch.len());
                            let mut owner_ok: Option<(Uuid, String)> = None;
                            let perf = web_sys::window().and_then(|w| w.performance());
                            let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
                            for (k, pending) in batch {
                                if pending.sgen != cur_sgen || current_session_generation() != cur_sgen {
                                    continue;
                                }
                                let superseded_early = {
                                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                                    WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                                        should_drop_staged_web_idb_write_with_nb(
                                            &k,
                                            pending.enqueued_gen,
                                            clear_gen,
                                            nb_clear_gen,
                                            &del_cell.borrow(),
                                        )
                                    })
                                };
                                if superseded_early {
                                    continue;
                                }
                                let ok = if owner_ok.as_ref().is_some_and(|(u, o)| *u == pending.uid && *o == pending.origin) {
                                    true
                                } else if idb_ensure_owner(pending.uid, &pending.origin, true).await
                                    && current_session_generation() == cur_sgen
                                {
                                    owner_ok = Some((pending.uid, pending.origin));
                                    t0 = perf.as_ref().map_or(0.0, |p| p.now());
                                    true
                                } else {
                                    false
                                };
                                if ok && let Some(json) = (pending.serialize)() {
                                    ready.push((k, pending.enqueued_gen, json));
                                    if let Some(ref p) = perf
                                        && p.now() - t0 >= 3.5
                                    {
                                        nsh_core::prelude::next_frame().await;
                                        if current_session_generation() != cur_sgen {
                                            ready.clear();
                                            break;
                                        }
                                        t0 = p.now();
                                    }
                                }
                            }
                            if !ready.is_empty() && current_session_generation() == cur_sgen {
                                let _gate = acquire_idb_owner_gate().await;
                                if web_apply_pending_wipe_under_gate().await
                                    && current_session_generation() == cur_sgen
                                    && let Some((batch_uid, batch_origin)) = owner_ok.clone()
                                {
                                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                                    let surviving: Vec<(String, u64, String)> =
                                        WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                                            let deleted_gens = del_cell.borrow();
                                            ready
                                                .into_iter()
                                                .filter(|(k, eg, _)| {
                                                    !should_drop_staged_web_idb_write_with_nb(
                                                        k,
                                                        *eg,
                                                        clear_gen,
                                                        nb_clear_gen,
                                                        &deleted_gens,
                                                    )
                                                })
                                                .collect()
                                        });
                                    if !surviving.is_empty() {
                                        let pairs: Vec<(String, String)> = surviving
                                            .iter()
                                            .map(|(k, _, json)| (k.clone(), json.clone()))
                                            .collect();
                                        if idb_put_batch_for_owner(
                                            batch_uid,
                                            &batch_origin,
                                            &pairs,
                                        )
                                        .await
                                        {
                                            WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                                                let mut map = cell.borrow_mut();
                                                for (k, eg, _) in surviving {
                                                    record_web_idb_deleted_key_gen(
                                                        &mut map,
                                                        k,
                                                        eg,
                                                        clear_gen,
                                                    );
                                                }
                                            });
                                        }
                                    }
                                }
                            }
                        }
                        let should_exit = WEB_IDB_FLUSH_STATE.with(|c| {
                            let (cur, _) = c.get();
                            let empty = WEB_IDB_PENDING_PUTS.with(|p| p.borrow().is_empty());
                            if cur == my_seq && empty {
                                c.set((cur, false));
                                true
                            } else {
                                false
                            }
                        });
                        if should_exit {
                            return;
                        }
                    }
                });
            }
        }

        #[cfg(target_arch = "wasm32")]
        pub(crate) async fn web_idb_measure_bytes() -> u64 {
            let Some(db) = idb_open().await else { return 0 };
            let Ok(tx) = db.transaction_with_str_and_mode(
                WEB_IDB_STORE,
                web_sys::IdbTransactionMode::Readonly,
            ) else {
                return 0;
            };
            let Ok(store) = tx.object_store(WEB_IDB_STORE) else { return 0 };
            let Ok(req) = store.get_all() else { return 0 };
            let Some(val) = idb_await_request(req).await else { return 0 };
            let arr = js_sys::Array::from(&val);
            let mut total: u64 = 0;
            for item in arr.iter() {
                if let Some(s) = item.as_string() {
                    total = total.saturating_add(s.len() as u64);
                }
            }
            total
        }

        fn web_idb_spawn_delete(key: String) {
            let del_gen = next_web_idb_mutation_gen();
            let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
            WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                record_web_idb_deleted_key_gen(
                    &mut cell.borrow_mut(),
                    key.clone(),
                    del_gen,
                    clear_gen,
                );
            });
            WEB_IDB_PENDING_PUTS.with(|cell| {
                cell.borrow_mut().remove(&key);
            });
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            spawn_app(async move {
                let _gate = acquire_idb_owner_gate().await;
                if !web_apply_pending_wipe_under_gate().await {
                    return;
                }
                if current_session_generation() != sgen {
                    return;
                }
                let Some((uid, origin)) = owner else { return };
                let superseded_by_flushed_put = WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                    cell.borrow()
                        .get(&key)
                        .copied()
                        .is_some_and(|fg| fg > del_gen)
                });
                if superseded_by_flushed_put {
                    return;
                }
                let _ = idb_delete_for_owner(uid, &origin, &key).await;
            });
        }

        fn web_idb_spawn_put_json_superseding<T: Serialize + 'static>(key: String, val: T) {
            // Record a mutation generation in `WEB_IDB_DELETED_KEY_GENS` BEFORE enqueuing the
            // scrubbed put so any already-drained older in-flight debounced flush for `key` is
            // dropped rather than overwriting IndexedDB with stale pre-purge data.
            let mut_gen = next_web_idb_mutation_gen();
            let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
            WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                record_web_idb_deleted_key_gen(
                    &mut cell.borrow_mut(),
                    key.clone(),
                    mut_gen,
                    clear_gen,
                );
            });
            web_idb_spawn_put_json(key, val);
        }

        fn web_idb_apply_channel_purge_delta(
            channel_id: Uuid,
            seq: u64,
            delta: WebChannelPurgeDelta,
        ) {
            for root_id in delta.removed_thread_roots {
                web_idb_spawn_delete(format!("thread_replies:{root_id}"));
            }
            for (ws_id, opt) in delta.updated_threads {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_threads:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_threads:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_mentions {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_mentions:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_mentions:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_saved {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_saved:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_saved:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_later {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_later:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_later:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_files {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_files:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_files:{ws_id}")),
                }
            }
            // Also scrub any persisted IndexedDB summary/thread_replies records for workspaces
            // not currently loaded in `WEB_CACHE` RAM (e.g. after page reload) (F-6c591bc095).
            let scrub_gen = next_web_idb_mutation_gen();
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            spawn_app(async move {
                let Some((uid, origin)) = owner else { return };
                let still_purged = || {
                    current_session_generation() == sgen
                        && WEB_CACHE.with(|cell| {
                            let c = cell.borrow();
                            c.is_channel_purged(channel_id)
                                && c.channel_live_seq.get(&channel_id).copied().unwrap_or(0) <= seq
                        })
                };
                let key_superseded = |k: &str| {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                    let dropped_by_clear_or_del = WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                        should_drop_staged_web_idb_write_with_nb(
                            k,
                            scrub_gen,
                            clear_gen,
                            nb_clear_gen,
                            &del_cell.borrow(),
                        )
                    });
                    let superseded_by_flushed = WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                        cell.borrow()
                            .get(k)
                            .copied()
                            .is_some_and(|fg| fg > scrub_gen)
                    });
                    let superseded_by_pending = WEB_IDB_PENDING_PUTS.with(|cell| {
                        cell.borrow()
                            .get(k)
                            .is_some_and(|p| p.enqueued_gen > scrub_gen)
                    });
                    dropped_by_clear_or_del || superseded_by_flushed || superseded_by_pending
                };
                let _gate = acquire_idb_owner_gate().await;
                if !web_apply_pending_wipe_under_gate().await || !still_purged() {
                    return;
                }
                let Some(db) = idb_open().await else { return };
                let Ok(read_tx) = db.transaction_with_str_and_mode(
                    WEB_IDB_STORE,
                    web_sys::IdbTransactionMode::Readonly,
                ) else {
                    return;
                };
                let Ok(store) = read_tx.object_store(WEB_IDB_STORE) else { return };
                let Ok(keys_req) = store.get_all_keys() else { return };
                let Some(keys_val) = idb_await_request(keys_req).await else { return };
                if !still_purged() {
                    return;
                }
                let arr = js_sys::Array::from(&keys_val);
                let mut target_keys: Vec<String> = Vec::new();
                for item in arr.iter() {
                    if let Some(k) = item.as_string()
                        && (k.starts_with("ws_threads:")
                            || k.starts_with("ws_mentions:")
                            || k.starts_with("ws_saved:")
                            || k.starts_with("ws_later:")
                            || k.starts_with("ws_files:")
                            || k.starts_with("thread_replies:"))
                    {
                        target_keys.push(k);
                    }
                }
                let mut puts: Vec<(String, String)> = Vec::new();
                let mut deletes: Vec<String> = Vec::new();
                for k in target_keys {
                    if !still_purged() {
                        return;
                    }
                    if key_superseded(&k) {
                        continue;
                    }
                    let Some(raw) = idb_get_str_for_owner(uid, &origin, &k).await else {
                        continue;
                    };
                    if !still_purged() {
                        return;
                    }
                    if key_superseded(&k) {
                        continue;
                    }
                    if k.starts_with("thread_replies:") {
                        if let Ok(list) = serde_json::from_str::<Vec<MessageDto>>(&raw)
                            && list.iter().any(|m| m.channel_id == channel_id)
                        {
                            deletes.push(k);
                        }
                    } else if k.starts_with("ws_threads:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.parent.channel_id != channel_id);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_mentions:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<MentionDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_saved:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<SavedItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_later:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<LaterItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_files:")
                        && let Ok(mut list) = serde_json::from_str::<Vec<FileDto>>(&raw)
                    {
                        let before = list.len();
                        list.retain(|d| d.channel_id != Some(channel_id));
                        if list.len() != before {
                            if list.is_empty() {
                                deletes.push(k);
                            } else if let Ok(json) = serde_json::to_string(&list) {
                                puts.push((k, json));
                            }
                        }
                    }
                }
                if !still_purged() {
                    return;
                }
                let puts: Vec<(String, String)> = puts
                    .into_iter()
                    .filter(|(k, _)| !key_superseded(k))
                    .collect();
                if !puts.is_empty() {
                    let _ = idb_put_batch_for_owner(uid, &origin, &puts).await;
                }
                for dk in deletes {
                    if !still_purged() {
                        return;
                    }
                    if key_superseded(&dk) {
                        continue;
                    }
                    let _ = idb_delete_for_owner(uid, &origin, &dk).await;
                }
            });
        }

        fn web_idb_apply_summary_delta(
            delta: WebChannelPurgeDelta,
            updated_pinned: Vec<(Uuid, Option<Vec<PinnedMessageDto>>)>,
            updated_ws_dtos: Vec<(Uuid, Option<Vec<ChannelDto>>)>,
        ) {
            for root_id in delta.removed_thread_roots {
                web_idb_spawn_delete(format!("thread_replies:{root_id}"));
            }
            for (cid, opt) in updated_pinned {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ch_pinned:{cid}"), v),
                    None => web_idb_spawn_delete(format!("ch_pinned:{cid}")),
                }
            }
            for (ws_id, opt) in updated_ws_dtos {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_channels:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_channels:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_threads {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_threads:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_threads:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_mentions {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_mentions:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_mentions:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_saved {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_saved:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_saved:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_later {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_later:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_later:{ws_id}")),
                }
            }
            for (ws_id, opt) in delta.updated_files {
                match opt {
                    Some(v) => web_idb_spawn_put_json_superseding(format!("ws_files:{ws_id}"), v),
                    None => web_idb_spawn_delete(format!("ws_files:{ws_id}")),
                }
            }
        }

        fn web_idb_spawn_scrub_deleted_message(
            message_id: Uuid,
            deleted_root_seqs: Vec<(Uuid, i64)>,
        ) {
            let scrub_gen = next_web_idb_mutation_gen();
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            spawn_app(async move {
                let Some((uid, origin)) = owner else { return };
                let key_superseded = |k: &str| {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                    let dropped = WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                        should_drop_staged_web_idb_write_with_nb(
                            k,
                            scrub_gen,
                            clear_gen,
                            nb_clear_gen,
                            &del_cell.borrow(),
                        )
                    });
                    let flushed = WEB_IDB_FLUSHED_KEY_GENS
                        .with(|cell| cell.borrow().get(k).copied().is_some_and(|fg| fg > scrub_gen));
                    let pending = WEB_IDB_PENDING_PUTS
                        .with(|cell| cell.borrow().get(k).is_some_and(|p| p.enqueued_gen > scrub_gen));
                    dropped || flushed || pending
                };
                let _gate = acquire_idb_owner_gate().await;
                if !web_apply_pending_wipe_under_gate().await || current_session_generation() != sgen {
                    return;
                }
                let Some(db) = idb_open().await else { return };
                let Ok(read_tx) = db.transaction_with_str_and_mode(
                    WEB_IDB_STORE,
                    web_sys::IdbTransactionMode::Readonly,
                ) else {
                    return;
                };
                let Ok(store) = read_tx.object_store(WEB_IDB_STORE) else { return };
                let Ok(keys_req) = store.get_all_keys() else { return };
                let Some(keys_val) = idb_await_request(keys_req).await else { return };
                let arr = js_sys::Array::from(&keys_val);
                let mut target_keys: Vec<String> = Vec::new();
                for item in arr.iter() {
                    if let Some(k) = item.as_string()
                        && (k.starts_with("ch_pinned:")
                            || k.starts_with("ws_threads:")
                            || k.starts_with("ws_mentions:")
                            || k.starts_with("ws_saved:")
                            || k.starts_with("ws_later:")
                            || k.starts_with("ws_files:")
                            || k.starts_with("thread_replies:")
                            || (!deleted_root_seqs.is_empty() && k.starts_with("ws_channels:")))
                    {
                        target_keys.push(k);
                    }
                }
                let mut puts: Vec<(String, String)> = Vec::new();
                let mut deletes: Vec<String> = Vec::new();
                for k in target_keys {
                    if current_session_generation() != sgen || key_superseded(&k) {
                        continue;
                    }
                    let Some(raw) = idb_get_str_for_owner(uid, &origin, &k).await else {
                        continue;
                    };
                    if current_session_generation() != sgen || key_superseded(&k) {
                        continue;
                    }
                    if k.starts_with("thread_replies:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<MessageDto>>(&raw) {
                            let before = list.len();
                            list.retain(|m| m.id != message_id && m.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ch_pinned:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<PinnedMessageDto>>(&raw) {
                            let before = list.len();
                            list.retain(|p| p.message.id != message_id && p.message.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_threads:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw) {
                            let mut changed = false;
                            let before = list.len();
                            list.retain(|d| d.parent.id != message_id);
                            if list.len() != before {
                                changed = true;
                            }
                            for d in &mut list {
                                if d.last_reply_id == Some(message_id) {
                                    d.last_reply_id = None;
                                    d.last_reply_text.clear();
                                    d.last_reply_attachment_kind = None;
                                    changed = true;
                                }
                            }
                            if changed {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_mentions:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<MentionDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.id != message_id && d.message.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_saved:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<SavedItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.id != message_id && d.message.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_later:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<LaterItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.id != message_id && d.message.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_files:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<FileDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message_id != Some(message_id) && d.parent_id != Some(message_id));
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_channels:")
                        && let Ok(mut list) = serde_json::from_str::<Vec<ChannelDto>>(&raw)
                    {
                        let mut changed = false;
                        for ch in &mut list {
                            if deleted_root_seqs.iter().any(|&(cid, seq)| {
                                ch.id == cid
                                    && ch.last_message_preview.as_ref().is_some_and(|p| p.seq == seq)
                            }) {
                                ch.last_message_preview = None;
                                changed = true;
                            }
                        }
                        if changed && let Ok(json) = serde_json::to_string(&list) {
                            puts.push((k, json));
                        }
                    }
                }
                if current_session_generation() != sgen {
                    return;
                }
                let puts: Vec<(String, String)> = puts
                    .into_iter()
                    .filter(|(k, _)| !key_superseded(k))
                    .collect();
                if !puts.is_empty() {
                    let _ = idb_put_batch_for_owner(uid, &origin, &puts).await;
                }
                for dk in deletes {
                    if current_session_generation() != sgen || key_superseded(&dk) {
                        continue;
                    }
                    let _ = idb_delete_for_owner(uid, &origin, &dk).await;
                }
            });
        }

        fn web_idb_spawn_scrub_cleared_channel(
            channel_id: Uuid,
            max_seq: i64,
            cleared_ids: HashSet<Uuid>,
            any_newer_remaining: bool,
        ) {
            let scrub_gen = next_web_idb_mutation_gen();
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            spawn_app(async move {
                let Some((uid, origin)) = owner else { return };
                let key_superseded = |k: &str| {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                    let dropped = WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                        should_drop_staged_web_idb_write_with_nb(
                            k,
                            scrub_gen,
                            clear_gen,
                            nb_clear_gen,
                            &del_cell.borrow(),
                        )
                    });
                    let flushed = WEB_IDB_FLUSHED_KEY_GENS
                        .with(|cell| cell.borrow().get(k).copied().is_some_and(|fg| fg > scrub_gen));
                    let pending = WEB_IDB_PENDING_PUTS
                        .with(|cell| cell.borrow().get(k).is_some_and(|p| p.enqueued_gen > scrub_gen));
                    dropped || flushed || pending
                };
                let _gate = acquire_idb_owner_gate().await;
                if !web_apply_pending_wipe_under_gate().await || current_session_generation() != sgen {
                    return;
                }
                let Some(db) = idb_open().await else { return };
                let Ok(read_tx) = db.transaction_with_str_and_mode(
                    WEB_IDB_STORE,
                    web_sys::IdbTransactionMode::Readonly,
                ) else {
                    return;
                };
                let Ok(store) = read_tx.object_store(WEB_IDB_STORE) else { return };
                let Ok(keys_req) = store.get_all_keys() else { return };
                let Some(keys_val) = idb_await_request(keys_req).await else { return };
                let arr = js_sys::Array::from(&keys_val);
                let pinned_target = format!("ch_pinned:{channel_id}");
                let mut target_keys: Vec<String> = Vec::new();
                for item in arr.iter() {
                    if let Some(k) = item.as_string()
                        && (k == pinned_target
                            || k.starts_with("ws_threads:")
                            || k.starts_with("ws_mentions:")
                            || k.starts_with("ws_saved:")
                            || k.starts_with("ws_later:")
                            || k.starts_with("ws_files:")
                            || k.starts_with("ws_channels:")
                            || k.starts_with("thread_replies:"))
                    {
                        target_keys.push(k);
                    }
                }
                let mut puts: Vec<(String, String)> = Vec::new();
                let mut deletes: Vec<String> = Vec::new();
                for k in target_keys {
                    if current_session_generation() != sgen || key_superseded(&k) {
                        continue;
                    }
                    let Some(raw) = idb_get_str_for_owner(uid, &origin, &k).await else {
                        continue;
                    };
                    if current_session_generation() != sgen || key_superseded(&k) {
                        continue;
                    }
                    if k.starts_with("thread_replies:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<MessageDto>>(&raw) {
                            let before = list.len();
                            list.retain(|m| m.channel_id != channel_id || m.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k == pinned_target {
                        if let Ok(mut list) = serde_json::from_str::<Vec<PinnedMessageDto>>(&raw) {
                            let before = list.len();
                            list.retain(|p| p.message.channel_id != channel_id || p.message.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_threads:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<ThreadSummaryDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.parent.channel_id != channel_id || d.parent.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_mentions:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<MentionDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id || d.message.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_saved:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<SavedItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id || d.message.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_later:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<LaterItemDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| d.message.channel_id != channel_id || d.message.seq > max_seq);
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_files:") {
                        if let Ok(mut list) = serde_json::from_str::<Vec<FileDto>>(&raw) {
                            let before = list.len();
                            list.retain(|d| {
                                if d.channel_id != Some(channel_id) {
                                    return true;
                                }
                                if d.message_id.is_some_and(|id| cleared_ids.contains(&id))
                                    || d.parent_id.is_some_and(|id| cleared_ids.contains(&id))
                                {
                                    return false;
                                }
                                any_newer_remaining || d.message_id.is_none()
                            });
                            if list.len() != before {
                                if list.is_empty() {
                                    deletes.push(k);
                                } else if let Ok(json) = serde_json::to_string(&list) {
                                    puts.push((k, json));
                                }
                            }
                        }
                    } else if k.starts_with("ws_channels:")
                        && let Ok(mut list) = serde_json::from_str::<Vec<ChannelDto>>(&raw)
                    {
                        let mut changed = false;
                        for ch in &mut list {
                            if ch.id == channel_id {
                                if max_seq > ch.cleared_before_seq {
                                    ch.cleared_before_seq = max_seq;
                                    changed = true;
                                }
                                if ch.last_seq <= ch.cleared_before_seq {
                                    if ch.last_message_preview.is_some()
                                        || ch.last_message_at.is_some()
                                        || ch.unread_count != 0
                                        || ch.unread_mention_count != 0
                                    {
                                        ch.last_message_preview = None;
                                        ch.last_message_at = None;
                                        ch.unread_count = 0;
                                        ch.unread_mention_count = 0;
                                        changed = true;
                                    }
                                } else if ch
                                    .last_message_preview
                                    .as_ref()
                                    .is_some_and(|p| p.seq <= ch.cleared_before_seq)
                                {
                                    ch.last_message_preview = None;
                                    changed = true;
                                }
                            }
                        }
                        if changed && let Ok(json) = serde_json::to_string(&list) {
                            puts.push((k, json));
                        }
                    }
                }
                if current_session_generation() != sgen {
                    return;
                }
                let puts: Vec<(String, String)> = puts
                    .into_iter()
                    .filter(|(k, _)| !key_superseded(k))
                    .collect();
                if !puts.is_empty() {
                    let _ = idb_put_batch_for_owner(uid, &origin, &puts).await;
                }
                for dk in deletes {
                    if current_session_generation() != sgen || key_superseded(&dk) {
                        continue;
                    }
                    let _ = idb_delete_for_owner(uid, &origin, &dk).await;
                }
            });
        }

        fn redact_raw_idb_json_for_guest(
            k: &str,
            raw: &str,
            known_ch_ids: &HashSet<Uuid>,
            ws_keys: [&str; 4],
        ) -> (bool, Option<String>) {
            let [ws_threads_key, ws_mentions_key, ws_saved_key, ws_later_key] = ws_keys;
            if k.starts_with("ch_msgs:") {
                if let Ok(mut list) = serde_json::from_str::<Vec<MessageDto>>(raw) {
                    let mut changed = false;
                    for m in &mut list {
                        if redact_restricted_cards_in_message_dto(m) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            if k.starts_with("thread_replies:") {
                if let Ok(mut list) = serde_json::from_str::<Vec<MessageDto>>(raw) {
                    let mut belongs_to_ws = false;
                    let mut changed = false;
                    for m in &mut list {
                        if known_ch_ids.contains(&m.channel_id) {
                            belongs_to_ws = true;
                            if redact_restricted_cards_in_message_dto(m) {
                                changed = true;
                            }
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (belongs_to_ws, out);
                }
                return (false, None);
            }
            if k.starts_with("ch_pinned:") {
                if let Ok(mut list) = serde_json::from_str::<Vec<PinnedMessageDto>>(raw) {
                    let mut changed = false;
                    for p in &mut list {
                        if redact_restricted_cards_in_message_dto(&mut p.message) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            if k == ws_threads_key {
                if let Ok(mut list) = serde_json::from_str::<Vec<ThreadSummaryDto>>(raw) {
                    let mut changed = false;
                    for d in &mut list {
                        if redact_restricted_cards_in_message_dto(&mut d.parent) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            if k == ws_mentions_key {
                if let Ok(mut list) = serde_json::from_str::<Vec<MentionDto>>(raw) {
                    let mut changed = false;
                    for d in &mut list {
                        if redact_restricted_cards_in_message_dto(&mut d.message) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            if k == ws_saved_key {
                if let Ok(mut list) = serde_json::from_str::<Vec<SavedItemDto>>(raw) {
                    let mut changed = false;
                    for d in &mut list {
                        if redact_restricted_cards_in_message_dto(&mut d.message) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            if k == ws_later_key {
                if let Ok(mut list) = serde_json::from_str::<Vec<LaterItemDto>>(raw) {
                    let mut changed = false;
                    for d in &mut list {
                        if redact_restricted_cards_in_message_dto(&mut d.message) {
                            changed = true;
                        }
                    }
                    let out = if changed {
                        serde_json::to_string(&list).ok()
                    } else {
                        None
                    };
                    return (true, out);
                }
                return (true, None);
            }
            (false, None)
        }

        fn web_idb_scrub_guest_restricted_cards(
            workspace_id: Uuid,
            mut known_ch_ids: HashSet<Uuid>,
            drop_gen: u64,
            scrub_gen: u64,
        ) {
            let sgen = current_session_generation();
            let owner = WEB_OWNER_PAIR.with(|cell| cell.borrow().clone());
            spawn_app(async move {
                let Some((uid, origin)) = owner else { return };
                let still_valid = || current_session_generation() == sgen;
                let key_superseded = |k: &str| {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    let nb_clear_gen = WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.get());
                    let dropped_by_clear_or_del = WEB_IDB_DELETED_KEY_GENS.with(|del_cell| {
                        should_drop_staged_web_idb_write_with_nb(
                            k,
                            scrub_gen,
                            clear_gen,
                            nb_clear_gen,
                            &del_cell.borrow(),
                        )
                    });
                    let superseded_by_flushed = WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                        cell.borrow()
                            .get(k)
                            .copied()
                            .is_some_and(|fg| fg > scrub_gen)
                    });
                    let superseded_by_pending = WEB_IDB_PENDING_PUTS.with(|cell| {
                        cell.borrow()
                            .get(k)
                            .is_some_and(|p| p.enqueued_gen > scrub_gen)
                    });
                    dropped_by_clear_or_del || superseded_by_flushed || superseded_by_pending
                };
                let _gate = acquire_idb_owner_gate().await;
                if !web_apply_pending_wipe_under_gate().await || !still_valid() {
                    return;
                }
                // Merge channel IDs from any staged `ws_channels:<ws>` pending put and persisted
                // IndexedDB `ws_channels:<ws>` so channels not loaded in RAM yet are also scrubbed.
                let ws_channels_key = format!("ws_channels:{workspace_id}");
                let pending_ws_ch = WEB_IDB_PENDING_PUTS.with(|cell| {
                    let mut map = cell.borrow_mut();
                    if map
                        .get(&ws_channels_key)
                        .is_some_and(|p| p.sgen == sgen)
                    {
                        map.remove(&ws_channels_key)
                    } else {
                        None
                    }
                });
                if let Some(pending) = pending_ws_ch
                    && let Some(raw_chs) = (pending.serialize)()
                {
                    if let Ok(dtos) = serde_json::from_str::<Vec<ChannelDto>>(&raw_chs) {
                        for d in dtos {
                            known_ch_ids.insert(d.id);
                        }
                    }
                    WEB_IDB_PENDING_PUTS.with(|cell| {
                        cell.borrow_mut().insert(
                            ws_channels_key.clone(),
                            PendingIdbPut {
                                sgen: pending.sgen,
                                enqueued_gen: pending.enqueued_gen,
                                uid: pending.uid,
                                origin: pending.origin,
                                serialize: Box::new(move || Some(raw_chs)),
                            },
                        );
                    });
                }
                if let Some(raw_chs) =
                    idb_get_str_for_owner(uid, &origin, &ws_channels_key).await
                    && let Ok(dtos) = serde_json::from_str::<Vec<ChannelDto>>(&raw_chs)
                {
                    for d in dtos {
                        known_ch_ids.insert(d.id);
                    }
                }
                if !still_valid() {
                    return;
                }
                let ws_threads_key = format!("ws_threads:{workspace_id}");
                let ws_mentions_key = format!("ws_mentions:{workspace_id}");
                let ws_saved_key = format!("ws_saved:{workspace_id}");
                let ws_later_key = format!("ws_later:{workspace_id}");
                let ws_keys = [
                    ws_threads_key.as_str(),
                    ws_mentions_key.as_str(),
                    ws_saved_key.as_str(),
                    ws_later_key.as_str(),
                ];
                let is_target_key = |k: &str| {
                    let is_ws_summary = k == ws_threads_key
                        || k == ws_mentions_key
                        || k == ws_saved_key
                        || k == ws_later_key;
                    let is_ch_msgs = k
                        .strip_prefix("ch_msgs:")
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .is_some_and(|cid| known_ch_ids.contains(&cid));
                    let is_ch_pinned = k
                        .strip_prefix("ch_pinned:")
                        .and_then(|s| Uuid::parse_str(s).ok())
                        .is_some_and(|cid| known_ch_ids.contains(&cid));
                    let is_thread_replies = k.starts_with("thread_replies:");
                    is_ws_summary || is_ch_msgs || is_ch_pinned || is_thread_replies
                };
                // Record `drop_gen` for any already-drained pre-downgrade in-flight debounced
                // flush targeting this workspace (or `thread_replies:*`) so it is dropped before
                // committing unredacted payloads after we release `_gate`.
                let inflight_targets: Vec<String> = WEB_IDB_INFLIGHT_FLUSH_GENS.with(|cell| {
                    cell.borrow()
                        .iter()
                        .filter(|(k, eg)| **eg <= drop_gen && is_target_key(k))
                        .map(|(k, _)| k.clone())
                        .collect()
                });
                if !inflight_targets.is_empty() {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                        let mut map = cell.borrow_mut();
                        for k in inflight_targets {
                            record_web_idb_deleted_key_gen(&mut map, k, drop_gen, clear_gen);
                        }
                    });
                }
                // Drain pre-downgrade staged `WEB_IDB_PENDING_PUTS` matching target keys (including
                // `thread_replies:*` not stored as `MessageDto` in RAM), redact any restricted
                // cards for this workspace, and write them directly under `scrub_gen` so the 250ms
                // debounce timer cannot flush unredacted payloads afterward.
                let pending_candidates: Vec<(String, PendingIdbPut)> =
                    WEB_IDB_PENDING_PUTS.with(|cell| {
                        let mut map = cell.borrow_mut();
                        let keys: Vec<String> = map
                            .iter()
                            .filter(|(k, p)| {
                                p.sgen == sgen && p.enqueued_gen <= drop_gen && is_target_key(k)
                            })
                            .map(|(k, _)| k.clone())
                            .collect();
                        let mut out = Vec::with_capacity(keys.len());
                        for k in keys {
                            if let Some(p) = map.remove(&k) {
                                out.push((k, p));
                            }
                        }
                        out
                    });
                let mut pending_redacted_puts: std::collections::HashMap<String, String> =
                    std::collections::HashMap::new();
                for (k, pending) in pending_candidates {
                    let Some(raw) = (pending.serialize)() else {
                        continue;
                    };
                    let (belongs_to_ws, redacted_opt) =
                        redact_raw_idb_json_for_guest(&k, &raw, &known_ch_ids, ws_keys);
                    if !belongs_to_ws {
                        WEB_IDB_PENDING_PUTS.with(|cell| {
                            cell.borrow_mut().insert(
                                k,
                                PendingIdbPut {
                                    sgen: pending.sgen,
                                    enqueued_gen: pending.enqueued_gen,
                                    uid: pending.uid,
                                    origin: pending.origin,
                                    serialize: Box::new(move || Some(raw)),
                                },
                            );
                        });
                        continue;
                    }
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                        record_web_idb_deleted_key_gen(
                            &mut cell.borrow_mut(),
                            k.clone(),
                            drop_gen,
                            clear_gen,
                        );
                    });
                    if !key_superseded(&k) {
                        pending_redacted_puts.insert(k, redacted_opt.unwrap_or(raw));
                    }
                }
                let Some(db) = idb_open().await else { return };
                let Ok(read_tx) = db.transaction_with_str_and_mode(
                    WEB_IDB_STORE,
                    web_sys::IdbTransactionMode::Readonly,
                ) else {
                    return;
                };
                let Ok(store) = read_tx.object_store(WEB_IDB_STORE) else { return };
                let Ok(keys_req) = store.get_all_keys() else { return };
                let Some(keys_val) = idb_await_request(keys_req).await else { return };
                if !still_valid() {
                    return;
                }
                let arr = js_sys::Array::from(&keys_val);
                let mut target_keys: Vec<String> = Vec::new();
                for item in arr.iter() {
                    if let Some(k) = item.as_string()
                        && !pending_redacted_puts.contains_key(&k)
                        && is_target_key(&k)
                    {
                        target_keys.push(k);
                    }
                }
                let mut puts: Vec<(String, String)> = Vec::new();
                for k in target_keys {
                    if !still_valid() {
                        return;
                    }
                    if key_superseded(&k) {
                        continue;
                    }
                    let Some(raw) = idb_get_str_for_owner(uid, &origin, &k).await else {
                        continue;
                    };
                    if !still_valid() || key_superseded(&k) {
                        continue;
                    }
                    let (belongs_to_ws, redacted_opt) =
                        redact_raw_idb_json_for_guest(&k, &raw, &known_ch_ids, ws_keys);
                    if belongs_to_ws {
                        let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                        WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                            record_web_idb_deleted_key_gen(
                                &mut cell.borrow_mut(),
                                k.clone(),
                                drop_gen,
                                clear_gen,
                            );
                        });
                        if let Some(json) = redacted_opt {
                            puts.push((k, json));
                        }
                    }
                }
                if !still_valid() {
                    return;
                }
                puts.extend(pending_redacted_puts);
                let puts: Vec<(String, String)> = puts
                    .into_iter()
                    .filter(|(k, _)| !key_superseded(k))
                    .collect();
                if !puts.is_empty() && idb_put_batch_for_owner(uid, &origin, &puts).await {
                    let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.get());
                    WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                        let mut map = cell.borrow_mut();
                        for (k, _) in puts {
                            record_web_idb_deleted_key_gen(&mut map, k, scrub_gen, clear_gen);
                        }
                    });
                }
            });
        }
    }
}

macro_rules! cache_write {
    (owner: $owner:expr, native |$db:ident, $io:ident| $nb:block, web |$c:ident| $wb:block) => {{
        let sgen = current_session_generation();
        dual_target! {
            native => { spawn_native_write_io(sgen, $owner, move |$db, $io| $nb); },
            web => { if sgen == current_session_generation() { WEB_CACHE.with(|cell| { let mut $c = cell.borrow_mut(); $wb }); } }
        }
    }};
    (owner: $owner:expr, native |$db:ident| $nb:block, web |$c:ident| $wb:block) => {{
        cache_write!(owner: $owner, native |$db, _io| $nb, web |$c| $wb);
    }};
}
macro_rules! cache_read {
    (store: $store:expr, uid: $uid:expr, native |$db:ident, $g:ident| $nb:block, web |$c:ident| $wb:block, then |$res:ident| $tb:block) => {{
        let (sgen, uid, origin) = (
            current_session_generation(),
            $uid,
            crate::state::normalize_api_origin(&$store.api_base_url.get_untracked()),
        );
        dual_target! {
            native => {
                let expected_origin = origin.clone();
                spawn_app(async move {
                    let $res = read_native_user(sgen, uid, origin, move |$db, $g| $nb).await;
                    if sgen == current_session_generation()
                        && crate::state::normalize_api_origin(&$store.api_base_url.get_untracked()) == expected_origin
                    $tb
                });
            },
            web => {
                if sgen == current_session_generation() {
                    let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                    let $res = WEB_CACHE.with(|cell| {
                        let $c = cell.borrow();
                        if $c.matches_session(uid, origin_opt) $wb else { Default::default() }
                    });
                    $tb
                }
            }
        }
    }};
}

pub fn bootstrap_local_cache_and_migrate() {
    dual_target! {
        native => {
            spawn_app(async {
                let _ = nsh_core::prelude::blocking(|| {
                    let Some(s) = native_store() else { return };
                    if LEGACY_DRIFT_MIGRATION_STARTED.swap(true, Ordering::AcqRel)
                        || db_pref(&*s, oarchat_core::LEGACY_MIGRATION_PREF_KEY).as_deref() == Some("1")
                    {
                        return;
                    }
                    let cands = oarchat_nshm::legacy_drift_candidate_paths();
                    if cands.iter().any(|p| p.exists()) {
                        let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                        if !ensure_pending_wipe_applied(&mut io, &*s) {
                            return;
                        }
                        // Run legacy Drift migration ONLY before any owner has ever been bound (M6).
                        // If an owner is already bound OR no verified credential owner exists at startup
                        // (e.g. previous user signed out), mark migration closed so a future account can
                        // never claim unowned legacy drafts/outbox on a subsequent launch.
                        if db_pref(&*s, CACHE_OWNER_PREF_KEY).is_some()
                            || s.has_any_user_data().unwrap_or(true)
                        {
                            let _ = s.set_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY, "1");
                            return;
                        }
                        let signed_out = crate::state::is_boot_signed_out();
                        let (store_persistent, cred_res) = {
                            let _cred_guard = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                            if signed_out {
                                (true, Ok(None))
                            } else {
                                let cs = oarchat_nshm::global_credential_store();
                                (cs.is_persistent(), cs.load())
                            }
                        };
                        let uid = match cred_res {
                            Ok(Some(c)) => match c.user_id {
                                Some(u) => u,
                                None => return,
                            },
                            Ok(None) if signed_out => {
                                let _ =
                                    s.set_preference(oarchat_core::LEGACY_MIGRATION_PREF_KEY, "1");
                                return;
                            }
                            Ok(None) if store_persistent => {
                                // On Android upgrades from legacy Flutter, the legacy secure
                                // storage may be unreadable if EncryptedSharedPreferences was
                                // used; defer migration until the first post-upgrade login
                                // binds `CACHE_OWNER_PREF_KEY` instead of discarding drafts/outbox.
                                #[cfg(not(target_os = "android"))]
                                {
                                    let _ = s.set_preference(
                                        oarchat_core::LEGACY_MIGRATION_PREF_KEY,
                                        "1",
                                    );
                                }
                                return;
                            }
                            Ok(None) | Err(_) => {
                                // Never permanently close legacy Drift migration when the OS
                                // credential store is non-persistent or temporarily unreadable,
                                // so offline outbox messages and drafts from legacy Flutter
                                // upgrades are preserved until credentials can be loaded.
                                return;
                            }
                        };
                        if oarchat_core::legacy_migration::migrate_legacy_drift_from_candidates_with_user(&cands, &*s, Some(uid)).is_ok() {
                            let _ = s.set_preference(CACHE_OWNER_PREF_KEY, &uid.to_string());
                            let _ = s.set_preference(LEGACY_OUTBOX_ADOPTED_KEY, "1");
                            io.verified_owner = Some(uid);
                            io.legacy_outbox_adopted = true;
                        }
                    }
                }).await;
            });
        },
        web => {
            nsh_core::storage::Storage::remove_item("oarchat.session.v1");
            nsh_core::storage::Storage::remove_item("oarchat.outbox.v1");
        }
    }
}
pub fn bind_cache_owner(user_id: Uuid) {
    bind_cache_owner_for_origin(user_id, "");
}
pub fn bind_cache_owner_for_origin(user_id: Uuid, api_base_url: &str) {
    let origin = crate::state::normalize_api_origin(api_base_url);
    let origin_opt = (!origin.is_empty()).then_some(origin);
    dual_target! {
        native => {
            let sgen = current_session_generation();
            let effective_origin = {
                let mut binding = lock_unpoisoned(&DESIRED_CACHE_BINDING);
                let preserved = (binding.sgen == sgen && binding.owner == Some(user_id))
                    .then(|| binding.origin.clone())
                    .flatten();
                let next_origin = origin_opt.or(preserved);
                *binding = DesiredCacheBinding {
                    sgen,
                    owner: Some(user_id),
                    origin: next_origin.clone(),
                };
                next_origin
            };
            if let Some(ref orig) = effective_origin {
                crate::live_api_ext::sync_media_cache_owner_async(user_id, orig.clone());
            }
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(move || {
                    let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                    if let Some(db) = native_store() {
                        let _ = prepare_native_session_io(
                            &mut io,
                            &db,
                            sgen,
                            Some(user_id),
                            effective_origin.as_deref(),
                            true,
                        );
                    }
                }).await;
            });
        },
        web => {
            let mut effective_origin = origin_opt.clone();
            WEB_CACHE.with(|cell| {
                let mut c = cell.borrow_mut();
                let user_mismatch = c.owner_user_id.is_some() && c.owner_user_id != Some(user_id);
                let origin_mismatch = origin_opt.is_some()
                    && c.owner_origin.is_some()
                    && c.owner_origin != origin_opt;
                if user_mismatch || origin_mismatch {
                    *c = WebSessionCache::default();
                }
                c.owner_user_id = Some(user_id);
                if origin_opt.is_some() {
                    c.owner_origin = origin_opt;
                }
                if effective_origin.is_none() {
                    effective_origin = c.owner_origin.clone();
                }
            });
            if let Some(orig) = effective_origin {
                WEB_OWNER_PAIR.with(|cell| *cell.borrow_mut() = Some((user_id, orig.clone())));
                let sgen = current_session_generation();
                spawn_app(async move {
                    if current_session_generation() == sgen {
                        let _ = idb_ensure_owner(user_id, &orig, true).await;
                    }
                });
            }
        }
    }
}
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn desired_cache_binding_for_test() -> (u64, Option<Uuid>, Option<String>) {
    let b = lock_unpoisoned(&DESIRED_CACHE_BINDING).clone();
    (b.sgen, b.owner, b.origin)
}
pub async fn clear_message_cache_async() -> Result<(), String> {
    let sgen = current_session_generation();
    dual_target! {
        native => {
            nsh_core::prelude::blocking(move || {
                let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                let db = native_store();
                clear_native_message_cache_with_origin(
                    &mut io,
                    db.as_deref(),
                    sgen,
                    None,
                    current_session_generation,
                    || PENDING_WIPE_GEN.load(Ordering::SeqCst),
                    || lock_unpoisoned(&DESIRED_CACHE_BINDING).clone(),
                )
            })
            .await
            .map_err(|e| format!("cache clear task failed: {e:?}"))?
        },
        web => {
            let _gate = acquire_idb_owner_gate().await;
            if !web_apply_pending_wipe_under_gate().await {
                return Err("local cache wipe failed".to_string());
            }
            if current_session_generation() != sgen {
                return Err("local cache session state unavailable".to_string());
            }
            let clear_gen = next_web_idb_mutation_gen();
            WEB_IDB_CACHE_CLEAR_GEN.with(|c| c.set(c.get().max(clear_gen)));
            WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                cell.borrow_mut()
                    .retain(|k, g| !(is_web_message_cache_idb_key(k) && *g <= clear_gen));
            });
            WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                cell.borrow_mut()
                    .retain(|k, g| !(is_web_message_cache_idb_key(k) && *g <= clear_gen));
            });
            WEB_CACHE.with(|cell| {
                let mut c = cell.borrow_mut();
                c.channels.clear();
                c.channel_dtos.clear();
                c.channel_lru.clear();
                c.thread_replies.clear();
                c.thread_lru.clear();
                c.channel_pinned.clear();
                c.workspace_files.clear();
                c.workspace_threads.clear();
                c.workspace_mentions.clear();
                c.workspace_saved.clear();
                c.workspace_later.clear();
                c.link_previews.clear();
                c.issues_cache.clear();
            });
            WEB_IDB_PENDING_PUTS.with(|cell| {
                cell.borrow_mut().retain(|k, p| {
                    !(is_web_message_cache_idb_key(k) && p.enqueued_gen <= clear_gen)
                });
            });
            if !idb_delete_matching_keys(sgen, is_web_message_cache_idb_key).await {
                return Err("local cache session state unavailable".to_string());
            }
            Ok(())
        }
    }
}
pub fn clear_all_local_data() {
    let sgen = current_session_generation();
    dual_target! {
        native => {
            *lock_unpoisoned(&DESIRED_CACHE_BINDING) = DesiredCacheBinding {
                sgen,
                owner: None,
                origin: None,
            };
            PENDING_WIPE_GEN.fetch_max(sgen, Ordering::SeqCst);
            spawn_app(async move {
                let _ = nsh_core::prelude::blocking(move || {
                    let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                    if let Some(db) = native_store() { let _ = ensure_pending_wipe_applied(&mut io, &*db); }
                    io.last_gen = io.last_gen.max(sgen);
                }).await;
            });
        },
        web => {
            WEB_PENDING_WIPE_GEN.with(|c| c.set(c.get().max(sgen)));
            WEB_CACHE.with(|cell| *cell.borrow_mut() = WebSessionCache::default());
            WEB_IDB_PENDING_PUTS.with(|cell| cell.borrow_mut().clear());
            WEB_IDB_DELETED_KEY_GENS.with(|cell| cell.borrow_mut().clear());
            WEB_IDB_FLUSHED_KEY_GENS.with(|cell| cell.borrow_mut().clear());
            WEB_OWNER_PAIR.with(|cell| *cell.borrow_mut() = None);
            WEB_IDB_OWNER.with(|cell| *cell.borrow_mut() = None);
            nsh_core::storage::Storage::remove_item("oarchat.session.v1");
            nsh_core::storage::Storage::remove_item("oarchat.outbox.v1");
            spawn_app(async move {
                let _gate = acquire_idb_owner_gate().await;
                let _ = web_apply_pending_wipe_under_gate().await;
            });
        }
    }
}
fn cache_workspace_channels_with_policy_at(
    workspace_id: Uuid,
    dtos: Vec<ChannelDto>,
    seq: u64,
    preserve_hidden_direct: bool,
) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            let _ = apply_native_workspace_channel_sync_with_policy(
                io,
                db,
                workspace_id,
                dtos,
                seq,
                preserve_hidden_direct,
            );
        },
        web |c| {
            if c.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            let me_id = c.owner_user_id;
            let mut next: Vec<ChannelItem> = dtos
                .iter()
                .filter(|d| d.workspace_id == workspace_id && !c.write_superseded(d.id, seq))
                .map(|d| channel_from_dto(d, me_id))
                .collect();
            let snapshot_ids: HashSet<Uuid> = next.iter().map(|ch| ch.id).collect();
            let existing_ids: HashSet<Uuid> = c
                .workspace_channels
                .get(&workspace_id)
                .map(|prev| prev.iter().map(|ch| ch.id).collect())
                .unwrap_or_default();
            let mut preserved_ids: HashSet<Uuid> = HashSet::new();
            if let Some(prev) = c.workspace_channels.get(&workspace_id) {
                let mut removed = Vec::new();
                for ch in prev {
                    if !snapshot_ids.contains(&ch.id) {
                        if !c.write_superseded(ch.id, seq)
                            && c.channel_live_seq.get(&ch.id).copied().unwrap_or(0) > seq
                        {
                            preserved_ids.insert(ch.id);
                            next.push(ch.clone());
                        } else if preserve_hidden_direct && ch.kind == "dm" {
                            // Keep cached messages/draft/outbox for hidden DMs omitted from sync.
                        } else {
                            removed.push(ch.id);
                        }
                    }
                }
                for cid in removed {
                    let delta = c.purge_channel_entries(cid);
                    let e = c.channel_purge_seq.entry(cid).or_insert(0);
                    *e = (*e).max(seq);
                    web_idb_spawn_delete(format!("ch_msgs:{cid}"));
                    web_idb_spawn_delete(format!("ch_pinned:{cid}"));
                    web_idb_spawn_delete(format!("draft:{cid}"));
                    web_idb_apply_channel_purge_delta(cid, seq, delta);
                }
            }
            c.workspace_channels_seq.insert(workspace_id, seq);
            for id in snapshot_ids {
                let was_purged = c.channel_purge_seq.get(&id).copied().unwrap_or(0);
                let prev_live = c.channel_live_seq.get(&id).copied().unwrap_or(0);
                if !existing_ids.contains(&id) || was_purged > prev_live {
                    c.mark_live(id, seq);
                }
            }
            if next.is_empty() {
                c.workspace_channels.remove(&workspace_id);
                c.workspace_channel_dtos.remove(&workspace_id);
                web_idb_spawn_delete(format!("ws_channels:{workspace_id}"));
            } else {
                c.workspace_channels.insert(workspace_id, next);
                let mut live_dtos: Vec<ChannelDto> = dtos
                    .into_iter()
                    .filter(|d| d.workspace_id == workspace_id && !c.write_superseded(d.id, seq))
                    .collect();
                if !preserved_ids.is_empty()
                    && let Some(prev_dtos) = c.workspace_channel_dtos.get(&workspace_id)
                {
                    for d in prev_dtos {
                        if preserved_ids.contains(&d.id) && !live_dtos.iter().any(|x| x.id == d.id) {
                            live_dtos.push(d.clone());
                        }
                    }
                }
                c.workspace_channel_dtos.insert(workspace_id, live_dtos.clone());
                web_idb_spawn_put_json(format!("ws_channels:{workspace_id}"), live_dtos);
            }
        }
    }
}
pub fn cache_workspace_channels_at(workspace_id: Uuid, dtos: Vec<ChannelDto>, seq: u64) {
    cache_workspace_channels_with_policy_at(workspace_id, dtos, seq, true);
}
/// Advances a channel's cached `last_read_seq` and adjusts cached `unread_count` /
/// `unread_mention_count` off-thread in SQLite/IDB so relaunching or switching
/// workspaces never flashes stale unread counts after a confirmed `/read`.
pub fn update_cached_channel_read_seq(
    workspace_id: Uuid,
    channel_id: Uuid,
    confirmed_read_seq: i64,
) {
    if workspace_id.is_nil() || channel_id.is_nil() || confirmed_read_seq <= 0 {
        return;
    }
    let apply_dto = move |d: &mut ChannelDto| -> bool {
        if d.id != channel_id {
            return false;
        }
        let nr = d.last_read_seq.max(confirmed_read_seq);
        let next_unread = if nr >= d.last_seq {
            0
        } else {
            d.unread_count.min((d.last_seq - nr).max(0))
        };
        let next_mentions = if nr >= d.last_seq {
            0
        } else {
            d.unread_mention_count.min((d.last_seq - nr).max(0))
        };
        if d.last_read_seq == nr
            && d.unread_count == next_unread
            && d.unread_mention_count == next_mentions
        {
            return false;
        }
        d.last_read_seq = nr;
        d.unread_count = next_unread;
        d.unread_mention_count = next_mentions;
        true
    };
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            if is_channel_write_superseded(io, channel_id, seq) {
                return;
            }
            if let Ok(chs) = db.list_channels(workspace_id)
                && let Some(mut dto) = chs.into_iter().find(|c| c.id == channel_id)
                && apply_dto(&mut dto)
            {
                let _ = db.upsert_channels(&[dto]);
            }
        },
        web |c| {
            if c.write_superseded(channel_id, seq) {
                return;
            }
            if let Some(items) = c.workspace_channels.get_mut(&workspace_id) {
                for ch in items.iter_mut() {
                    if ch.id == channel_id {
                        let nr = ch.last_read_seq.max(confirmed_read_seq);
                        ch.last_read_seq = nr;
                        if nr >= ch.last_seq {
                            ch.unread_count = 0;
                            ch.mention_count = 0;
                        } else {
                            let cap = (ch.last_seq - nr).max(0) as u32;
                            ch.unread_count = ch.unread_count.min(cap);
                            ch.mention_count = ch.mention_count.min(cap);
                        }
                    }
                }
            }
            if let Some(dtos) = c.workspace_channel_dtos.get_mut(&workspace_id) {
                let mut changed = false;
                for d in dtos.iter_mut() {
                    if apply_dto(d) {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json(format!("ws_channels:{workspace_id}"), dtos.clone());
                }
            }
        }
    }
}
/// Scrubs plaintext `monitor_card` and `analytics_card` fields from locally persisted messages
/// belonging to `workspace_id` whenever the current user is downgraded to an external Guest.
pub fn scrub_restricted_cards_for_guest_workspace(workspace_id: Uuid) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, _io| {
            let _ = apply_native_guest_card_scrub(db, workspace_id);
        },
        web |c| {
            let mut ch_ids: HashSet<Uuid> = c
                .workspace_channels
                .get(&workspace_id)
                .map(|v| v.iter().map(|ch| ch.id).collect())
                .unwrap_or_default();
            if let Some(dtos) = c.workspace_channel_dtos.get(&workspace_id) {
                for d in dtos {
                    ch_ids.insert(d.id);
                }
            }
            let drop_gen = next_web_idb_mutation_gen();
            let scrub_gen = next_web_idb_mutation_gen();
            let clear_gen = WEB_IDB_CACHE_CLEAR_GEN.with(|cg| cg.get());
            let inflight_thread_keys: Vec<String> = WEB_IDB_INFLIGHT_FLUSH_GENS.with(|cell| {
                cell.borrow()
                    .iter()
                    .filter(|(k, eg)| **eg <= drop_gen && k.starts_with("thread_replies:"))
                    .map(|(k, _)| k.clone())
                    .collect()
            });
            WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                let mut map = cell.borrow_mut();
                for key in [
                    format!("ws_threads:{workspace_id}"),
                    format!("ws_mentions:{workspace_id}"),
                    format!("ws_saved:{workspace_id}"),
                    format!("ws_later:{workspace_id}"),
                    format!("issues_cache.{workspace_id}"),
                ] {
                    record_web_idb_deleted_key_gen(&mut map, key, drop_gen, clear_gen);
                }
                for &cid in &ch_ids {
                    record_web_idb_deleted_key_gen(
                        &mut map,
                        format!("ch_msgs:{cid}"),
                        drop_gen,
                        clear_gen,
                    );
                    record_web_idb_deleted_key_gen(
                        &mut map,
                        format!("ch_pinned:{cid}"),
                        drop_gen,
                        clear_gen,
                    );
                }
                for tk in inflight_thread_keys {
                    record_web_idb_deleted_key_gen(&mut map, tk, drop_gen, clear_gen);
                }
            });
            for &cid in &ch_ids {
                if let Some(msgs) = c.channel_dtos.get_mut(&cid) {
                    let mut changed = false;
                    for m in msgs.iter_mut() {
                        if redact_restricted_cards_in_message_dto(m) {
                            changed = true;
                        }
                    }
                    if changed {
                        web_idb_spawn_put_json_superseding(format!("ch_msgs:{cid}"), msgs.clone());
                    }
                }
                if let Some(pinned) = c.channel_pinned.get_mut(&cid) {
                    let mut changed = false;
                    for p in pinned.iter_mut() {
                        if redact_restricted_cards_in_message_dto(&mut p.message) {
                            changed = true;
                        }
                    }
                    if changed {
                        web_idb_spawn_put_json_superseding(
                            format!("ch_pinned:{cid}"),
                            pinned.clone(),
                        );
                    }
                }
            }
            if let Some(threads) = c.workspace_threads.get_mut(&workspace_id) {
                let mut changed = false;
                for d in threads.iter_mut() {
                    if redact_restricted_cards_in_message_dto(&mut d.parent) {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json_superseding(
                        format!("ws_threads:{workspace_id}"),
                        threads.clone(),
                    );
                }
            }
            if let Some(mentions) = c.workspace_mentions.get_mut(&workspace_id) {
                let mut changed = false;
                for d in mentions.iter_mut() {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json_superseding(
                        format!("ws_mentions:{workspace_id}"),
                        mentions.clone(),
                    );
                }
            }
            if let Some(saved) = c.workspace_saved.get_mut(&workspace_id) {
                let mut changed = false;
                for d in saved.iter_mut() {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json_superseding(
                        format!("ws_saved:{workspace_id}"),
                        saved.clone(),
                    );
                }
            }
            if let Some(later) = c.workspace_later.get_mut(&workspace_id) {
                let mut changed = false;
                for d in later.iter_mut() {
                    if redact_restricted_cards_in_message_dto(&mut d.message) {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json_superseding(
                        format!("ws_later:{workspace_id}"),
                        later.clone(),
                    );
                }
            }
            c.issues_cache.remove(&workspace_id);
            web_idb_spawn_delete(format!("issues_cache.{workspace_id}"));
            web_idb_scrub_guest_restricted_cards(workspace_id, ch_ids, drop_gen, scrub_gen);
        }
    }
}

pub fn purge_workspace_channels_at(workspace_id: Uuid, seq: u64) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            let _ = apply_native_workspace_purge(io, db, workspace_id, seq);
        },
        web |c| {
            if c.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            if let Some(prev) = c.workspace_channels.remove(&workspace_id) {
                for ch in prev {
                    if !c.write_superseded(ch.id, seq)
                        && c.channel_live_seq.get(&ch.id).copied().unwrap_or(0) <= seq
                    {
                        let delta = c.purge_channel_entries(ch.id);
                        let e = c.channel_purge_seq.entry(ch.id).or_insert(0);
                        *e = (*e).max(seq);
                        web_idb_spawn_delete(format!("ch_msgs:{}", ch.id));
                        web_idb_spawn_delete(format!("ch_pinned:{}", ch.id));
                        web_idb_spawn_delete(format!("draft:{}", ch.id));
                        web_idb_apply_channel_purge_delta(ch.id, seq, delta);
                    }
                }
            }
            c.workspace_channels_seq.insert(workspace_id, seq);
            c.workspace_channel_dtos.remove(&workspace_id);
            c.workspace_categories.remove(&workspace_id);
            c.workspace_members.remove(&workspace_id);
            c.workspace_threads.remove(&workspace_id);
            c.workspace_mentions.remove(&workspace_id);
            c.workspace_saved.remove(&workspace_id);
            c.workspace_later.remove(&workspace_id);
            c.workspace_files.remove(&workspace_id);
            c.workspace_billing.remove(&workspace_id);
            c.notebook_notes.remove(&workspace_id);
            c.notebook_folders.remove(&workspace_id);
            c.issues_cache.remove(&workspace_id);
            c.notebook_notes_loaded.remove(&workspace_id);
            c.notebook_folders_loaded.remove(&workspace_id);
            let ng = c.notebook_notes_replace_gen.entry(workspace_id).or_insert(0);
            *ng = ng.wrapping_add(1);
            let fg = c.notebook_folders_replace_gen.entry(workspace_id).or_insert(0);
            *fg = fg.wrapping_add(1);
            for key in [
                format!("ws_channels:{workspace_id}"),
                format!("ws_cats:{workspace_id}"),
                format!("ws_members:{workspace_id}"),
                format!("ws_threads:{workspace_id}"),
                format!("ws_mentions:{workspace_id}"),
                format!("ws_saved:{workspace_id}"),
                format!("ws_later:{workspace_id}"),
                format!("ws_files:{workspace_id}"),
                format!("ws_billing:{workspace_id}"),
                format!("nb_notes.{workspace_id}"),
                format!("nb_folders.{workspace_id}"),
                format!("issues_cache.{workspace_id}"),
            ] {
                web_idb_spawn_delete(key);
            }
        }
    }
}
pub fn cache_workspace_channels(workspace_id: Uuid, dtos: Vec<ChannelDto>) {
    cache_workspace_channels_at(workspace_id, dtos, next_cache_op_seq());
}
pub fn cache_workspace_categories(workspace_id: Uuid, dtos: Vec<ChannelCategoryDto>) {
    cache_workspace_categories_at(workspace_id, dtos, next_cache_op_seq());
}
pub fn cache_workspace_categories_at(
    workspace_id: Uuid,
    mut dtos: Vec<ChannelCategoryDto>,
    seq: u64,
) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            if io.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            for cat in &mut dtos {
                cat.channel_ids.retain(|cid| !is_channel_write_superseded(io, *cid, seq));
            }
            let key = format!("oarchat.cats.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
            }
        },
        web |c| {
            if c.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            for cat in &mut dtos {
                cat.channel_ids.retain(|cid| !c.write_superseded(*cid, seq));
            }
            if dtos.is_empty() {
                c.workspace_categories.remove(&workspace_id);
                web_idb_spawn_delete(format!("ws_cats:{workspace_id}"));
            } else {
                c.workspace_categories.insert(workspace_id, dtos.clone());
                web_idb_spawn_put_json(format!("ws_cats:{workspace_id}"), dtos);
            }
        }
    }
}
pub fn purge_channel_from_cached_categories_at(workspace_id: Uuid, channel_id: Uuid, seq: u64) {
    if channel_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            if is_channel_purge_superseded(io, channel_id, seq) || workspace_id.is_nil() {
                return;
            }
            let key = format!("oarchat.cats.{workspace_id}");
            if let Some(raw) = db_pref(db, &key)
                && let Ok(mut cats) = serde_json::from_str::<Vec<ChannelCategoryDto>>(&raw)
            {
                let mut changed = false;
                for cat in &mut cats {
                    let before = cat.channel_ids.len();
                    cat.channel_ids.retain(|id| *id != channel_id);
                    if cat.channel_ids.len() != before {
                        changed = true;
                    }
                }
                if changed && let Ok(json) = serde_json::to_string(&cats) {
                    let _ = db.set_preference(&key, &json);
                }
            }
        },
        web |c| {
            let _ = workspace_id;
            if c.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq
                || c.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
            {
                return;
            }
            for (ws_id, cats) in c.workspace_categories.iter_mut() {
                let mut changed = false;
                for cat in cats.iter_mut() {
                    let before = cat.channel_ids.len();
                    cat.channel_ids.retain(|id| *id != channel_id);
                    if cat.channel_ids.len() != before {
                        changed = true;
                    }
                }
                if changed {
                    web_idb_spawn_put_json(format!("ws_cats:{ws_id}"), cats.clone());
                }
            }
        }
    }
}
pub fn clear_workspace_cached_categories_at(workspace_id: Uuid, seq: u64) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            if io.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            let key = format!("oarchat.cats.{workspace_id}");
            let _ = db.set_preference(&key, "[]");
        },
        web |c| {
            if c.workspace_channels_seq.get(&workspace_id).copied().unwrap_or(0) > seq {
                return;
            }
            c.workspace_categories.remove(&workspace_id);
            web_idb_spawn_delete(format!("ws_cats:{workspace_id}"));
        }
    }
}
pub fn hydrate_cached_workspace_channels(store: ClientStore, workspace_id: Uuid) {
    if workspace_id.is_nil() || !store.channels.with_untracked(Vec::is_empty) {
        return;
    }
    let uid = store.current_user_id.get_untracked();
    let req_seq = next_cache_op_seq();
    cache_read! {
        store: store,
        uid: uid,
        native |db, guard| {
            let cat_key = format!("oarchat.cats.{workspace_id}");
            let dtos = db.list_channels(workspace_id).unwrap_or_default();
            let cats = db
                .get_preference(&cat_key)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Vec<ChannelCategoryDto>>(&raw).ok())
                .unwrap_or_default();
            drop(guard);
            let items = dtos.iter().map(|d| channel_from_dto(d, uid)).collect::<Vec<_>>();
            (dtos, items, cats)
        },
        web |c| {
            let items = c.workspace_channels.get(&workspace_id).cloned().unwrap_or_default();
            let cats = c.workspace_categories.get(&workspace_id).cloned().unwrap_or_default();
            (Vec::<ChannelDto>::new(), items, cats)
        },
        then |loaded| {
            let (raw_dtos, cached, cached_cats) = loaded;
            let ws_stale = store.is_workspace_revoked_since(workspace_id, req_seq)
                || store.workspace_channels_sync_seq.with(|m| m.get(&workspace_id).copied().unwrap_or(0) > req_seq);
            let cached: Vec<_> = if ws_stale {
                Vec::new()
            } else {
                cached
                    .into_iter()
                    .filter(|ch| store.channel_purge_seq.with(|m| m.get(&ch.id).copied().unwrap_or(0) <= req_seq))
                    .collect()
            };
            if !cached.is_empty()
                && store.current_user_id.get_untracked() == uid
                && store.active_workspace_id.get_untracked() == workspace_id
                && store.channels.with_untracked(Vec::is_empty)
            {
                let cached_ids: HashSet<Uuid> = cached.iter().map(|c| c.id).collect();
                let cached_cats = store.filter_unpurged_categories_at(cached_cats, req_seq, Some(&cached_ids));
                let cur_active = store.active_channel_id.get_untracked();
                let remembered = store.last_active_channels.with(|m| m.get(&workspace_id).copied());
                let picked_ch = (!cur_active.is_nil() && cached.iter().any(|c| c.id == cur_active))
                    .then_some(cur_active)
                    .or_else(|| remembered.filter(|cid| cached.iter().any(|c| c.id == *cid)))
                    .or_else(|| cached.iter().find(|c| c.is_default).or_else(|| cached.first()).map(|c| c.id));
                store.known_workspace_channels.with(|m| {
                    m.entry(workspace_id).or_default().extend(cached.iter().map(|c| c.id));
                });
                crate::live_api::prefetch_channels_avatars(store, &cached);
                batch(|| {
                    if !cached_cats.is_empty() && store.channel_categories.with_untracked(Vec::is_empty) {
                        store.apply_channel_categories_local(cached_cats.clone());
                    }
                    store.channels.set(cached);
                    if let Some(cid) = picked_ch
                        && store.active_channel_id.get_untracked() != cid
                    {
                        store.active_channel_id.set(cid);
                    }
                });
                if let Some(me_id) = uid && !raw_dtos.is_empty() {
                    let filtered_dtos: Vec<ChannelDto> = raw_dtos
                        .into_iter()
                        .filter(|d| store.channel_purge_seq.with(|m| m.get(&d.id).copied().unwrap_or(0) <= req_seq))
                        .collect();
                    let base_url = store.api_base_url.get_untracked();
                    crate::state::save_workspace_sidebar_snapshot(
                        me_id,
                        workspace_id,
                        &base_url,
                        Some(filtered_dtos),
                        (!cached_cats.is_empty()).then_some(cached_cats),
                        None,
                    );
                }
                if let Some(cid) = picked_ch {
                    hydrate_cached_channel_messages(store, cid);
                    load_local_draft(store, cid);
                }
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    if store.channels.with_untracked(Vec::is_empty)
        && let Some(me_uid) = uid
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let dtos: Vec<ChannelDto> = idb_get_str(&format!("ws_channels:{workspace_id}"))
                .await
                .and_then(|r| serde_json::from_str(&r).ok())
                .unwrap_or_default();
            let cats: Vec<ChannelCategoryDto> = idb_get_str(&format!("ws_cats:{workspace_id}"))
                .await
                .and_then(|r| serde_json::from_str(&r).ok())
                .unwrap_or_default();
            if dtos.is_empty()
                || current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_workspace_id.get_untracked() != workspace_id
                || !store.channels.with_untracked(Vec::is_empty)
                || store.is_workspace_revoked_since(workspace_id, req_seq)
                || store
                    .workspace_channels_sync_seq
                    .with(|m| m.get(&workspace_id).copied().unwrap_or(0) > req_seq)
            {
                return;
            }
            let cached: Vec<ChannelItem> = dtos
                .iter()
                .filter(|d| {
                    store
                        .channel_purge_seq
                        .with(|m| m.get(&d.id).copied().unwrap_or(0) <= req_seq)
                })
                .map(|d| channel_from_dto(d, Some(me_uid)))
                .collect();
            if cached.is_empty() {
                return;
            }
            WEB_CACHE.with(|cell| {
                let mut c = cell.borrow_mut();
                c.workspace_channels.insert(workspace_id, cached.clone());
                c.workspace_channel_dtos.insert(workspace_id, dtos);
                if !cats.is_empty() {
                    c.workspace_categories.insert(workspace_id, cats.clone());
                }
            });
            let cached_ids: HashSet<Uuid> = cached.iter().map(|c| c.id).collect();
            let cached_cats = store.filter_unpurged_categories_at(cats, req_seq, Some(&cached_ids));
            let cur_active = store.active_channel_id.get_untracked();
            let remembered = store
                .last_active_channels
                .with(|m| m.get(&workspace_id).copied());
            let picked_ch = (!cur_active.is_nil() && cached.iter().any(|c| c.id == cur_active))
                .then_some(cur_active)
                .or_else(|| remembered.filter(|cid| cached.iter().any(|c| c.id == *cid)))
                .or_else(|| {
                    cached
                        .iter()
                        .find(|c| c.is_default)
                        .or_else(|| cached.first())
                        .map(|c| c.id)
                });
            store.known_workspace_channels.with(|m| {
                m.entry(workspace_id)
                    .or_default()
                    .extend(cached.iter().map(|c| c.id));
            });
            crate::live_api::prefetch_channels_avatars(store, &cached);
            batch(|| {
                if !cached_cats.is_empty() && store.channel_categories.with_untracked(Vec::is_empty)
                {
                    store.apply_channel_categories_local(cached_cats);
                }
                store.channels.set(cached);
                if let Some(cid) = picked_ch
                    && store.active_channel_id.get_untracked() != cid
                {
                    store.active_channel_id.set(cid);
                }
            });
            if let Some(cid) = picked_ch {
                hydrate_cached_channel_messages(store, cid);
                load_local_draft(store, cid);
            }
        });
    }
}
pub fn cache_workspace_members(workspace_id: Uuid, mut dtos: Vec<WorkspaceMemberDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 500 {
        dtos.truncate(500);
    }
    cache_write! {
        owner: None,
        native |db| {
            let key = format!("oarchat.members.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
            }
        },
        web |c| {
            if dtos.is_empty() {
                c.workspace_members.remove(&workspace_id);
                web_idb_spawn_delete(format!("ws_members:{workspace_id}"));
            } else {
                c.workspace_members.insert(workspace_id, dtos.clone());
                web_idb_spawn_put_json(format!("ws_members:{workspace_id}"), dtos);
            }
        }
    }
}
pub fn update_cached_workspace_member_profile(
    workspace_id: Uuid,
    user_id: Uuid,
    display_name: String,
    avatar_file_id: Option<Uuid>,
    title: Option<String>,
) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db| {
            let key = format!("oarchat.members.{workspace_id}");
            if let Ok(Some(raw)) = db.get_preference(&key)
                && let Ok(mut dtos) = serde_json::from_str::<Vec<WorkspaceMemberDto>>(&raw)
                && let Some(m) = dtos.iter_mut().find(|m| m.user_id == user_id)
            {
                m.display_name = display_name;
                m.avatar_file_id = avatar_file_id;
                m.title = title;
                if let Ok(json) = serde_json::to_string(&dtos) {
                    let _ = db.set_preference(&key, &json);
                }
            }
        },
        web |c| {
            if let Some(dtos) = c.workspace_members.get_mut(&workspace_id)
                && let Some(m) = dtos.iter_mut().find(|m| m.user_id == user_id)
            {
                m.display_name = display_name;
                m.avatar_file_id = avatar_file_id;
                m.title = title;
                let snap = dtos.clone();
                web_idb_spawn_put_json(format!("ws_members:{workspace_id}"), snap);
            }
        }
    }
}
pub fn hydrate_cached_workspace_members(store: ClientStore, workspace_id: Uuid) {
    if workspace_id.is_nil() || !store.members.with_untracked(Vec::is_empty) {
        return;
    }
    let uid = store.current_user_id.get_untracked();
    let locale = store.locale.get_untracked();
    let req_seq = next_cache_op_seq();
    cache_read! {
        store: store,
        uid: uid,
        native |db, _g| {
            let key = format!("oarchat.members.{workspace_id}");
            db.get_preference(&key)
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Vec<WorkspaceMemberDto>>(&raw).ok())
                .unwrap_or_default()
        },
        web |c| {
            c.workspace_members.get(&workspace_id).cloned().unwrap_or_default()
        },
        then |dtos| {
            if dtos.is_empty()
                || store.current_user_id.get_untracked() != uid
                || store.active_workspace_id.get_untracked() != workspace_id
                || store.is_workspace_revoked_since(workspace_id, req_seq)
                || !store.members.with_untracked(Vec::is_empty)
            {
                return;
            }
            let members: Vec<crate::state::MemberItem> = dtos
                .into_iter()
                .map(|m| {
                    let dt = m.last_seen.unwrap_or(m.joined_at);
                    let (status_emoji, status_text, status_expires_at) =
                        crate::state::parse_member_status_json(m.status.as_ref());
                    crate::state::MemberItem {
                        id: m.user_id,
                        display_name: m.display_name,
                        email: String::new(),
                        role: m.role,
                        title: m.title.unwrap_or_default(),
                        status_emoji,
                        status_text,
                        status_expires_at,
                        avatar_url: m.avatar_file_id.map(|fid| format!("file:{fid}")),
                        online: Some(m.user_id) == uid,
                        last_active: oarchat_i18n::formatters::format_local_short_datetime(locale, dt),
                        last_active_at: Some(dt),
                        deactivated: m.deactivated,
                    }
                })
                .collect();
            crate::live_api::prefetch_members_avatars(store, &members);
            store.sync_members_with_presence(members);
        }
    }
    #[cfg(target_arch = "wasm32")]
    if store.members.with_untracked(Vec::is_empty)
        && let Some(me_uid) = uid
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let Some(raw) = idb_get_str(&format!("ws_members:{workspace_id}")).await else {
                return;
            };
            let Ok(dtos) = serde_json::from_str::<Vec<WorkspaceMemberDto>>(&raw) else {
                return;
            };
            if dtos.is_empty()
                || current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_workspace_id.get_untracked() != workspace_id
                || store.is_workspace_revoked_since(workspace_id, req_seq)
                || !store.members.with_untracked(Vec::is_empty)
            {
                return;
            }
            WEB_CACHE.with(|cell| {
                cell.borrow_mut()
                    .workspace_members
                    .insert(workspace_id, dtos.clone());
            });
            let members: Vec<crate::state::MemberItem> = dtos
                .into_iter()
                .map(|m| {
                    let dt = m.last_seen.unwrap_or(m.joined_at);
                    let (status_emoji, status_text, status_expires_at) =
                        crate::state::parse_member_status_json(m.status.as_ref());
                    crate::state::MemberItem {
                        id: m.user_id,
                        display_name: m.display_name,
                        email: String::new(),
                        role: m.role,
                        title: m.title.unwrap_or_default(),
                        status_emoji,
                        status_text,
                        status_expires_at,
                        avatar_url: m.avatar_file_id.map(|fid| format!("file:{fid}")),
                        online: m.user_id == me_uid,
                        last_active: oarchat_i18n::formatters::format_local_short_datetime(
                            locale, dt,
                        ),
                        last_active_at: Some(dt),
                        deactivated: m.deactivated,
                    }
                })
                .collect();
            crate::live_api::prefetch_members_avatars(store, &members);
            store.sync_members_with_presence(members);
        });
    }
}
pub fn cache_workspace_threads(workspace_id: Uuid, mut dtos: Vec<ThreadSummaryDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 60 {
        dtos.truncate(60);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            dtos.retain(|d| {
                !is_channel_write_superseded(io, d.parent.channel_id, seq)
                    && !is_channel_currently_purged(io, d.parent.channel_id)
            });
            let key = format!("oarchat.threads.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            dtos.retain(|d| {
                !c.write_superseded(d.parent.channel_id, seq)
                    && !c.is_channel_purged(d.parent.channel_id)
            });
            c.workspace_threads.insert(workspace_id, dtos.clone());
            web_idb_spawn_put_json(format!("ws_threads:{workspace_id}"), dtos);
        }
    }
}
pub fn cache_workspace_mentions(workspace_id: Uuid, mut dtos: Vec<MentionDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 60 {
        dtos.truncate(60);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            dtos.retain(|d| {
                !is_channel_write_superseded(io, d.message.channel_id, seq)
                    && !is_channel_currently_purged(io, d.message.channel_id)
            });
            let key = format!("oarchat.mentions.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            dtos.retain(|d| {
                !c.write_superseded(d.message.channel_id, seq)
                    && !c.is_channel_purged(d.message.channel_id)
            });
            c.workspace_mentions.insert(workspace_id, dtos.clone());
            web_idb_spawn_put_json(format!("ws_mentions:{workspace_id}"), dtos);
        }
    }
}
pub fn cache_workspace_saved(workspace_id: Uuid, mut dtos: Vec<SavedItemDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 60 {
        dtos.truncate(60);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            dtos.retain(|d| {
                !is_channel_write_superseded(io, d.message.channel_id, seq)
                    && !is_channel_currently_purged(io, d.message.channel_id)
            });
            let key = format!("oarchat.saved.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            dtos.retain(|d| {
                !c.write_superseded(d.message.channel_id, seq)
                    && !c.is_channel_purged(d.message.channel_id)
            });
            c.workspace_saved.insert(workspace_id, dtos.clone());
            web_idb_spawn_put_json(format!("ws_saved:{workspace_id}"), dtos);
        }
    }
}
pub fn cache_workspace_later(workspace_id: Uuid, mut dtos: Vec<LaterItemDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 60 {
        dtos.truncate(60);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            dtos.retain(|d| {
                !is_channel_write_superseded(io, d.message.channel_id, seq)
                    && !is_channel_currently_purged(io, d.message.channel_id)
            });
            let key = format!("oarchat.later.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            dtos.retain(|d| {
                !c.write_superseded(d.message.channel_id, seq)
                    && !c.is_channel_purged(d.message.channel_id)
            });
            c.workspace_later.insert(workspace_id, dtos.clone());
            web_idb_spawn_put_json(format!("ws_later:{workspace_id}"), dtos);
        }
    }
}
pub fn cache_user_preferences_json(data: serde_json::Value) {
    cache_write! {
        owner: None,
        native |db| {
            if let Ok(json) = serde_json::to_string(&data) {
                let _ = db.set_preference("oarchat.user_prefs.v1", &json);
            }
        },
        web |c| {
            c.user_prefs_json = Some(data.clone());
            web_idb_spawn_put_json("user_prefs_v1".to_string(), data);
        }
    }
}
pub fn hydrate_cached_user_preferences(store: ClientStore) {
    let uid = store.current_user_id.get_untracked();
    if uid.is_none() || store.preferences_authoritative.with(|f| *f) {
        return;
    }
    cache_read! {
        store: store,
        uid: uid,
        native |db, _g| {
            db.get_preference("oarchat.user_prefs.v1")
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        },
        web |c| {
            c.user_prefs_json.clone()
        },
        then |prefs_opt| {
            if let Some(val) = prefs_opt
                && store.current_user_id.get_untracked() == uid
                && !store.preferences_authoritative.with(|f| *f)
            {
                crate::live_api_ext::apply_fetched_prefs(store, &val);
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(me_uid) = uid
        && !store.preferences_authoritative.with(|f| *f)
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let Some(raw) = idb_get_str("user_prefs_v1").await else {
                return;
            };
            let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
                return;
            };
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.preferences_authoritative.with(|f| *f)
            {
                return;
            }
            WEB_CACHE.with(|cell| {
                cell.borrow_mut().user_prefs_json = Some(val.clone());
            });
            crate::live_api_ext::apply_fetched_prefs(store, &val);
        });
    }
}
pub fn cache_workspace_files(workspace_id: Uuid, mut dtos: Vec<FileDto>) {
    if workspace_id.is_nil() {
        return;
    }
    if dtos.len() > 50 {
        dtos.truncate(50);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            dtos.retain(|d| {
                !d.channel_id.is_some_and(|cid| {
                    is_channel_write_superseded(io, cid, seq)
                        || is_channel_currently_purged(io, cid)
                })
            });
            let key = format!("oarchat.files.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            dtos.retain(|d| {
                !d.channel_id
                    .is_some_and(|cid| c.write_superseded(cid, seq) || c.is_channel_purged(cid))
            });
            c.workspace_files.insert(workspace_id, dtos.clone());
            web_idb_spawn_put_json(format!("ws_files:{workspace_id}"), dtos);
        }
    }
}
pub fn cache_workspace_billing(workspace_id: Uuid, dto: WorkspaceBillingDto) {
    if workspace_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db| {
            let key = format!("oarchat.billing.{workspace_id}");
            if let Ok(json) = serde_json::to_string(&dto) {
                let _ = db.set_preference(&key, &json);
            }
        },
        web |c| {
            c.workspace_billing.insert(workspace_id, dto.clone());
            web_idb_spawn_put_json(format!("ws_billing:{workspace_id}"), dto);
        }
    }
}
pub fn cache_channel_pinned(channel_id: Uuid, mut dtos: Vec<PinnedMessageDto>) {
    if channel_id.is_nil() {
        return;
    }
    if dtos.len() > 50 {
        dtos.truncate(50);
    }
    let seq = next_cache_op_seq();
    cache_write! {
        owner: None,
        native |db, io| {
            if is_channel_write_superseded(io, channel_id, seq)
                || is_channel_currently_purged(io, channel_id)
            {
                return;
            }
            let key = format!("oarchat.pinned.{channel_id}");
            if let Ok(json) = serde_json::to_string(&dtos) {
                let _ = db.set_preference(&key, &json);
                record_native_summary_pref_key(io, db, &key);
            }
        },
        web |c| {
            if c.write_superseded(channel_id, seq) || c.is_channel_purged(channel_id) {
                return;
            }
            c.channel_pinned.insert(channel_id, dtos.clone());
            web_idb_spawn_put_json(format!("ch_pinned:{channel_id}"), dtos);
        }
    }
}
pub fn hydrate_cached_channel_pinned(store: ClientStore, channel_id: Uuid) {
    if channel_id.is_nil() {
        return;
    }
    let uid = store.current_user_id.get_untracked();
    let locale = store.locale.get_untracked();
    let req_seq = next_cache_op_seq();
    cache_read! {
        store: store,
        uid: uid,
        native |db, _g| {
            db.get_preference(&format!("oarchat.pinned.{channel_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str::<Vec<PinnedMessageDto>>(&raw).ok())
                .unwrap_or_default()
        },
        web |c| {
            c.channel_pinned.get(&channel_id).cloned().unwrap_or_default()
        },
        then |dtos| {
            if dtos.is_empty()
                || store.current_user_id.get_untracked() != uid
                || store.active_channel_id.get_untracked() != channel_id
                || !store.pinned_items.with_untracked(|v| v.iter().all(|m| m.channel_id != channel_id))
                || store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
            {
                return;
            }
            batch(|| {
                crate::live_api_ext::apply_pinned_dtos_at(store, channel_id, dtos, locale, Utc::now(), req_seq);
                store.pinned_loading.set(false);
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(me_uid) = uid
        && store
            .pinned_items
            .with_untracked(|v| v.iter().all(|m| m.channel_id != channel_id))
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let Some(raw) = idb_get_str(&format!("ch_pinned:{channel_id}")).await else {
                return;
            };
            let Ok(dtos) = serde_json::from_str::<Vec<PinnedMessageDto>>(&raw) else {
                return;
            };
            if dtos.is_empty()
                || current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_channel_id.get_untracked() != channel_id
                || !store
                    .pinned_items
                    .with_untracked(|v| v.iter().all(|m| m.channel_id != channel_id))
                || store
                    .channel_purge_seq
                    .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
            {
                return;
            }
            WEB_CACHE.with(|cell| {
                cell.borrow_mut()
                    .channel_pinned
                    .insert(channel_id, dtos.clone());
            });
            batch(|| {
                crate::live_api_ext::apply_pinned_dtos_at(
                    store,
                    channel_id,
                    dtos,
                    locale,
                    Utc::now(),
                    req_seq,
                );
                store.pinned_loading.set(false);
            });
        });
    }
}
pub fn hydrate_cached_workspace_rail_snapshots(store: ClientStore, workspace_id: Uuid) {
    if workspace_id.is_nil() {
        return;
    }
    let uid = store.current_user_id.get_untracked();
    let locale = store.locale.get_untracked();
    let req_seq = next_cache_op_seq();
    cache_read! {
        store: store,
        uid: uid,
        native |db, _g| {
            let threads: Vec<ThreadSummaryDto> = db
                .get_preference(&format!("oarchat.threads.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            let mentions: Vec<MentionDto> = db
                .get_preference(&format!("oarchat.mentions.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            let saved: Vec<SavedItemDto> = db
                .get_preference(&format!("oarchat.saved.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            let later: Vec<LaterItemDto> = db
                .get_preference(&format!("oarchat.later.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            let files: Vec<FileDto> = db
                .get_preference(&format!("oarchat.files.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok())
                .unwrap_or_default();
            let billing: Option<WorkspaceBillingDto> = db
                .get_preference(&format!("oarchat.billing.{workspace_id}"))
                .ok()
                .flatten()
                .and_then(|raw| serde_json::from_str(&raw).ok());
            (threads, mentions, saved, later, files, billing)
        },
        web |c| {
            (
                c.workspace_threads.get(&workspace_id).cloned().unwrap_or_default(),
                c.workspace_mentions.get(&workspace_id).cloned().unwrap_or_default(),
                c.workspace_saved.get(&workspace_id).cloned().unwrap_or_default(),
                c.workspace_later.get(&workspace_id).cloned().unwrap_or_default(),
                c.workspace_files.get(&workspace_id).cloned().unwrap_or_default(),
                c.workspace_billing.get(&workspace_id).cloned(),
            )
        },
        then |tuple| {
            let (mut threads, mut mentions, mut saved, mut later, mut files, billing) = tuple;
            if store.current_user_id.get_untracked() != uid
                || store.active_workspace_id.get_untracked() != workspace_id
                || store.is_workspace_revoked_since(workspace_id, req_seq)
            {
                return;
            }
            let ch_allowed = |cid: Uuid| {
                !store.is_channel_purged_untracked(cid)
                    && store
                        .channel_purge_seq
                        .with(|m| m.get(&cid).copied().unwrap_or(0) <= req_seq)
            };
            threads.retain(|t| ch_allowed(t.parent.channel_id));
            mentions.retain(|m| ch_allowed(m.message.channel_id));
            saved.retain(|s| ch_allowed(s.message.channel_id));
            later.retain(|l| ch_allowed(l.message.channel_id));
            files.retain(|f| f.channel_id.is_none_or(ch_allowed));
            let now = Utc::now();
            batch(|| {
                if !threads.is_empty() && store.threads_list.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_thread_summary_dtos(store, threads, locale, now);
                }
                if !mentions.is_empty() && store.mentions_list.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_mention_dtos(store, mentions, locale, now);
                }
                if !saved.is_empty() && store.saved_items.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_saved_dtos(store, saved, locale, now);
                }
                if !later.is_empty() && store.later_items.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_later_dtos(store, later, locale, now);
                }
                if !files.is_empty() && store.workspace_files.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_file_dtos(store, files, false);
                }
                if let Some(b) = billing && store.workspace_billing.with_untracked(Option::is_none) {
                    crate::live_api::apply_billing_dto(store, b, locale);
                }
            });
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(me_uid) = uid
        && (store.threads_list.with_untracked(Vec::is_empty)
            || store.mentions_list.with_untracked(Vec::is_empty)
            || store.saved_items.with_untracked(Vec::is_empty)
            || store.later_items.with_untracked(Vec::is_empty)
            || store.workspace_files.with_untracked(Vec::is_empty)
            || store.workspace_billing.with_untracked(Option::is_none))
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let mut threads: Vec<ThreadSummaryDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_threads:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default();
            let mut mentions: Vec<MentionDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_mentions:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default();
            let mut saved: Vec<SavedItemDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_saved:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default();
            let mut later: Vec<LaterItemDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_later:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default();
            let mut files: Vec<FileDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_files:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok())
                    .unwrap_or_default();
            let billing: Option<WorkspaceBillingDto> =
                idb_get_str_for_owner(me_uid, &origin, &format!("ws_billing:{workspace_id}"))
                    .await
                    .and_then(|r| serde_json::from_str(&r).ok());
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_workspace_id.get_untracked() != workspace_id
                || store.is_workspace_revoked_since(workspace_id, req_seq)
            {
                return;
            }
            let ch_allowed = |cid: Uuid| {
                !store.is_channel_purged_untracked(cid)
                    && store
                        .channel_purge_seq
                        .with(|m| m.get(&cid).copied().unwrap_or(0) <= req_seq)
            };
            threads.retain(|t| ch_allowed(t.parent.channel_id));
            mentions.retain(|m| ch_allowed(m.message.channel_id));
            saved.retain(|s| ch_allowed(s.message.channel_id));
            later.retain(|l| ch_allowed(l.message.channel_id));
            files.retain(|f| f.channel_id.is_none_or(ch_allowed));
            WEB_CACHE.with(|cell| {
                let mut c = cell.borrow_mut();
                if !threads.is_empty() {
                    c.workspace_threads.insert(workspace_id, threads.clone());
                }
                if !mentions.is_empty() {
                    c.workspace_mentions.insert(workspace_id, mentions.clone());
                }
                if !saved.is_empty() {
                    c.workspace_saved.insert(workspace_id, saved.clone());
                }
                if !later.is_empty() {
                    c.workspace_later.insert(workspace_id, later.clone());
                }
                if !files.is_empty() {
                    c.workspace_files.insert(workspace_id, files.clone());
                }
                if let Some(ref b) = billing {
                    c.workspace_billing.insert(workspace_id, b.clone());
                }
            });
            let now = Utc::now();
            batch(|| {
                if !threads.is_empty() && store.threads_list.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_thread_summary_dtos(store, threads, locale, now);
                }
                if !mentions.is_empty() && store.mentions_list.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_mention_dtos(store, mentions, locale, now);
                }
                if !saved.is_empty() && store.saved_items.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_saved_dtos(store, saved, locale, now);
                }
                if !later.is_empty() && store.later_items.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_later_dtos(store, later, locale, now);
                }
                if !files.is_empty() && store.workspace_files.with_untracked(Vec::is_empty) {
                    crate::live_api::apply_file_dtos(store, files, false);
                }
                if let Some(b) = billing
                    && store.workspace_billing.with_untracked(Option::is_none)
                {
                    crate::live_api::apply_billing_dto(store, b, locale);
                }
            });
        });
    }
}
pub fn cache_thread_replies_dtos_and_items_at(
    root_id: Uuid,
    channel_id: Uuid,
    #[allow(unused_variables)] dtos: Vec<MessageDto>,
    #[allow(unused_variables)] mapped: &[ChatMessageItem],
    seq: u64,
) {
    if root_id.is_nil() {
        return;
    }
    let sgen = current_session_generation();
    dual_target! {
        native => {
            if !dtos.is_empty() {
                spawn_native_write_io(sgen, None, move |db, io| {
                    if !channel_id.is_nil() && is_channel_write_superseded(io, channel_id, seq) {
                        return;
                    }
                    if !channel_id.is_nil() {
                        mark_channel_live(io, channel_id, seq);
                    }
                    let _ = db.upsert_messages(&dtos);
                });
            }
        },
        web => {
            if sgen == current_session_generation() && !mapped.is_empty() {
                let clean = mapped[mapped.len().saturating_sub(120)..]
                    .iter()
                    .filter(|m| !m.pending_outbox)
                    .cloned()
                    .collect();
                WEB_CACHE.with(|cell| {
                    cell.borrow_mut().insert_thread_replies(root_id, channel_id, clean, seq);
                });
                if !dtos.is_empty() {
                    let capped = dtos[dtos.len().saturating_sub(120)..].to_vec();
                    web_idb_spawn_put_json(format!("thread_replies:{root_id}"), capped);
                }
            }
        }
    }
}
pub fn hydrate_cached_thread_replies(store: ClientStore, root_id: Uuid, channel_id: Uuid) {
    if root_id.is_nil() {
        return;
    }
    let uid = store.current_user_id.get_untracked();
    let req_seq = next_cache_op_seq();
    #[allow(unused_variables)]
    let locale = store.locale.get_untracked();
    cache_read! {
        store: store,
        uid: uid,
        native |db, guard| {
            let tombstones: HashSet<Uuid> = db
                .list_deleted_message_ids()
                .unwrap_or_default()
                .into_iter()
                .collect();
            if tombstones.contains(&root_id) {
                drop(guard);
                return Vec::new();
            }
            let dtos: Vec<MessageDto> = db
                .list_thread_replies(root_id, 120)
                .unwrap_or_default()
                .into_iter()
                .filter(|m| !tombstones.contains(&m.id))
                .collect();
            drop(guard);
            let now = Utc::now();
            dtos.iter().map(|d| message_from_dto_at(d, locale, now)).collect::<Vec<_>>()
        },
        web |c| {
            if c.deleted_message_ids.contains(&root_id) {
                Vec::new()
            } else {
                c.thread_replies
                    .get(&root_id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| !c.deleted_message_ids.contains(&m.id))
                    .collect()
            }
        },
        then |replies| {
            if replies.is_empty()
                || store.current_user_id.get_untracked() != uid
                || store.active_thread_root_id.get_untracked() != Some(root_id)
                || (!channel_id.is_nil()
                    && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq))
            {
                return;
            }
            crate::live_api::prefetch_messages_media(store, &replies);
            store.messages.update(|existing| {
                let has_confirmed = existing
                    .iter()
                    .any(|m| m.parent_id == Some(root_id) && !m.pending_outbox);
                if has_confirmed {
                    return;
                }
                let cleared_before = if channel_id.is_nil() {
                    0
                } else {
                    store.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == channel_id)
                            .map_or(0, |c| c.cleared_before_seq)
                    })
                };
                let mut seen: HashSet<Uuid> = existing.iter().map(|m| m.id).collect();
                let mut added = false;
                for item in replies {
                    if (!item.pending_outbox && cleared_before > 0 && item.seq <= cleared_before)
                        || store.recently_deleted_message_ids.with(|d| {
                            d.contains(&item.id) || item.parent_id.is_some_and(|p| d.contains(&p))
                        })
                    {
                        continue;
                    }
                    if seen.insert(item.id) {
                        existing.push(item);
                        added = true;
                    }
                }
                if added {
                    sort_msgs(existing);
                }
            });
            if store.thread_replies_loading_root.get_untracked() == Some(root_id) {
                store.thread_replies_loading_root.set(None);
            }
        }
    }
    #[cfg(target_arch = "wasm32")]
    if let Some(me_uid) = uid
        && !store.messages.with_untracked(|ms| {
            ms.iter()
                .any(|m| m.parent_id == Some(root_id) && !m.pending_outbox)
        })
    {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
        spawn_app(async move {
            if !idb_ensure_owner(me_uid, &origin, false).await {
                return;
            }
            let tombstones: HashSet<Uuid> = idb_get_str("deleted_tombstones")
                .await
                .and_then(|r| serde_json::from_str::<Vec<Uuid>>(&r).ok())
                .unwrap_or_default()
                .into_iter()
                .collect();
            let Some(raw) = idb_get_str(&format!("thread_replies:{root_id}")).await else {
                return;
            };
            if current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_thread_root_id.get_untracked() != Some(root_id)
                || (!channel_id.is_nil()
                    && store
                        .channel_purge_seq
                        .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq))
            {
                return;
            }
            if !tombstones.is_empty() {
                WEB_CACHE.with(|cell| {
                    cell.borrow_mut()
                        .deleted_message_ids
                        .extend(tombstones.iter().copied());
                });
                store.recently_deleted_message_ids.with(|set| {
                    for id in &tombstones {
                        set.insert(*id);
                    }
                });
            }
            if tombstones.contains(&root_id)
                || store
                    .recently_deleted_message_ids
                    .with(|d| d.contains(&root_id))
            {
                return;
            }
            let Ok(mut dtos) = serde_json::from_str::<Vec<MessageDto>>(&raw) else {
                return;
            };
            if !tombstones.is_empty() {
                dtos.retain(|m| {
                    !tombstones.contains(&m.id)
                        && !m.parent_id.is_some_and(|p| tombstones.contains(&p))
                });
            }
            if dtos.is_empty() {
                return;
            }
            let (_, replies) = crate::live_api::map_messages_off_engine(dtos, locale, false).await;
            if replies.is_empty()
                || current_session_generation() != sgen
                || store.current_user_id.get_untracked() != Some(me_uid)
                || store.active_thread_root_id.get_untracked() != Some(root_id)
                || (!channel_id.is_nil()
                    && store
                        .channel_purge_seq
                        .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq))
                || store
                    .recently_deleted_message_ids
                    .with(|d| d.contains(&root_id))
            {
                return;
            }
            WEB_CACHE.with(|cell| {
                cell.borrow_mut().insert_thread_replies(
                    root_id,
                    channel_id,
                    replies.clone(),
                    req_seq,
                );
            });
            crate::live_api::prefetch_messages_media(store, &replies);
            store.messages.update(|existing| {
                if existing
                    .iter()
                    .any(|m| m.parent_id == Some(root_id) && !m.pending_outbox)
                {
                    return;
                }
                let cleared_before = if channel_id.is_nil() {
                    0
                } else {
                    store.channels.with_untracked(|chs| {
                        chs.iter()
                            .find(|c| c.id == channel_id)
                            .map_or(0, |c| c.cleared_before_seq)
                    })
                };
                let mut seen: HashSet<Uuid> = existing.iter().map(|m| m.id).collect();
                let mut added = false;
                for item in replies {
                    if (!item.pending_outbox && cleared_before > 0 && item.seq <= cleared_before)
                        || store.recently_deleted_message_ids.with(|d| {
                            d.contains(&item.id) || item.parent_id.is_some_and(|p| d.contains(&p))
                        })
                    {
                        continue;
                    }
                    if seen.insert(item.id) {
                        existing.push(item);
                        added = true;
                    }
                }
                if added {
                    sort_msgs(existing);
                }
            });
            if store.thread_replies_loading_root.get_untracked() == Some(root_id) {
                store.thread_replies_loading_root.set(None);
            }
        });
    }
}
pub fn record_channel_rejoin_at(channel_id: Uuid, seq: u64) {
    if channel_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |_db, io| { let _ = apply_native_channel_rejoin(io, channel_id, seq); },
        web |c| {
            if !c.write_superseded(channel_id, seq) {
                c.mark_live(channel_id, seq);
            }
        }
    }
}
pub fn hide_cached_channel_at(channel_id: Uuid, seq: u64) {
    if channel_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| { let _ = apply_native_channel_hide(io, db, channel_id, seq); },
        web |c| {
            let (ws_updates, cat_updates) = c.hide_channel(channel_id, seq);
            for (ws_id, dtos_opt) in ws_updates {
                match dtos_opt {
                    Some(dtos) => web_idb_spawn_put_json(format!("ws_channels:{ws_id}"), dtos),
                    None => web_idb_spawn_delete(format!("ws_channels:{ws_id}")),
                }
            }
            for (ws_id, cats) in cat_updates {
                web_idb_spawn_put_json(format!("ws_cats:{ws_id}"), cats);
            }
        }
    }
}
pub fn purge_cached_channel_at(channel_id: Uuid, seq: u64) {
    if channel_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| { let _ = apply_native_channel_purge(io, db, channel_id, seq); },
        web |c| {
            let ((ws_updates, cat_updates), delta) = c.purge_channel(channel_id, seq);
            for (ws_id, dtos_opt) in ws_updates {
                match dtos_opt {
                    Some(dtos) => web_idb_spawn_put_json(format!("ws_channels:{ws_id}"), dtos),
                    None => web_idb_spawn_delete(format!("ws_channels:{ws_id}")),
                }
            }
            for (ws_id, cats) in cat_updates {
                web_idb_spawn_put_json(format!("ws_cats:{ws_id}"), cats);
            }
            web_idb_spawn_delete(format!("ch_msgs:{channel_id}"));
            web_idb_spawn_delete(format!("ch_pinned:{channel_id}"));
            web_idb_spawn_delete(format!("draft:{channel_id}"));
            web_idb_apply_channel_purge_delta(channel_id, seq, delta);
        }
    }
}
pub fn purge_cached_channel(channel_id: Uuid) {
    purge_cached_channel_at(channel_id, next_cache_op_seq());
}
pub fn clear_cached_channel_messages_up_to(channel_id: Uuid, max_seq: i64) {
    if channel_id.is_nil() || max_seq <= 0 {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| {
            let mut cleared_ids = HashSet::new();
            let mut any_newer_remaining = false;
            if let Ok(msgs) = db.list_all_channel_messages(channel_id) {
                for m in msgs {
                    if m.seq <= max_seq {
                        cleared_ids.insert(m.id);
                    } else {
                        any_newer_remaining = true;
                    }
                }
            }
            let _ = db.clear_channel_messages_up_to(channel_id, max_seq);
            scrub_cleared_channel_from_native_summary_prefs(
                io,
                db,
                channel_id,
                max_seq,
                &cleared_ids,
                any_newer_remaining,
            );
        },
        web |c| {
            let (delta, updated_pinned, updated_ws_dtos, cleared_ids, any_newer_remaining) =
                c.clear_channel_messages_up_to(channel_id, max_seq);
            if let Some(remaining) = c.channel_dtos.get(&channel_id).cloned() {
                web_idb_spawn_put_json_superseding(format!("ch_msgs:{channel_id}"), remaining);
            } else {
                web_idb_spawn_delete(format!("ch_msgs:{channel_id}"));
            }
            let pinned_vec = updated_pinned
                .map(|opt| vec![(channel_id, opt)])
                .unwrap_or_default();
            web_idb_apply_summary_delta(delta, pinned_vec, updated_ws_dtos);
            web_idb_spawn_scrub_cleared_channel(
                channel_id,
                max_seq,
                cleared_ids,
                any_newer_remaining,
            );
        }
    }
}
pub fn cache_channel_messages_dtos_and_items_at(
    channel_id: Uuid,
    #[allow(unused_variables)] dtos: Vec<MessageDto>,
    #[allow(unused_variables)] mapped: &[ChatMessageItem],
    seq: u64,
) {
    let sgen = current_session_generation();
    dual_target! {
        native => {
            if !dtos.is_empty() {
                upsert_native_messages(sgen, seq, channel_id, dtos);
            }
        },
        web => {
            if sgen == current_session_generation() && !mapped.is_empty() {
                let clean = mapped[mapped.len().saturating_sub(80)..].iter().filter(|m| !m.pending_outbox).cloned().collect();
                let merged_dtos = WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    c.insert_channel_messages(channel_id, clean, seq);
                    if !dtos.is_empty() {
                        c.upsert_channel_dtos(channel_id, dtos, seq)
                    } else {
                        None
                    }
                });
                if let Some(to_store) = merged_dtos {
                    web_idb_spawn_put_json(format!("ch_msgs:{channel_id}"), to_store);
                }
            }
        }
    }
}
pub fn upsert_confirmed_message_in_cache(
    channel_id: Uuid,
    #[allow(unused_variables)] dto: MessageDto,
    #[allow(unused_variables)] confirmed: ChatMessageItem,
    seq: u64,
) {
    let sgen = current_session_generation();
    dual_target! {
        native => {
            upsert_native_messages(sgen, seq, channel_id, vec![dto]);
        },
        web => {
            if sgen == current_session_generation() {
                let merged_dtos = WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    c.upsert_confirmed_message_if_cached(channel_id, confirmed, seq);
                    c.upsert_channel_dto_if_cached(channel_id, dto, seq)
                });
                if let Some(to_store) = merged_dtos {
                    web_idb_spawn_put_json(format!("ch_msgs:{channel_id}"), to_store);
                }
            }
        }
    }
}
pub fn cache_channel_messages_dtos_and_items(
    channel_id: Uuid,
    dtos: Vec<MessageDto>,
    mapped: &[ChatMessageItem],
) {
    cache_channel_messages_dtos_and_items_at(channel_id, dtos, mapped, next_cache_op_seq());
}
pub fn cache_channel_messages_dtos(
    channel_id: Uuid,
    dtos: Vec<MessageDto>,
    #[allow(unused_variables)] locale: oarchat_i18n::Locale,
) {
    if !dtos.is_empty() {
        let (sgen, seq) = (current_session_generation(), next_cache_op_seq());
        dual_target! {
            native => { upsert_native_messages(sgen, seq, channel_id, dtos); },
            web => {
                if sgen == current_session_generation() {
                    let now = Utc::now();
                    let clean = dtos[dtos.len().saturating_sub(80)..].iter().map(|d| message_from_dto_at(d, locale, now)).collect();
                    WEB_CACHE.with(|cell| cell.borrow_mut().insert_channel_messages(channel_id, clean, seq));
                }
            }
        }
    }
}
pub fn cache_channel_messages(channel_id: Uuid, items: Vec<ChatMessageItem>) {
    if !items.is_empty() {
        let seq = next_cache_op_seq();
        cache_write! {
            owner: None,
            native |db, io| {
                let prev_bodies: std::collections::HashMap<Uuid, serde_json::Value> = db
                    .list_channel_messages(channel_id, 200)
                    .unwrap_or_default()
                    .into_iter()
                    .map(|d| (d.id, d.body))
                    .collect();
                let dtos: Vec<_> = items
                    .into_iter()
                    .filter(|m| !m.pending_outbox)
                    .map(|m| {
                        let prev = prev_bodies.get(&m.id);
                        item_to_dto(channel_id, m, prev)
                    })
                    .collect();
                let _ = apply_native_messages_upsert(io, db, channel_id, &dtos, seq);
            },
            web |c| {
                let mut clean: Vec<_> = items.into_iter().filter(|m| !m.pending_outbox).collect();
                if clean.len() > 80 { clean = clean.split_off(clean.len() - 80); }
                c.insert_channel_messages(channel_id, clean, seq);
            }
        }
    }
}
compact_items! {
    fn outbox_to_item(
        store: ClientStore,
        e: OutboxEntry,
        now: chrono::DateTime<Utc>,
        existing: &[ChatMessageItem],
    ) -> ChatMessageItem {
        let date = oarchat_i18n::formatters::format_date_divider(store.locale.get_untracked(), e.created_at, now);
        let attachments = e.attachments.into_iter().map(|a| AttachmentItem {
            id: a.file_id, name: a.name, mime: a.mime, size_bytes: a.size.max(0) as u64, thumbhash: None, width: None, height: None,
        }).collect();
        let reply_to = e.reply_to_message_id.and_then(|rid| {
            existing
                .iter()
                .find(|m| m.id == rid)
                .map(crate::state::MessageQuoteItem::from_message)
        });
        let base = ChatMessageItem::new_base(
            e.client_msg_id, e.channel_id, store.current_user_id.get_untracked(),
            store.current_user_name.get_untracked(), e.text, e.created_at, date,
        );
        ChatMessageItem {
            client_key: Some(e.client_msg_id),
            parent_id: e.parent_id,
            sender_title: store.normalized_user_title_untracked(),
            sender_avatar_url: store.current_user_avatar_url.get_untracked(),
            reply_to,
            pending_outbox: true,
            attachments,
            ..base
        }
    }
    pub(crate) fn apply_hydrated_messages(store: ClientStore, channel_id: Uuid, cached_items: Vec<ChatMessageItem>, pending_entries: Vec<OutboxEntry>) {
        if cached_items.is_empty() && pending_entries.is_empty() { return; }
        let now = Utc::now();
        let mut to_prefetch: Vec<ChatMessageItem> = Vec::new();
        let mut hydrated_confirmed = false;
        let mut resolved_first_unread: Option<Uuid> = None;
        batch(|| {
            store.messages.update(|existing| {
                let has_confirmed = existing.iter().any(|m| m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox);
                let mut seen: HashSet<Uuid> = HashSet::with_capacity(existing.len().saturating_mul(2));
                for m in existing.iter() {
                    seen.insert(m.id);
                    if let Some(ck) = m.client_key {
                        seen.insert(ck);
                    }
                }
                let mut added = false;
                let cleared_before = store.channels.with_untracked(|chs| {
                    chs.iter()
                        .find(|c| c.id == channel_id)
                        .map_or(0, |c| c.cleared_before_seq)
                });
                if !has_confirmed {
                    for item in cached_items {
                        if (!item.pending_outbox && cleared_before > 0 && item.seq <= cleared_before)
                            || store.recently_deleted_message_ids.with(|d| {
                                d.contains(&item.id)
                                    || item.parent_id.is_some_and(|p| d.contains(&p))
                                    || item.client_key.is_some_and(|ck| d.contains(&ck))
                            })
                        {
                            continue;
                        }
                        let already = seen.contains(&item.id)
                            || item.client_key.is_some_and(|ck| seen.contains(&ck));
                        if !already {
                            seen.insert(item.id);
                            if let Some(ck) = item.client_key {
                                seen.insert(ck);
                            }
                            to_prefetch.push(item.clone());
                            existing.push(item);
                            added = true;
                            hydrated_confirmed = true;
                        }
                    }
                }
                for e in pending_entries {
                    if seen.insert(e.client_msg_id) {
                        let item = outbox_to_item(store, e, now, existing);
                        to_prefetch.push(item.clone());
                        existing.push(item);
                        added = true;
                    }
                }
                if added {
                    sort_msgs(existing);
                }
                if hydrated_confirmed
                    && store.active_channel_id.get_untracked() == channel_id
                    && store.first_unread_message_id.get_untracked().is_none()
                    && store.scroll_to_message_request.get_untracked().is_none()
                    && store.jump_context_loading.get_untracked().is_none()
                    && let Some((pending_cid, prev_read_seq)) =
                        store.pending_unread_read_seq.get_untracked()
                    && pending_cid == channel_id
                {
                    resolved_first_unread = existing
                        .iter()
                        .filter(|m| {
                            m.channel_id == channel_id
                                && m.parent_id.is_none()
                                && !m.pending_outbox
                                && m.seq > prev_read_seq
                        })
                        .min_by_key(|m| m.seq)
                        .map(|m| m.id);
                }
            });
            if hydrated_confirmed && store.active_channel_id.get_untracked() == channel_id {
                if let Some(unread_id) = resolved_first_unread {
                    store.first_unread_message_id.set(Some(unread_id));
                    store.pending_unread_read_seq.set(None);
                    store.channel_scroll_anchors.update(|m| {
                        m.remove(&channel_id);
                    });
                    store
                        .channel_open_seq
                        .set(store.channel_open_seq.get_untracked().wrapping_add(1));
                }
                store.history_loading.set(false);
            }
        });
        if !to_prefetch.is_empty() {
            crate::live_api::prefetch_messages_media(store, &to_prefetch);
        }
    }
    pub fn hydrate_deleted_tombstones(store: ClientStore) {
        let uid = store.current_user_id.get_untracked();
        cache_read! {
            store: store,
            uid: uid,
            native |db, guard| {
                let ids = db.list_deleted_message_ids().unwrap_or_default();
                drop(guard);
                ids
            },
            web |c| {
                c.deleted_message_ids.iter().copied().collect::<Vec<_>>()
            },
            then |ids| {
                if store.current_user_id.get_untracked() == uid && !ids.is_empty() {
                    store.recently_deleted_message_ids.with(|set| {
                        for id in ids {
                            set.insert(id);
                        }
                    });
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(me_uid) = uid {
            let sgen = current_session_generation();
            let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            spawn_app(async move {
                if !idb_ensure_owner(me_uid, &origin, false).await {
                    return;
                }
                let Some(raw) = idb_get_str("deleted_tombstones").await else {
                    return;
                };
                let Ok(ids) = serde_json::from_str::<Vec<Uuid>>(&raw) else {
                    return;
                };
                if ids.is_empty()
                    || current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != Some(me_uid)
                {
                    return;
                }
                WEB_CACHE.with(|cell| {
                    cell.borrow_mut().deleted_message_ids.extend(ids.iter().copied());
                });
                store.recently_deleted_message_ids.with(|set| {
                    for id in ids {
                        set.insert(id);
                    }
                });
            });
        }
    }
    pub fn hydrate_cached_channel_messages(store: ClientStore, channel_id: Uuid) {
        let uid = store.current_user_id.get_untracked();
        let req_seq = next_cache_op_seq();
        #[allow(unused_variables)]
        let locale = store.locale.get_untracked();
        cache_read! {
            store: store,
            uid: uid,
            native |db, guard| {
                let tombstones: HashSet<Uuid> = db
                    .list_deleted_message_ids()
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let dtos: Vec<MessageDto> = db
                    .list_channel_messages(channel_id, 60)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| {
                        !tombstones.contains(&m.id)
                            && !m.parent_id.is_some_and(|p| tombstones.contains(&p))
                    })
                    .collect();
                let outbox: Vec<OutboxEntry> = uid.map(|_| {
                    db.list_outbox_for_channel(channel_id).unwrap_or_default().into_iter().filter(|e| e.user_id == uid).collect()
                }).unwrap_or_default();
                drop(guard);
                let now = Utc::now();
                let tombstone_vec: Vec<Uuid> = tombstones.into_iter().collect();
                let mapped: Vec<ChatMessageItem> =
                    dtos.iter().map(|d| message_from_dto_at(d, locale, now)).collect();
                (mapped, outbox, tombstone_vec, dtos)
            },
            web |c| {
                let msgs: Vec<ChatMessageItem> = c
                    .channels
                    .get(&channel_id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| {
                        !c.deleted_message_ids.contains(&m.id)
                            && !m.parent_id.is_some_and(|p| c.deleted_message_ids.contains(&p))
                    })
                    .collect();
                let dtos: Vec<MessageDto> = c
                    .channel_dtos
                    .get(&channel_id)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|m| {
                        !c.deleted_message_ids.contains(&m.id)
                            && !m.parent_id.is_some_and(|p| c.deleted_message_ids.contains(&p))
                    })
                    .collect();
                let pending = c.outbox.iter().filter(|e| e.channel_id == channel_id && uid.is_some() && e.user_id == uid).cloned().collect::<Vec<_>>();
                let tombstone_vec: Vec<Uuid> = c.deleted_message_ids.iter().copied().collect();
                (msgs, pending, tombstone_vec, dtos)
            },
            then |quad| {
                if store.current_user_id.get_untracked() == uid
                    && store.active_channel_id.get_untracked() == channel_id
                    && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                {
                    if !quad.2.is_empty() {
                        store.recently_deleted_message_ids.with(|set| {
                            for id in quad.2 {
                                set.insert(id);
                            }
                        });
                    }
                    if !quad.3.is_empty() {
                        crate::live_api::hydrate_meeting_cards_from_dtos(store, &quad.3);
                    }
                    apply_hydrated_messages(store, channel_id, quad.0, quad.1);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(me_uid) = uid
            && !store.messages.with_untracked(|ms| {
                ms.iter().any(|m| {
                    m.channel_id == channel_id && m.parent_id.is_none() && !m.pending_outbox
                })
            })
        {
            let sgen = current_session_generation();
            let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            spawn_app(async move {
                if !idb_ensure_owner(me_uid, &origin, false).await {
                    return;
                }
                let tombstones: HashSet<Uuid> = idb_get_str("deleted_tombstones")
                    .await
                    .and_then(|r| serde_json::from_str::<Vec<Uuid>>(&r).ok())
                    .unwrap_or_default()
                    .into_iter()
                    .collect();
                let Some(raw) = idb_get_str(&format!("ch_msgs:{channel_id}")).await else {
                    return;
                };
                if current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != Some(me_uid)
                    || store.active_channel_id.get_untracked() != channel_id
                    || store
                        .channel_purge_seq
                        .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
                {
                    return;
                }
                let Ok(mut dtos) = serde_json::from_str::<Vec<MessageDto>>(&raw) else {
                    return;
                };
                if !tombstones.is_empty() {
                    dtos.retain(|m| {
                        !tombstones.contains(&m.id)
                            && !m.parent_id.is_some_and(|p| tombstones.contains(&p))
                    });
                    WEB_CACHE.with(|cell| {
                        cell.borrow_mut()
                            .deleted_message_ids
                            .extend(tombstones.iter().copied());
                    });
                    store.recently_deleted_message_ids.with(|set| {
                        for id in &tombstones {
                            set.insert(*id);
                        }
                    });
                }
                if dtos.is_empty() {
                    return;
                }
                let (dtos, items) =
                    crate::live_api::map_messages_off_engine(dtos, locale, true).await;
                if items.is_empty()
                    || current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != Some(me_uid)
                    || store.active_channel_id.get_untracked() != channel_id
                    || store
                        .channel_purge_seq
                        .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
                {
                    return;
                }
                crate::live_api::hydrate_meeting_cards_from_dtos(store, &dtos);
                WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    c.insert_channel_messages(channel_id, items.clone(), req_seq);
                    let _ = c.upsert_channel_dtos(channel_id, dtos, req_seq);
                });
                apply_hydrated_messages(store, channel_id, items, Vec::new());
            });
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn enqueue_outbox_entry(
        user_id: Option<Uuid>, client_msg_id: Uuid, channel_id: Uuid, parent_id: Option<Uuid>,
        text: String, attachments: Vec<AttachmentRequest>, mention_user_ids: Vec<Uuid>,
        reply_to_message_id: Option<Uuid>,
    ) {
        let seq = next_cache_op_seq();
        let entry = OutboxEntry {
            client_msg_id, user_id, channel_id, parent_id, text, attachments, mention_user_ids,
            reply_to_message_id, created_at: Utc::now(), attempts: 1,
        };
        cache_write! {
            owner: user_id,
            native |db, io| { let _ = apply_native_outbox_enqueue(io, db, &entry, seq); },
            web |c| {
                if !c.write_superseded(channel_id, seq) && !c.outbox.iter().any(|e| e.client_msg_id == client_msg_id) {
                    c.mark_live(channel_id, seq);
                    c.outbox.push(entry);
                }
            }
        }
    }
    async fn remove_outbox_entry_await(sgen: u64, client_msg_id: Uuid) {
        dual_target! {
            native => {
                let _ = nsh_core::prelude::blocking(move || {
                    let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                    if let Some(db) = native_store() && prepare_native_session_io(&mut io, &db, sgen, None, None, true) {
                        let _ = db.remove_outbox(client_msg_id);
                    }
                }).await;
            },
            web => {
                if sgen == current_session_generation() {
                    WEB_CACHE.with(|cell| cell.borrow_mut().outbox.retain(|e| e.client_msg_id != client_msg_id));
                }
            }
        }
    }
    pub fn remove_outbox_entry(client_msg_id: Uuid) {
        let sgen = current_session_generation();
        spawn_app(async move { remove_outbox_entry_await(sgen, client_msg_id).await });
    }
    async fn flush_one_outbox(
        store: ClientStore,
        sgen: u64,
        uid: Option<Uuid>,
        expected_origin: &str,
        entry: OutboxEntry,
    ) -> bool {
        let Some(active) = uid else { return false };
        if entry.user_id != Some(active) {
            remove_outbox_entry_await(sgen, entry.client_msg_id).await;
            return true;
        }
        if sgen != current_session_generation()
            || store.current_user_id.get() != uid
            || store.access_token.get().is_none()
            || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                != expected_origin
        {
            return false;
        }
        let path = match entry.parent_id {
            Some(pid) => format!("/v1/messages/{pid}/replies"),
            None => format!("/v1/channels/{}/messages", entry.channel_id),
        };
        let mention_all = crate::composer::contains_broadcast_mention(&entry.text);
        let req = SendMessageRequest {
            text: entry.text,
            attachments: (!entry.attachments.is_empty()).then_some(entry.attachments),
            blocks: None,
            mention_user_ids: entry.mention_user_ids,
            mention_all,
            reply_to_message_id: entry.reply_to_message_id,
            client_msg_id: Some(entry.client_msg_id),
            meeting: None,
            notebook_card: None,
            card: None,
            internal_only: false,
        };
        let req_seq = next_cache_op_seq();
        let ws_id = store.channels.with_untracked(|chs| {
            if chs.iter().any(|c| c.id == entry.channel_id) {
                store.active_workspace_id.get_untracked()
            } else {
                Uuid::nil()
            }
        });
        let body = serde_json::to_value(&req).unwrap_or_else(|_| json!({}));
        match crate::live_api_ext::authed_request_typed::<MessageDto>(store, "POST", &path, Some(body)).await {
            Ok(dto) => {
                remove_outbox_entry_await(sgen, entry.client_msg_id).await;
                if sgen != current_session_generation()
                    || store.current_user_id.get_untracked() != uid
                    || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        != expected_origin
                {
                    return false;
                }
                let ch_unpurged = store
                    .channel_purge_seq
                    .with(|m| m.get(&entry.channel_id).copied().unwrap_or(0) <= req_seq);
                if !ws_id.is_nil()
                    && store.active_workspace_id.get_untracked() == ws_id
                    && store.is_channel_live_and_unpurged(entry.channel_id, req_seq)
                {
                    apply_confirmed_outbox_delivery(
                        store,
                        entry.channel_id,
                        entry.parent_id,
                        entry.client_msg_id,
                        dto,
                        req_seq,
                    );
                } else if ch_unpurged && (ws_id.is_nil() || !store.is_workspace_revoked_since(ws_id, req_seq)) {
                    let confirmed = message_from_dto(&dto, store.locale.get_untracked());
                    upsert_confirmed_message_in_cache(entry.channel_id, dto, confirmed, req_seq);
                }
                true
            }
            Err(err) if err.is_retryable() => false,
            Err(err) => {
                remove_outbox_entry_await(sgen, entry.client_msg_id).await;
                if sgen != current_session_generation()
                    || store.current_user_id.get_untracked() != uid
                    || crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                        != expected_origin
                {
                    return false;
                }
                if store.messages.with_untracked(|msgs| {
                    msgs.iter().any(|m| m.id == entry.client_msg_id || m.client_key == Some(entry.client_msg_id))
                }) {
                    store.messages.update(|msgs| {
                        msgs.retain(|m| m.id != entry.client_msg_id && m.client_key != Some(entry.client_msg_id));
                        if let Some(pid) = entry.parent_id && let Some(root) = msgs.iter_mut().find(|m| m.id == pid) {
                            root.reply_count = root.reply_count.saturating_sub(1);
                        }
                    });
                }
                if err.code == "not_channel_member" {
                    crate::live_api::handle_not_channel_member_error(store, sgen, uid, ws_id, entry.channel_id, req_seq);
                }
                store.show_toast(api_error_text(store.locale.get_untracked(), &err.code, Some(&err.message)), OpsToastTone::Error);
                true
            }
        }
    }
    pub(crate) fn apply_confirmed_outbox_delivery(
        store: ClientStore,
        channel_id: Uuid,
        parent_id: Option<Uuid>,
        client_msg_id: Uuid,
        dto: MessageDto,
        req_seq: u64,
    ) {
        let confirmed = message_from_dto(&dto, store.locale.get_untracked());
        store.update_channel_preview_for_own_message(&confirmed);
        upsert_confirmed_message_in_cache(channel_id, dto, confirmed.clone(), req_seq);
        let is_open_reply =
            parent_id.is_some() && store.active_thread_root_id.get_untracked() == parent_id;
        if store.is_channel_cached_in_ram(channel_id) || is_open_reply {
            store.reconcile_confirmed_message(client_msg_id, confirmed, None);
        } else {
            let has_matching_pending = store.messages.with_untracked(|ms| {
                ms.iter()
                    .any(|m| m.id == client_msg_id || m.client_key == Some(client_msg_id))
            });
            if has_matching_pending {
                store.messages.update(|all| {
                    all.retain(|m| m.id != client_msg_id && m.client_key != Some(client_msg_id));
                });
            }
        }
    }
    pub fn flush_offline_outbox(store: ClientStore) {
        if !store.is_live_connected() || OUTBOX_FLUSH_IN_FLIGHT.compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst).is_err() {
            return;
        }
        let (sgen, uid, origin) = (
            current_session_generation(),
            store.current_user_id.get(),
            crate::state::normalize_api_origin(&store.api_base_url.get_untracked()),
        );
        spawn_app(async move {
            let _guard = OutboxFlushGuard;
            let expected_origin = origin.clone();
            let entries: Vec<OutboxEntry> = dual_target! {
                native => {
                    nsh_core::prelude::blocking(move || {
                        let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                        let Some(db) = native_store() else { return Vec::new() };
                        let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                        if !prepare_native_session_io(&mut io, &db, sgen, uid, origin_opt, false)
                            || (uid.is_none() && !matches!(db.get_preference(CACHE_OWNER_PREF_KEY), Ok(None)))
                        {
                            return Vec::new();
                        }
                        db.list_outbox().unwrap_or_default()
                    }).await.unwrap_or_default()
                },
                web => {
                    if sgen == current_session_generation() {
                        let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                        WEB_CACHE.with(|cell| {
                            let c = cell.borrow();
                            if c.matches_session(uid, origin_opt) { c.outbox.clone() } else { Vec::new() }
                        })
                    } else {
                        Vec::new()
                    }
                }
            };
            if sgen == current_session_generation()
                && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                    == expected_origin
            {
                let mut hit_retryable = false;
                for entry in entries {
                    if !flush_one_outbox(store, sgen, uid, &expected_origin, entry).await {
                        hit_retryable = true;
                        break;
                    }
                }
                if hit_retryable && store.is_live_connected_untracked() {
                    schedule_outbox_retry(store);
                }
            }
        });
    }
    pub fn schedule_outbox_retry(store: ClientStore) {
        static OUTBOX_RETRY_IN_FLIGHT: AtomicBool = AtomicBool::new(false);
        if !store.is_live_connected_untracked()
            || OUTBOX_RETRY_IN_FLIGHT
                .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                .is_err()
        {
            return;
        }
        let (sgen, uid, origin) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            crate::state::normalize_api_origin(&store.api_base_url.get_untracked()),
        );
        spawn_app(async move {
            struct RetryGuard;
            impl Drop for RetryGuard {
                fn drop(&mut self) {
                    OUTBOX_RETRY_IN_FLIGHT.store(false, Ordering::SeqCst);
                }
            }
            let _guard = RetryGuard;
            const BACKOFF_SECS: [u64; 6] = [2, 5, 10, 20, 30, 60];
            let mut attempt = 0usize;
            loop {
                let delay_secs = BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)];
                attempt = attempt.saturating_add(1);
                nsh_core::prelude::timer(std::time::Duration::from_secs(delay_secs)).await;
                if current_session_generation() != sgen || !store.is_live_connected_untracked() {
                    return;
                }
                let has_pending: bool = dual_target! {
                    native => {
                        let orig_for_check = origin.clone();
                        nsh_core::prelude::blocking(move || {
                            let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                            let Some(db) = native_store() else {
                                return false;
                            };
                            let origin_opt = (!orig_for_check.is_empty()).then_some(orig_for_check.as_str());
                            if !prepare_native_session_io(&mut io, &db, sgen, uid, origin_opt, false) {
                                return false;
                            }
                            db.count_outbox().unwrap_or(0) > 0
                        })
                        .await
                        .unwrap_or(false)
                    },
                    web => {
                        let _ = (uid, &origin);
                        WEB_CACHE.with(|cell| !cell.borrow().outbox.is_empty())
                    }
                };
                if !has_pending {
                    return;
                }
                flush_offline_outbox(store);
            }
        });
    }
    pub fn delete_cached_message(message_id: Uuid) {
        if message_id.is_nil() {
            return;
        }
        cache_write! {
            owner: None,
            native |db, io| {
                let _ = db.delete_message(message_id);
                scrub_message_from_native_summary_prefs(io, db, message_id);
            },
            web |c| {
                let (delta, updated_pinned, updated_ws_dtos, deleted_root_seqs) =
                    c.delete_message(message_id);
                let mut affected_chs = Vec::new();
                for (cid, dtos) in c.channel_dtos.iter_mut() {
                    let before = dtos.len();
                    dtos.retain(|d| d.id != message_id && d.parent_id != Some(message_id));
                    if dtos.len() != before {
                        affected_chs.push((*cid, dtos.clone()));
                    }
                }
                for (cid, dtos) in affected_chs {
                    web_idb_spawn_put_json_superseding(format!("ch_msgs:{cid}"), dtos);
                }
                web_idb_spawn_delete(format!("thread_replies:{message_id}"));
                let tombstones: Vec<Uuid> = c.deleted_message_ids.iter().copied().collect();
                web_idb_spawn_put_json("deleted_tombstones".to_string(), tombstones);
                web_idb_apply_summary_delta(delta, updated_pinned, updated_ws_dtos);
                web_idb_spawn_scrub_deleted_message(message_id, deleted_root_seqs);
            }
        }
    }
    pub fn persist_link_preview_metadata(mut rec: PersistedLinkPreviewRecord) {
        // Only persist backend-proxied relative image paths (L41): never store arbitrary
        // third-party http(s):// image URLs or protocol-relative `//` paths.
        rec.remote_image_path = rec
            .remote_image_path
            .filter(|ri| ri.starts_with('/') && !ri.starts_with("//"));
        if rec.url.trim().is_empty()
            || (rec.title.trim().is_empty()
                && rec.description.trim().is_empty()
                && rec.remote_image_path.is_none())
        {
            return;
        }
        let now_ts = Utc::now().timestamp();
        cache_write! {
            owner: None,
            native |db| {
                let existing = db.get_preference(LINK_PREVIEWS_CACHE_PREF_KEY).ok().flatten();
                let mut list = decode_persisted_link_previews(existing.as_deref(), now_ts);
                upsert_persisted_link_preview_vec(&mut list, rec, now_ts);
                if let Ok(encoded) = serde_json::to_string(&list) {
                    let _ = db.set_preference(LINK_PREVIEWS_CACHE_PREF_KEY, &encoded);
                }
            },
            web |c| {
                upsert_persisted_link_preview_vec(&mut c.link_previews, rec, now_ts);
                web_idb_spawn_put_json("link_previews".to_string(), c.link_previews.clone());
            }
        }
    }
    pub fn hydrate_cached_link_previews(store: ClientStore) {
        let uid = store.current_user_id.get_untracked();
        if uid.is_none() && !store.is_live_connected_untracked() {
            return;
        }
        let cgen = store.current_cache_generation();
        let now_ts = Utc::now().timestamp();
        cache_read! {
            store: store,
            uid: uid,
            native |db, _g| {
                let raw = db.get_preference(LINK_PREVIEWS_CACHE_PREF_KEY).ok().flatten();
                decode_persisted_link_previews(raw.as_deref(), now_ts)
            },
            web |c| {
                let min_ts = now_ts - LINK_PREVIEW_DISK_TTL_SECS;
                c.link_previews
                    .iter()
                    .filter(|r| r.cached_at_ts >= min_ts)
                    .cloned()
                    .collect::<Vec<_>>()
            },
            then |records| {
                if records.is_empty()
                    || store.current_user_id.get_untracked() != uid
                    || store.current_cache_generation() != cgen
                {
                    return;
                }
                batch(|| {
                    for rec in records {
                        if store.link_previews.contains_key_untracked(&rec.url) {
                            continue;
                        }
                        let mut external_img: Option<String> = None;
                        let mut has_relative_img = false;
                        if let Some(ref raw_img) = rec.remote_image_path {
                            // Strictly enforce L41 allowlist on hydrated cache entries as well:
                            // only backend-proxied relative paths or validated raster data URIs.
                            if raw_img.starts_with('/') && !raw_img.starts_with("//") {
                                has_relative_img = true;
                                store.link_preview_remote_images.with(|m| {
                                    m.insert(rec.url.clone(), raw_img.clone());
                                });
                            } else if crate::live_api_ext::is_safe_raster_data_uri(raw_img) {
                                external_img = Some(raw_img.clone());
                            }
                        }
                        if let Some(ref raw_av) = rec.remote_avatar_path
                            && raw_av.starts_with('/')
                            && !raw_av.starts_with("//")
                        {
                            store.link_preview_remote_avatars.with(|m| {
                                m.insert(rec.url.clone(), raw_av.clone());
                            });
                        }
                        if rec.title.trim().is_empty()
                            && rec.description.trim().is_empty()
                            && external_img.is_none()
                            && !has_relative_img
                        {
                            continue;
                        }
                        let backing = external_img.as_ref().map_or(0, String::len);
                        store.insert_link_preview_with_bytes(
                            LinkPreviewItem {
                                url: rec.url,
                                title: rec.title,
                                description: rec.description,
                                site_name: rec.site_name,
                                host: rec.host,
                                provider: rec.provider,
                                image_url: external_img,
                                image_width: None,
                                image_height: None,
                                image_kind: rec.image_kind,
                                avatar_url: None,
                            },
                            backing,
                        );
                    }
                });
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(me_uid) = uid {
            let sgen = current_session_generation();
            let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            spawn_app(async move {
                if !idb_ensure_owner(me_uid, &origin, false).await {
                    return;
                }
                let Some(raw) = idb_get_str("link_previews").await else {
                    return;
                };
                let min_ts = now_ts - LINK_PREVIEW_DISK_TTL_SECS;
                let records: Vec<PersistedLinkPreviewRecord> =
                    serde_json::from_str::<Vec<PersistedLinkPreviewRecord>>(&raw)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|r| !r.url.is_empty() && r.cached_at_ts >= min_ts)
                        .collect();
                if records.is_empty()
                    || current_session_generation() != sgen
                    || store.current_user_id.get_untracked() != Some(me_uid)
                    || store.current_cache_generation() != cgen
                {
                    return;
                }
                WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    for rec in &records {
                        upsert_persisted_link_preview_vec(&mut c.link_previews, rec.clone(), now_ts);
                    }
                });
                batch(|| {
                    for rec in records {
                        if store.link_previews.contains_key_untracked(&rec.url) {
                            continue;
                        }
                        let mut external_img: Option<String> = None;
                        let mut has_relative_img = false;
                        if let Some(ref raw_img) = rec.remote_image_path {
                            if raw_img.starts_with('/') && !raw_img.starts_with("//") {
                                has_relative_img = true;
                                store.link_preview_remote_images.with(|m| {
                                    m.insert(rec.url.clone(), raw_img.clone());
                                });
                            } else if crate::live_api_ext::is_safe_raster_data_uri(raw_img) {
                                external_img = Some(raw_img.clone());
                            }
                        }
                        if let Some(ref raw_av) = rec.remote_avatar_path
                            && raw_av.starts_with('/')
                            && !raw_av.starts_with("//")
                        {
                            store.link_preview_remote_avatars.with(|m| {
                                m.insert(rec.url.clone(), raw_av.clone());
                            });
                        }
                        if rec.title.trim().is_empty()
                            && rec.description.trim().is_empty()
                            && external_img.is_none()
                            && !has_relative_img
                        {
                            continue;
                        }
                        let backing = external_img.as_ref().map_or(0, String::len);
                        store.insert_link_preview_with_bytes(
                            LinkPreviewItem {
                                url: rec.url,
                                title: rec.title,
                                description: rec.description,
                                site_name: rec.site_name,
                                host: rec.host,
                                provider: rec.provider,
                                image_url: external_img,
                                image_width: None,
                                image_height: None,
                                image_kind: rec.image_kind,
                                avatar_url: None,
                            },
                            backing,
                        );
                    }
                });
            });
        }
    }
    pub fn persist_local_draft(channel_id: Uuid, text: String, mentions: Vec<DraftMention>) {
        let seq = next_cache_op_seq();
        let rec = (!text.trim().is_empty()).then(|| LocalDraftRecord {
            channel_id, owner_user_id: None, text, mentions: draft_mentions_to_dtos(&mentions), updated_at: Utc::now(),
        });
        cache_write! {
            owner: None,
            native |db, io| { let _ = apply_native_draft_write(io, db, channel_id, rec.as_ref(), seq); },
            web |c| {
                if !c.write_superseded(channel_id, seq) {
                    match rec {
                        Some(mut r) => {
                            c.mark_live(channel_id, seq);
                            if r.owner_user_id.is_none() {
                                r.owner_user_id = c.owner_user_id;
                            }
                            web_idb_spawn_put_json(format!("draft:{channel_id}"), r.clone());
                            c.drafts.insert(channel_id, r);
                        }
                        None => {
                            c.drafts.remove(&channel_id);
                            web_idb_spawn_delete(format!("draft:{channel_id}"));
                        }
                    }
                }
            }
        }
    }
    fn apply_hydrated_draft(store: ClientStore, channel_id: Uuid, draft: LocalDraftRecord, mark_known: bool) {
        if !store.composer_draft.with_untracked(String::is_empty) { return; }
        if mark_known { store.known_nonempty_draft_channels.with(|s| { s.insert(channel_id); }); }
        store.draft_dirty.replace(false);
        store.sync_channel_draft_preview(channel_id, &draft.text, draft.updated_at);
        batch(|| {
            store.composer_draft.set(draft.text);
            store.composer_mentions.set(draft_mentions_from_dtos(&draft.mentions));
        });
    }
    pub fn load_local_draft(store: ClientStore, channel_id: Uuid) {
        if store.local_demo_active.get_untracked() {
            return;
        }
        let uid = store.current_user_id.get_untracked();
        if uid.is_none() && !store.is_live_connected_untracked() { return; }
        let req_seq = next_cache_op_seq();
        cache_read! {
            store: store,
            uid: uid,
            native |db, _g| {
                db.load_draft(channel_id)
                    .ok()
                    .flatten()
                    .filter(|d| uid.is_none_or(|u| d.owner_user_id == Some(u)))
            },
            web |c| {
                c.drafts
                    .get(&channel_id)
                    .cloned()
                    .filter(|d| uid.is_none_or(|u| d.owner_user_id == Some(u)))
            },
            then |loaded| {
                if store.active_channel_id.get() == channel_id
                    && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                    && let Some(draft) = loaded
                {
                    apply_hydrated_draft(store, channel_id, draft, true);
                }
            }
        }
        #[cfg(target_arch = "wasm32")]
        if let Some(me_uid) = uid
            && store.composer_draft.with_untracked(String::is_empty)
        {
            let sgen = current_session_generation();
            let origin = crate::state::normalize_api_origin(&store.api_base_url.get_untracked());
            spawn_app(async move {
                if !idb_ensure_owner(me_uid, &origin, false).await {
                    return;
                }
                let Some(raw) = idb_get_str(&format!("draft:{channel_id}")).await else {
                    return;
                };
                let Ok(draft) = serde_json::from_str::<LocalDraftRecord>(&raw) else {
                    return;
                };
                if draft.owner_user_id != Some(me_uid)
                    || current_session_generation() != sgen
                    || store.active_channel_id.get_untracked() != channel_id
                    || store
                        .channel_purge_seq
                        .with(|m| m.get(&channel_id).copied().unwrap_or(0) > req_seq)
                {
                    return;
                }
                WEB_CACHE.with(|cell| {
                    cell.borrow_mut().drafts.insert(channel_id, draft.clone());
                });
                apply_hydrated_draft(store, channel_id, draft, true);
            });
        }
    }
    pub fn seed_remote_drafts_if_absent_at(store: ClientStore, drafts: Vec<DraftDto>, seq: u64) {
        let owner_uid = store.current_user_id.get_untracked();
        let recs: Vec<LocalDraftRecord> = drafts.into_iter()
            .filter(|d| {
                d.thread_id.is_none()
                    && !d.text.trim().is_empty()
                    && store.channel_purge_seq.with(|m| m.get(&d.channel_id).copied().unwrap_or(0) <= seq)
            })
            .map(|d| LocalDraftRecord { channel_id: d.channel_id, owner_user_id: owner_uid, text: d.text, mentions: d.mentions, updated_at: d.updated_at })
            .collect();
        if recs.is_empty() { return; }
        store.known_nonempty_draft_channels.with(|s| s.extend(recs.iter().map(|r| r.channel_id)));
        store.channel_drafts.update(|map| {
            for r in &recs {
                map.entry(r.channel_id).or_insert_with(|| crate::state::ChannelDraftPreview {
                    text: r.text.clone(),
                    updated_at: r.updated_at,
                });
            }
        });
        let (sgen, uid, active_cid, origin) = (
            current_session_generation(),
            store.current_user_id.get_untracked(),
            store.active_channel_id.get_untracked(),
            crate::state::normalize_api_origin(&store.api_base_url.get_untracked()),
        );
        dual_target! {
            native => {
                let expected_origin = origin.clone();
                spawn_app(async move {
                    let active_draft = nsh_core::prelude::blocking(move || {
                        let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                        let db = native_store()?;
                        let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                        prepare_native_session_io(&mut io, &db, sgen, uid, origin_opt, true).then_some(())?;
                        let filtered: Vec<LocalDraftRecord> = recs
                            .into_iter()
                            .filter(|r| !is_channel_write_superseded(&io, r.channel_id, seq))
                            .collect();
                        if filtered.is_empty() { return None; }
                        for r in &filtered { mark_channel_live(&mut io, r.channel_id, seq); }
                        let ins = db.seed_drafts_if_absent(&filtered).unwrap_or_default();
                        ins.contains(&active_cid).then(|| filtered.into_iter().find(|r| r.channel_id == active_cid)).flatten()
                    }).await.ok().flatten();
                    if sgen == current_session_generation()
                        && crate::state::normalize_api_origin(&store.api_base_url.get_untracked())
                            == expected_origin
                        && store.active_channel_id.get_untracked() == active_cid
                        && store.channel_purge_seq.with(|m| m.get(&active_cid).copied().unwrap_or(0) <= seq)
                        && let Some(d) = active_draft
                    {
                        apply_hydrated_draft(store, active_cid, d, false);
                    }
                });
            },
            web => {
                if sgen == current_session_generation() {
                    let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                    let candidates: Vec<LocalDraftRecord> = WEB_CACHE.with(|cell| {
                        let c = cell.borrow();
                        if !c.matches_session(uid, origin_opt) {
                            return Vec::new();
                        }
                        recs.into_iter()
                            .filter(|rec| {
                                !c.write_superseded(rec.channel_id, seq)
                                    && !c.drafts.contains_key(&rec.channel_id)
                            })
                            .collect()
                    });
                    if candidates.is_empty() {
                        return;
                    }
                    if let Some(me_uid) = uid && !origin.is_empty() {
                        let expected_origin = origin.clone();
                        spawn_app(async move {
                            if !idb_ensure_owner(me_uid, &origin, true).await {
                                return;
                            }
                            for rec in candidates {
                                let existing_idb = idb_get_str(&format!("draft:{}", rec.channel_id))
                                    .await
                                    .and_then(|raw| serde_json::from_str::<LocalDraftRecord>(&raw).ok())
                                    .filter(|d| d.owner_user_id == Some(me_uid));
                                if current_session_generation() != sgen
                                    || store.current_user_id.get_untracked() != Some(me_uid)
                                    || crate::state::normalize_api_origin(
                                        &store.api_base_url.get_untracked(),
                                    ) != expected_origin
                                {
                                    return;
                                }
                                if let Some(local_rec) = existing_idb {
                                    WEB_CACHE.with(|cell| {
                                        let mut c = cell.borrow_mut();
                                        if !c.write_superseded(local_rec.channel_id, seq) {
                                            c.drafts.entry(local_rec.channel_id).or_insert(local_rec);
                                        }
                                    });
                                    continue;
                                }
                                let inserted = WEB_CACHE.with(|cell| {
                                    let mut c = cell.borrow_mut();
                                    if c.write_superseded(rec.channel_id, seq)
                                        || c.drafts.contains_key(&rec.channel_id)
                                    {
                                        return false;
                                    }
                                    c.mark_live(rec.channel_id, seq);
                                    c.drafts.insert(rec.channel_id, rec.clone());
                                    true
                                });
                                if inserted {
                                    web_idb_spawn_put_json(
                                        format!("draft:{}", rec.channel_id),
                                        rec.clone(),
                                    );
                                    if rec.channel_id == active_cid
                                        && store.active_channel_id.get_untracked() == active_cid
                                        && store.channel_purge_seq.with(|m| {
                                            m.get(&active_cid).copied().unwrap_or(0) <= seq
                                        })
                                    {
                                        apply_hydrated_draft(store, active_cid, rec, false);
                                    }
                                }
                            }
                        });
                    } else {
                        let seeded = WEB_CACHE.with(|cell| {
                            let mut c = cell.borrow_mut();
                            let mut active = None;
                            for rec in candidates {
                                if c.write_superseded(rec.channel_id, seq) {
                                    continue;
                                }
                                c.mark_live(rec.channel_id, seq);
                                c.drafts.entry(rec.channel_id).or_insert_with(|| {
                                    if rec.channel_id == active_cid {
                                        active = Some(rec.clone());
                                    }
                                    rec
                                });
                            }
                            active
                        });
                        if store.active_channel_id.get_untracked() == active_cid
                            && let Some(d) = seeded
                        {
                            apply_hydrated_draft(store, active_cid, d, false);
                        }
                    }
                }
            }
        }
    }
    pub fn seed_remote_drafts_if_absent(store: ClientStore, drafts: Vec<DraftDto>) {
        seed_remote_drafts_if_absent_at(store, drafts, next_cache_op_seq());
    }
    pub fn has_unsynced_credential_write() -> bool {
        dual_target! {
            native => { UNSYNCED_CRED_WRITE_MEM.load(Ordering::SeqCst) },
            web => { false }
        }
    }
    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn set_unsynced_credential_write_for_test(dirty: bool) {
        UNSYNCED_CRED_WRITE_MEM.store(dirty, Ordering::SeqCst);
    }
    pub fn clear_unsynced_credential_write_marker() {
        dual_target! {
            native => {
                UNSYNCED_CRED_WRITE_MEM.store(false, Ordering::SeqCst);
                spawn_app(async move {
                    let _ = nsh_core::prelude::blocking(|| {
                        let _st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        persist_unsynced_cred_marker(false);
                    })
                    .await;
                });
            },
            web => {}
        }
    }
    const PENDING_REFRESH_ATTEMPT_KEY: &str = "oarchat.auth.pending_refresh_attempt.v1";

    fn refresh_token_sha256_hex(refresh_token: &str) -> String {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(refresh_token.trim().as_bytes());
        let mut out = String::with_capacity(64);
        for b in digest {
            use std::fmt::Write as _;
            let _ = write!(&mut out, "{b:02x}");
        }
        out
    }

    /// Returns a durable idempotency `attempt_id` bound to `sha256(refresh_token)`.
    ///
    /// Persisted in `Storage` BEFORE issuing `POST /v1/auth/refresh` (storing ONLY
    /// the SHA-256 hash and UUID, never the raw token) and cleared ONLY AFTER the
    /// rotated refresh token is durably committed to OS Keychain/KeyStore. If a
    /// mobile network drop, timeout, background suspension, or app update kills the
    /// process mid-refresh, the next retry or post-update boot replays the EXACT
    /// same `attempt_id`, allowing the backend's 24-hour encrypted idempotency cache
    /// to return the rotated token safely instead of triggering `ReuseDetected`.
    pub fn get_or_create_refresh_attempt_id(refresh_token: &str) -> String {
        let rt_hash = refresh_token_sha256_hex(refresh_token);
        if let Some(raw) = nsh_core::storage::Storage::get_item(PENDING_REFRESH_ATTEMPT_KEY)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && val.get("rt_hash").and_then(serde_json::Value::as_str) == Some(rt_hash.as_str())
            && let Some(existing) = val
                .get("attempt_id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty() && s.len() <= 128)
        {
            return existing.to_string();
        }
        let fresh = Uuid::new_v4().to_string();
        let payload = serde_json::json!({
            "rt_hash": rt_hash,
            "attempt_id": fresh,
        });
        let _ = nsh_core::storage::Storage::set_item(
            PENDING_REFRESH_ATTEMPT_KEY,
            payload.to_string(),
        );
        fresh
    }

    /// Clears the persisted pending refresh `attempt_id` unconditionally (logout / full wipe).
    pub fn clear_refresh_attempt_id() {
        nsh_core::storage::Storage::remove_item(PENDING_REFRESH_ATTEMPT_KEY);
    }

    /// Clears `PENDING_REFRESH_ATTEMPT_KEY` after `saved_refresh_token` has been durably
    /// committed to OS Keychain/KeyStore, UNLESS a newer in-flight refresh is already
    /// rotating `saved_refresh_token` itself (`stored.rt_hash == sha256(saved_refresh_token)`).
    /// Prevents a delayed dirty-credential retry from wiping the next refresh's idempotency key.
    pub fn clear_refresh_attempt_id_for_committed_token(saved_refresh_token: &str) {
        let saved_hash = refresh_token_sha256_hex(saved_refresh_token);
        if let Some(raw) = nsh_core::storage::Storage::get_item(PENDING_REFRESH_ATTEMPT_KEY)
            && let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw)
            && val.get("rt_hash").and_then(serde_json::Value::as_str) == Some(saved_hash.as_str())
        {
            return;
        }
        nsh_core::storage::Storage::remove_item(PENDING_REFRESH_ATTEMPT_KEY);
    }

    /// Persists rotated credentials to the OS Keychain/KeyStore and awaits completion,
    /// returning `true` iff the write committed durably for `sgen`. On failure, keeps
    /// `dirty_creds` + retry backoff + `pending_refresh_attempt` intact so a subsequent
    /// retry or post-update boot can recover via backend idempotency replay.
    #[inline]
    fn ensure_credential_test_isolation() {
        #[cfg(test)]
        oarchat_nshm::enable_in_memory_credential_test_mode();
    }

    pub async fn save_credentials_and_wait(
        sgen: u64,
        creds: oarchat_core::StoredCredentials,
    ) -> bool {
        ensure_credential_test_isolation();
        let saved_rt = creds.refresh_token.clone();
        dual_target! {
            native => {
                let (saved, needs_retry) = nsh_core::prelude::blocking(move || {
                    let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                    if sgen >= st.last_applied_gen && sgen == current_session_generation() {
                        st.last_applied_gen = sgen;
                        st.last_saved_gen = sgen;
                        match oarchat_nshm::global_credential_store().save(&creds) {
                            Ok(()) => {
                                st.dirty_creds = None;
                                persist_unsynced_cred_marker(false);
                                (true, false)
                            }
                            Err(_) => {
                                st.dirty_creds = Some((sgen, creds));
                                persist_unsynced_cred_marker(true);
                                if !st.retry_scheduled {
                                    st.retry_scheduled = true;
                                    (false, true)
                                } else {
                                    (false, false)
                                }
                            }
                        }
                    } else {
                        (false, false)
                    }
                })
                .await
                .unwrap_or((false, false));
                if saved {
                    clear_refresh_attempt_id_for_committed_token(&saved_rt);
                } else if needs_retry {
                    retry_dirty_credentials_async(sgen);
                }
                saved
            },
            web => {
                if sgen == current_session_generation() {
                    let ok = oarchat_nshm::global_credential_store().save(&creds).is_ok();
                    if ok {
                        clear_refresh_attempt_id_for_committed_token(&saved_rt);
                    }
                    ok
                } else {
                    false
                }
            }
        }
    }

    pub fn save_credentials_async(creds: oarchat_core::StoredCredentials) {
        ensure_credential_test_isolation();
        let sgen = current_session_generation();
        dual_target! {
            native => {
                spawn_app(async move {
                    let _ = save_credentials_and_wait(sgen, creds).await;
                });
            },
            web => {
                if sgen == current_session_generation() {
                    let saved_rt = creds.refresh_token.clone();
                    let _ = oarchat_nshm::global_credential_store().save(&creds);
                    clear_refresh_attempt_id_for_committed_token(&saved_rt);
                }
            }
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    fn retry_dirty_credentials_async(sgen: u64) {
        spawn_app(async move {
            const BACKOFF_SECS: [u64; 5] = [1, 2, 5, 10, 30];
            let mut attempt = 0usize;
            loop {
                let delay_secs = BACKOFF_SECS[attempt.min(BACKOFF_SECS.len() - 1)];
                attempt = attempt.saturating_add(1);
                nsh_core::prelude::timer(std::time::Duration::from_secs(delay_secs)).await;
                let (done, saved_rt) = nsh_core::prelude::blocking(move || {
                    let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                    if current_session_generation() != sgen {
                        st.dirty_creds = None;
                        st.retry_scheduled = false;
                        return (true, None);
                    }
                    let Some((dirty_gen, creds)) = st.dirty_creds.clone() else {
                        st.retry_scheduled = false;
                        return (true, None);
                    };
                    if dirty_gen != sgen {
                        st.retry_scheduled = false;
                        return (true, None);
                    }
                    if oarchat_nshm::global_credential_store().save(&creds).is_ok() {
                        st.dirty_creds = None;
                        st.retry_scheduled = false;
                        persist_unsynced_cred_marker(false);
                        (true, Some(creds.refresh_token))
                    } else {
                        (false, None)
                    }
                })
                .await
                .unwrap_or((true, None));
                if let Some(rt) = saved_rt {
                    clear_refresh_attempt_id_for_committed_token(&rt);
                }
                if done {
                    return;
                }
            }
        });
    }
    pub fn checkpoint_wal_background() {
        dual_target! {
            native => {
                if cfg!(test) {
                    return;
                }
                spawn_app(async move {
                    let _ = nsh_core::prelude::blocking(|| {
                        let _io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                        if let Some(db) = native_store() {
                            let _ = db.checkpoint_wal(false);
                        }
                    })
                    .await;
                });
            },
            web => {}
        }
    }
    /// Flushes any dirty credentials to the OS Keychain and checkpoints SQLite WAL
    /// (`PRAGMA wal_checkpoint(TRUNCATE)`) before an in-place auto-update restart so
    /// zero cached state, drafts, or outbox entries can be lost across relaunch.
    pub async fn flush_for_app_restart_async() {
        ensure_credential_test_isolation();
        dual_target! {
            native => {
                let sgen = current_session_generation();
                let saved_rt = nsh_core::prelude::blocking(move || {
                    let mut saved = None;
                    {
                        let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        if let Some((dirty_gen, creds)) = st.dirty_creds.clone()
                            && dirty_gen == sgen
                            && current_session_generation() == sgen
                            && oarchat_nshm::global_credential_store().save(&creds).is_ok()
                        {
                            st.dirty_creds = None;
                            persist_unsynced_cred_marker(false);
                            saved = Some(creds.refresh_token);
                        }
                    }
                    let _io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                    if let Some(db) = native_store() {
                        let _ = db.checkpoint_wal(true);
                    }
                    saved
                })
                .await
                .unwrap_or(None);
                if let Some(rt) = saved_rt {
                    clear_refresh_attempt_id_for_committed_token(&rt);
                }
            },
            web => {}
        }
    }
    pub fn flush_pending_credential_save_if_needed() {
        ensure_credential_test_isolation();
        dual_target! {
            native => {
                let sgen = current_session_generation();
                spawn_app(async move {
                    let saved_rt = nsh_core::prelude::blocking(move || {
                        let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        let (dirty_gen, creds) = st.dirty_creds.clone()?;
                        if dirty_gen != sgen || current_session_generation() != sgen {
                            if dirty_gen < current_session_generation() {
                                st.dirty_creds = None;
                            }
                            return None;
                        }
                        if oarchat_nshm::global_credential_store().save(&creds).is_ok() {
                            st.dirty_creds = None;
                            persist_unsynced_cred_marker(false);
                            Some(creds.refresh_token)
                        } else {
                            None
                        }
                    })
                    .await
                    .unwrap_or(None);
                    if let Some(rt) = saved_rt {
                        clear_refresh_attempt_id_for_committed_token(&rt);
                    }
                });
            },
            web => {}
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_credentials_serialized() -> (bool, Result<Option<oarchat_core::StoredCredentials>, ()>) {
        ensure_credential_test_isolation();
        let _guard = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
        if let Some(db) = native_store()
            && db_pref(&*db, KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY).as_deref() == Some("1")
        {
            UNSYNCED_CRED_WRITE_MEM.store(true, Ordering::SeqCst);
        }
        let cs = oarchat_nshm::global_credential_store();
        let persistent = cs.is_persistent();
        match cs.load() {
            Ok(opt) => (persistent, Ok(opt)),
            Err(_) => (persistent, Err(())),
        }
    }
    pub fn clear_credentials_async() {
        ensure_credential_test_isolation();
        clear_refresh_attempt_id();
        let sgen = current_session_generation();
        dual_target! {
            native => {
                spawn_app(async move {
                    let _ = nsh_core::prelude::blocking(move || {
                        let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        // Always execute clear unless a strictly newer save already committed (L33).
                        if sgen >= st.last_saved_gen {
                            st.last_applied_gen = st.last_applied_gen.max(sgen);
                            st.dirty_creds = None;
                            persist_unsynced_cred_marker(false);
                            if oarchat_nshm::global_credential_store().clear().is_err() {
                                // Retry once immediately on transient keychain lock/error.
                                let _ = oarchat_nshm::global_credential_store().clear();
                            }
                        }
                    }).await;
                });
            },
            web => {
                let _ = sgen;
                let _ = oarchat_nshm::global_credential_store().clear();
            }
        }
    }
    pub async fn clear_credentials_and_wait(sgen: u64) -> bool {
        ensure_credential_test_isolation();
        clear_refresh_attempt_id();
        dual_target! {
            native => {
                nsh_core::prelude::blocking(move || {
                    let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                    if sgen >= st.last_saved_gen && current_session_generation() == sgen {
                        st.last_applied_gen = st.last_applied_gen.max(sgen);
                        st.dirty_creds = None;
                        persist_unsynced_cred_marker(false);
                        oarchat_nshm::global_credential_store().clear().is_ok()
                            || oarchat_nshm::global_credential_store().clear().is_ok()
                    } else {
                        true
                    }
                })
                .await
                .unwrap_or(false)
            },
            web => {
                if current_session_generation() == sgen {
                    oarchat_nshm::global_credential_store().clear().is_ok()
                } else {
                    true
                }
            }
        }
    }
    pub fn save_notebook_vault_async(
        user_id: Uuid,
        vault: oarchat_protocol::notebook::NotebookVaultDto,
    ) {
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, Some(user_id), move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq
                        || io.notebook_vault_seq.get(&user_id).copied().unwrap_or(0) > seq
                    {
                        return;
                    }
                    io.notebook_vault_seq.insert(user_id, seq);
                    let _ = db.save_notebook_vault(user_id, &vault);
                });
            },
            web => {
                let _ = seq;
                if sgen == current_session_generation() {
                    web_idb_spawn_put_json(format!("nb_vault.{user_id}"), vault);
                }
            }
        }
    }

    pub fn upsert_notebook_notes_async(notes: Vec<oarchat_protocol::notebook::NotebookNoteDto>) {
        if notes.is_empty() {
            return;
        }
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq {
                        return;
                    }
                    let surviving: Vec<_> = notes
                        .into_iter()
                        .filter(|n| {
                            io.notebook_ws_notes_replace_seq
                                .get(&n.workspace_id)
                                .copied()
                                .unwrap_or(0)
                                <= seq
                                && io.notebook_note_seq.get(&n.id).copied().unwrap_or(0) <= seq
                        })
                        .collect();
                    if surviving.is_empty() {
                        return;
                    }
                    for n in &surviving {
                        io.notebook_note_seq.insert(n.id, seq);
                        let ws_slot = io
                            .notebook_ws_notes_latest_seq
                            .entry(n.workspace_id)
                            .or_insert(0);
                        *ws_slot = (*ws_slot).max(seq);
                    }
                    let _ = db.upsert_notebook_notes(&surviving);
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                let mut need_idb_merge: Vec<(Uuid, u64, u64)> = Vec::new();
                let mut immediate_puts: Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookNoteDto>)> =
                    Vec::new();
                WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    let touched = merge_notebook_notes_in_map(
                        &mut c.notebook_notes,
                        &mut c.notebook_deleted_notes,
                        notes,
                    );
                    for (ws, list) in touched {
                        if c.notebook_notes_loaded.contains(&ws) {
                            immediate_puts.push((ws, list));
                        } else {
                            let rgen = c.notebook_notes_replace_gen.get(&ws).copied().unwrap_or(0);
                            need_idb_merge.push((ws, c.notebook_clear_gen, rgen));
                        }
                    }
                });
                for (ws, list) in immediate_puts {
                    web_idb_spawn_put_json(format!("nb_notes.{ws}"), list);
                }
                for (ws, start_clear_gen, start_rgen) in need_idb_merge {
                    spawn_app(async move {
                        let Some((uid, origin)) = WEB_OWNER_PAIR.with(|c| c.borrow().clone())
                        else {
                            return;
                        };
                        if !idb_ensure_owner(uid, &origin, true).await {
                            return;
                        }
                        let existing: Vec<oarchat_protocol::notebook::NotebookNoteDto> =
                            idb_get_str(&format!("nb_notes.{ws}"))
                                .await
                                .and_then(|raw| serde_json::from_str(&raw).ok())
                                .unwrap_or_default();
                        if current_session_generation() != sgen {
                            return;
                        }
                        let merged = WEB_CACHE.with(|cell| {
                            let mut guard = cell.borrow_mut();
                            let c = &mut *guard;
                            if c.notebook_clear_gen != start_clear_gen
                                || c.notebook_notes_replace_gen.get(&ws).copied().unwrap_or(0)
                                    != start_rgen
                            {
                                return None;
                            }
                            let already_loaded = c.notebook_notes_loaded.contains(&ws);
                            let entry = c.notebook_notes.entry(ws).or_default();
                            if !already_loaded {
                                for item in existing {
                                    if !c.notebook_deleted_notes.contains(&item.id) {
                                        entry.entry(item.id).or_insert(item);
                                    }
                                }
                                c.notebook_notes_loaded.insert(ws);
                            }
                            let out = entry.values().cloned().collect::<Vec<_>>();
                            Some(out)
                        });
                        if let Some(merged) = merged {
                            web_idb_spawn_put_json(format!("nb_notes.{ws}"), merged);
                        }
                    });
                }
            }
        }
    }

    /// Persists encrypted notebook snapshots for an explicit `(sgen, owner, origin)`
    /// — used by `reauth_preserving_local_data` (`W2b-15`) after `bump_session_generation()`
    /// so dirty encrypted snapshots are never deterministically dropped by the generation bump,
    /// while still failing closed if a different account signs in at a higher `sgen`.
    pub fn upsert_notebook_notes_for_owner_async(
        sgen: u64,
        owner: Option<Uuid>,
        origin: String,
        notes: Vec<oarchat_protocol::notebook::NotebookNoteDto>,
    ) {
        if notes.is_empty() {
            return;
        }
        let seq = next_cache_op_seq();
        let norm_origin = crate::state::normalize_api_origin(&origin);
        dual_target! {
            native => {
                spawn_app(async move {
                    let _ = nsh_core::prelude::blocking(move || {
                        let mut io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                        let Some(db) = native_store() else { return };
                        let origin_opt = (!norm_origin.is_empty()).then_some(norm_origin.as_str());
                        if !prepare_native_session_io(&mut io, &db, sgen, owner, origin_opt, true) {
                            return;
                        }
                        ensure_pending_notebook_clear_applied(&mut io, &*db);
                        if seq < io.notebook_clear_seq {
                            return;
                        }
                        let surviving: Vec<_> = notes
                            .into_iter()
                            .filter(|n| {
                                io.notebook_ws_notes_replace_seq
                                    .get(&n.workspace_id)
                                    .copied()
                                    .unwrap_or(0)
                                    <= seq
                                    && io.notebook_note_seq.get(&n.id).copied().unwrap_or(0) <= seq
                            })
                            .collect();
                        if surviving.is_empty() {
                            return;
                        }
                        for n in &surviving {
                            io.notebook_note_seq.insert(n.id, seq);
                            let ws_slot = io
                                .notebook_ws_notes_latest_seq
                                .entry(n.workspace_id)
                                .or_insert(0);
                            *ws_slot = (*ws_slot).max(seq);
                        }
                        let _ = db.upsert_notebook_notes(&surviving);
                    })
                    .await;
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                let Some(uid) = owner.filter(|u| !u.is_nil()) else {
                    return;
                };
                if norm_origin.is_empty() {
                    return;
                }
                let mut need_idb_merge: Vec<(Uuid, u64, u64)> = Vec::new();
                let mut immediate_puts: Vec<(Uuid, Vec<oarchat_protocol::notebook::NotebookNoteDto>)> =
                    Vec::new();
                WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    let touched = merge_notebook_notes_in_map(
                        &mut c.notebook_notes,
                        &mut c.notebook_deleted_notes,
                        notes,
                    );
                    for (ws, list) in touched {
                        if c.notebook_notes_loaded.contains(&ws) {
                            immediate_puts.push((ws, list));
                        } else {
                            let rgen = c.notebook_notes_replace_gen.get(&ws).copied().unwrap_or(0);
                            need_idb_merge.push((ws, c.notebook_clear_gen, rgen));
                        }
                    }
                });
                for (ws, list) in immediate_puts {
                    web_idb_spawn_put_json_with_owner(
                        sgen,
                        uid,
                        norm_origin.clone(),
                        format!("nb_notes.{ws}"),
                        list,
                    );
                }
                for (ws, start_clear_gen, start_rgen) in need_idb_merge {
                    let origin_c = norm_origin.clone();
                    spawn_app(async move {
                        if !idb_ensure_owner(uid, &origin_c, true).await {
                            return;
                        }
                        let existing: Vec<oarchat_protocol::notebook::NotebookNoteDto> =
                            idb_get_str(&format!("nb_notes.{ws}"))
                                .await
                                .and_then(|raw| serde_json::from_str(&raw).ok())
                                .unwrap_or_default();
                        if current_session_generation() != sgen {
                            return;
                        }
                        let merged = WEB_CACHE.with(|cell| {
                            let mut guard = cell.borrow_mut();
                            let c = &mut *guard;
                            if c.notebook_clear_gen != start_clear_gen
                                || c.notebook_notes_replace_gen.get(&ws).copied().unwrap_or(0)
                                    != start_rgen
                            {
                                return None;
                            }
                            let already_loaded = c.notebook_notes_loaded.contains(&ws);
                            let entry = c.notebook_notes.entry(ws).or_default();
                            if !already_loaded {
                                for item in existing {
                                    if !c.notebook_deleted_notes.contains(&item.id) {
                                        entry.entry(item.id).or_insert(item);
                                    }
                                }
                                c.notebook_notes_loaded.insert(ws);
                            }
                            let out = entry.values().cloned().collect::<Vec<_>>();
                            Some(out)
                        });
                        if let Some(merged) = merged {
                            web_idb_spawn_put_json_with_owner(
                                sgen,
                                uid,
                                origin_c,
                                format!("nb_notes.{ws}"),
                                merged,
                            );
                        }
                    });
                }
            }
        }
    }

    /// Replaces the cached notes & folders for `workspace_id` after an authoritative full
    /// server listing (pruning notes/folders deleted on other devices while keeping the
    /// merged snapshot passed by the caller).
    pub fn replace_notebook_workspace_cache_async(
        workspace_id: Uuid,
        notes: Vec<oarchat_protocol::notebook::NotebookNoteDto>,
        folders: Vec<oarchat_protocol::notebook::NotebookFolderDto>,
    ) {
        if workspace_id.is_nil() {
            return;
        }
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq {
                        return;
                    }
                    let notes_superseded = io
                        .notebook_ws_notes_replace_seq
                        .get(&workspace_id)
                        .copied()
                        .unwrap_or(0)
                        > seq
                        || io
                            .notebook_ws_notes_latest_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq;
                    let folders_superseded = io
                        .notebook_ws_folders_replace_seq
                        .get(&workspace_id)
                        .copied()
                        .unwrap_or(0)
                        > seq
                        || io
                            .notebook_ws_folders_latest_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq;
                    if notes_superseded && folders_superseded {
                        return;
                    }
                    if !notes_superseded && !folders_superseded {
                        io.notebook_ws_notes_replace_seq.insert(workspace_id, seq);
                        io.notebook_ws_notes_latest_seq.insert(workspace_id, seq);
                        io.notebook_ws_folders_replace_seq.insert(workspace_id, seq);
                        io.notebook_ws_folders_latest_seq.insert(workspace_id, seq);
                        let _ = db.replace_notebook_workspace_cache(workspace_id, &notes, &folders);
                    } else if !notes_superseded {
                        io.notebook_ws_notes_replace_seq.insert(workspace_id, seq);
                        io.notebook_ws_notes_latest_seq.insert(workspace_id, seq);
                        let _ = db.replace_notebook_notes_cache(workspace_id, &notes);
                    } else if !folders_superseded {
                        io.notebook_ws_folders_replace_seq.insert(workspace_id, seq);
                        io.notebook_ws_folders_latest_seq.insert(workspace_id, seq);
                        let _ = db.replace_notebook_folders_cache(workspace_id, &folders);
                    }
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    let nmap: std::collections::HashMap<Uuid, _> =
                        notes.iter().cloned().map(|n| (n.id, n)).collect();
                    let fmap: std::collections::HashMap<Uuid, _> =
                        folders.iter().cloned().map(|f| (f.id, f)).collect();
                    c.notebook_notes.insert(workspace_id, nmap);
                    c.notebook_folders.insert(workspace_id, fmap);
                    c.notebook_notes_loaded.insert(workspace_id);
                    c.notebook_folders_loaded.insert(workspace_id);
                    let ng = c.notebook_notes_replace_gen.entry(workspace_id).or_insert(0);
                    *ng = ng.wrapping_add(1);
                    let fg = c.notebook_folders_replace_gen.entry(workspace_id).or_insert(0);
                    *fg = fg.wrapping_add(1);
                });
                web_idb_spawn_put_json(format!("nb_notes.{workspace_id}"), notes);
                web_idb_spawn_put_json(format!("nb_folders.{workspace_id}"), folders);
            }
        }
    }

    pub async fn load_notebook_vault_async(
        user_id: Uuid,
        api_base_url: String,
    ) -> Option<oarchat_protocol::notebook::NotebookVaultDto> {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&api_base_url);
        dual_target! {
            native => {
                read_native_user(sgen, Some(user_id), origin, move |db, mut io| {
                    ensure_pending_notebook_clear_applied(&mut io, db);
                    db.load_notebook_vault(user_id).ok().flatten()
                })
                .await
            },
            web => {
                let start_clear_gen = WEB_CACHE.with(|cell| cell.borrow().notebook_clear_gen);
                if !idb_ensure_owner(user_id, &origin, false).await
                    || current_session_generation() != sgen
                {
                    return None;
                }
                let raw = idb_get_str(&format!("nb_vault.{user_id}")).await?;
                if current_session_generation() != sgen
                    || WEB_CACHE.with(|cell| cell.borrow().notebook_clear_gen != start_clear_gen)
                {
                    return None;
                }
                serde_json::from_str(&raw).ok()
            }
        }
    }

    pub async fn load_notebook_notes_async(
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        api_base_url: String,
    ) -> Vec<oarchat_protocol::notebook::NotebookNoteDto> {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&api_base_url);
        dual_target! {
            native => {
                read_native_user(sgen, user_id, origin, move |db, mut io| {
                    ensure_pending_notebook_clear_applied(&mut io, db);
                    db.list_notebook_notes(workspace_id).ok().unwrap_or_default()
                })
                .await
            },
            web => {
                let Some(uid) = user_id else {
                    return Vec::new();
                };
                let (start_clear_gen, start_rgen) = WEB_CACHE.with(|cell| {
                    let c = cell.borrow();
                    (
                        c.notebook_clear_gen,
                        c.notebook_notes_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0),
                    )
                });
                if !idb_ensure_owner(uid, &origin, false).await
                    || current_session_generation() != sgen
                {
                    return Vec::new();
                }
                let loaded: Vec<oarchat_protocol::notebook::NotebookNoteDto> =
                    idb_get_str(&format!("nb_notes.{workspace_id}"))
                        .await
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default();
                if current_session_generation() != sgen {
                    return Vec::new();
                }
                WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    if c.notebook_clear_gen != start_clear_gen
                        || c.notebook_notes_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            != start_rgen
                        || c.notebook_notes_loaded.contains(&workspace_id)
                    {
                        return c
                            .notebook_notes
                            .get(&workspace_id)
                            .map(|m| m.values().cloned().collect())
                            .unwrap_or_default();
                    }
                    let entry = c.notebook_notes.entry(workspace_id).or_default();
                    for item in loaded {
                        if !c.notebook_deleted_notes.contains(&item.id) {
                            entry.entry(item.id).or_insert(item);
                        }
                    }
                    let out = entry.values().cloned().collect();
                    c.notebook_notes_loaded.insert(workspace_id);
                    out
                })
            }
        }
    }

    pub fn delete_notebook_note_async(workspace_id: Uuid, note_id: Uuid) {
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq
                        || io.notebook_note_seq.get(&note_id).copied().unwrap_or(0) > seq
                    {
                        return;
                    }
                    if !workspace_id.is_nil()
                        && io
                            .notebook_ws_notes_replace_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq
                    {
                        return;
                    }
                    io.notebook_note_seq.insert(note_id, seq);
                    if !workspace_id.is_nil() {
                        let ws_slot = io
                            .notebook_ws_notes_latest_seq
                            .entry(workspace_id)
                            .or_insert(0);
                        *ws_slot = (*ws_slot).max(seq);
                    }
                    let _ = db.delete_notebook_note(note_id);
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                let mut need_idb_delete: Option<(u64, u64)> = None;
                let updated = WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    let list = remove_notebook_note_in_map(
                        &mut c.notebook_notes,
                        &mut c.notebook_deleted_notes,
                        workspace_id,
                        note_id,
                    );
                    if !workspace_id.is_nil() && !c.notebook_notes_loaded.contains(&workspace_id) {
                        let rgen = c
                            .notebook_notes_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0);
                        need_idb_delete = Some((c.notebook_clear_gen, rgen));
                    }
                    list
                });
                if let Some((start_clear_gen, start_rgen)) = need_idb_delete {
                    spawn_app(async move {
                        let Some((uid, origin)) = WEB_OWNER_PAIR.with(|c| c.borrow().clone())
                        else {
                            return;
                        };
                        if !idb_ensure_owner(uid, &origin, true).await {
                            return;
                        }
                        let existing: Vec<oarchat_protocol::notebook::NotebookNoteDto> =
                            idb_get_str(&format!("nb_notes.{workspace_id}"))
                                .await
                                .and_then(|raw| serde_json::from_str(&raw).ok())
                                .unwrap_or_default();
                        if current_session_generation() != sgen {
                            return;
                        }
                        let merged = WEB_CACHE.with(|cell| {
                            let mut guard = cell.borrow_mut();
                            let c = &mut *guard;
                            if c.notebook_clear_gen != start_clear_gen
                                || c.notebook_notes_replace_gen
                                    .get(&workspace_id)
                                    .copied()
                                    .unwrap_or(0)
                                    != start_rgen
                            {
                                return None;
                            }
                            let already_loaded = c.notebook_notes_loaded.contains(&workspace_id);
                            let entry = c.notebook_notes.entry(workspace_id).or_default();
                            if !already_loaded {
                                for item in existing {
                                    if !c.notebook_deleted_notes.contains(&item.id) {
                                        entry.entry(item.id).or_insert(item);
                                    }
                                }
                                c.notebook_notes_loaded.insert(workspace_id);
                            }
                            entry.remove(&note_id);
                            let out = entry.values().cloned().collect::<Vec<_>>();
                            Some(out)
                        });
                        if let Some(merged) = merged {
                            web_idb_spawn_put_json(format!("nb_notes.{workspace_id}"), merged);
                        }
                    });
                } else {
                    for (ws, list) in updated {
                        web_idb_spawn_put_json(format!("nb_notes.{ws}"), list);
                    }
                }
            }
        }
    }

    pub fn upsert_notebook_folders_async(
        folders: Vec<oarchat_protocol::notebook::NotebookFolderDto>,
    ) {
        if folders.is_empty() {
            return;
        }
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq {
                        return;
                    }
                    let surviving: Vec<_> = folders
                        .into_iter()
                        .filter(|f| {
                            io.notebook_ws_folders_replace_seq
                                .get(&f.workspace_id)
                                .copied()
                                .unwrap_or(0)
                                <= seq
                                && io.notebook_folder_seq.get(&f.id).copied().unwrap_or(0) <= seq
                        })
                        .collect();
                    if surviving.is_empty() {
                        return;
                    }
                    for f in &surviving {
                        io.notebook_folder_seq.insert(f.id, seq);
                        let ws_slot = io
                            .notebook_ws_folders_latest_seq
                            .entry(f.workspace_id)
                            .or_insert(0);
                        *ws_slot = (*ws_slot).max(seq);
                    }
                    let _ = db.upsert_notebook_folders(&surviving);
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                let mut need_idb_merge: Vec<(Uuid, u64, u64)> = Vec::new();
                let mut immediate_puts: Vec<(
                    Uuid,
                    Vec<oarchat_protocol::notebook::NotebookFolderDto>,
                )> = Vec::new();
                WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    let touched = merge_notebook_folders_in_map(
                        &mut c.notebook_folders,
                        &mut c.notebook_deleted_folders,
                        folders,
                    );
                    for (ws, list) in touched {
                        if c.notebook_folders_loaded.contains(&ws) {
                            immediate_puts.push((ws, list));
                        } else {
                            let rgen = c
                                .notebook_folders_replace_gen
                                .get(&ws)
                                .copied()
                                .unwrap_or(0);
                            need_idb_merge.push((ws, c.notebook_clear_gen, rgen));
                        }
                    }
                });
                for (ws, list) in immediate_puts {
                    web_idb_spawn_put_json(format!("nb_folders.{ws}"), list);
                }
                for (ws, start_clear_gen, start_rgen) in need_idb_merge {
                    spawn_app(async move {
                        let Some((uid, origin)) = WEB_OWNER_PAIR.with(|c| c.borrow().clone())
                        else {
                            return;
                        };
                        if !idb_ensure_owner(uid, &origin, true).await {
                            return;
                        }
                        let existing: Vec<oarchat_protocol::notebook::NotebookFolderDto> =
                            idb_get_str(&format!("nb_folders.{ws}"))
                                .await
                                .and_then(|raw| serde_json::from_str(&raw).ok())
                                .unwrap_or_default();
                        if current_session_generation() != sgen {
                            return;
                        }
                        let merged = WEB_CACHE.with(|cell| {
                            let mut guard = cell.borrow_mut();
                            let c = &mut *guard;
                            if c.notebook_clear_gen != start_clear_gen
                                || c.notebook_folders_replace_gen
                                    .get(&ws)
                                    .copied()
                                    .unwrap_or(0)
                                    != start_rgen
                            {
                                return None;
                            }
                            let already_loaded = c.notebook_folders_loaded.contains(&ws);
                            let entry = c.notebook_folders.entry(ws).or_default();
                            if !already_loaded {
                                for item in existing {
                                    if !c.notebook_deleted_folders.contains(&item.id) {
                                        entry.entry(item.id).or_insert(item);
                                    }
                                }
                                c.notebook_folders_loaded.insert(ws);
                            }
                            let out = entry.values().cloned().collect::<Vec<_>>();
                            Some(out)
                        });
                        if let Some(merged) = merged {
                            web_idb_spawn_put_json(format!("nb_folders.{ws}"), merged);
                        }
                    });
                }
            }
        }
    }

    pub async fn load_notebook_folders_async(
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        api_base_url: String,
    ) -> Vec<oarchat_protocol::notebook::NotebookFolderDto> {
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&api_base_url);
        dual_target! {
            native => {
                read_native_user(sgen, user_id, origin, move |db, mut io| {
                    ensure_pending_notebook_clear_applied(&mut io, db);
                    db.list_notebook_folders(workspace_id)
                        .ok()
                        .unwrap_or_default()
                })
                .await
            },
            web => {
                let Some(uid) = user_id else {
                    return Vec::new();
                };
                let (start_clear_gen, start_rgen) = WEB_CACHE.with(|cell| {
                    let c = cell.borrow();
                    (
                        c.notebook_clear_gen,
                        c.notebook_folders_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0),
                    )
                });
                if !idb_ensure_owner(uid, &origin, false).await
                    || current_session_generation() != sgen
                {
                    return Vec::new();
                }
                let loaded: Vec<oarchat_protocol::notebook::NotebookFolderDto> =
                    idb_get_str(&format!("nb_folders.{workspace_id}"))
                        .await
                        .and_then(|raw| serde_json::from_str(&raw).ok())
                        .unwrap_or_default();
                if current_session_generation() != sgen {
                    return Vec::new();
                }
                WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    if c.notebook_clear_gen != start_clear_gen
                        || c.notebook_folders_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            != start_rgen
                        || c.notebook_folders_loaded.contains(&workspace_id)
                    {
                        return c
                            .notebook_folders
                            .get(&workspace_id)
                            .map(|m| m.values().cloned().collect())
                            .unwrap_or_default();
                    }
                    let entry = c.notebook_folders.entry(workspace_id).or_default();
                    for item in loaded {
                        if !c.notebook_deleted_folders.contains(&item.id) {
                            entry.entry(item.id).or_insert(item);
                        }
                    }
                    let out = entry.values().cloned().collect();
                    c.notebook_folders_loaded.insert(workspace_id);
                    out
                })
            }
        }
    }

    pub fn delete_notebook_folder_async(workspace_id: Uuid, folder_id: Uuid) {
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq
                        || io.notebook_folder_seq.get(&folder_id).copied().unwrap_or(0) > seq
                    {
                        return;
                    }
                    if !workspace_id.is_nil()
                        && io
                            .notebook_ws_folders_replace_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq
                    {
                        return;
                    }
                    io.notebook_folder_seq.insert(folder_id, seq);
                    if !workspace_id.is_nil() {
                        let ws_slot = io
                            .notebook_ws_folders_latest_seq
                            .entry(workspace_id)
                            .or_insert(0);
                        *ws_slot = (*ws_slot).max(seq);
                    }
                    let _ = db.delete_notebook_folder(folder_id);
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                let mut need_idb_delete: Option<(u64, u64)> = None;
                let updated = WEB_CACHE.with(|cell| {
                    let mut guard = cell.borrow_mut();
                    let c = &mut *guard;
                    let list = remove_notebook_folder_in_map(
                        &mut c.notebook_folders,
                        &mut c.notebook_deleted_folders,
                        workspace_id,
                        folder_id,
                    );
                    if !workspace_id.is_nil() && !c.notebook_folders_loaded.contains(&workspace_id) {
                        let rgen = c
                            .notebook_folders_replace_gen
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0);
                        need_idb_delete = Some((c.notebook_clear_gen, rgen));
                    }
                    list
                });
                if let Some((start_clear_gen, start_rgen)) = need_idb_delete {
                    spawn_app(async move {
                        let Some((uid, origin)) = WEB_OWNER_PAIR.with(|c| c.borrow().clone())
                        else {
                            return;
                        };
                        if !idb_ensure_owner(uid, &origin, true).await {
                            return;
                        }
                        let existing: Vec<oarchat_protocol::notebook::NotebookFolderDto> =
                            idb_get_str(&format!("nb_folders.{workspace_id}"))
                                .await
                                .and_then(|raw| serde_json::from_str(&raw).ok())
                                .unwrap_or_default();
                        if current_session_generation() != sgen {
                            return;
                        }
                        let merged = WEB_CACHE.with(|cell| {
                            let mut guard = cell.borrow_mut();
                            let c = &mut *guard;
                            if c.notebook_clear_gen != start_clear_gen
                                || c.notebook_folders_replace_gen
                                    .get(&workspace_id)
                                    .copied()
                                    .unwrap_or(0)
                                    != start_rgen
                            {
                                return None;
                            }
                            let already_loaded = c.notebook_folders_loaded.contains(&workspace_id);
                            let entry = c.notebook_folders.entry(workspace_id).or_default();
                            if !already_loaded {
                                for item in existing {
                                    if !c.notebook_deleted_folders.contains(&item.id) {
                                        entry.entry(item.id).or_insert(item);
                                    }
                                }
                                c.notebook_folders_loaded.insert(workspace_id);
                            }
                            entry.remove(&folder_id);
                            let out = entry.values().cloned().collect::<Vec<_>>();
                            Some(out)
                        });
                        if let Some(merged) = merged {
                            web_idb_spawn_put_json(format!("nb_folders.{workspace_id}"), merged);
                        }
                    });
                } else {
                    for (ws, list) in updated {
                        web_idb_spawn_put_json(format!("nb_folders.{ws}"), list);
                    }
                }
            }
        }
    }

    /// Replaces the cached folder list for `workspace_id` so folders deleted on
    /// another device are removed cleanly from SQLite / Web IndexedDB.
    pub fn replace_notebook_folders_cache_async(
        workspace_id: Uuid,
        folders: Vec<oarchat_protocol::notebook::NotebookFolderDto>,
    ) {
        if workspace_id.is_nil() {
            return;
        }
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                    if seq < io.notebook_clear_seq
                        || io
                            .notebook_ws_folders_replace_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq
                        || io
                            .notebook_ws_folders_latest_seq
                            .get(&workspace_id)
                            .copied()
                            .unwrap_or(0)
                            > seq
                    {
                        return;
                    }
                    io.notebook_ws_folders_replace_seq.insert(workspace_id, seq);
                    io.notebook_ws_folders_latest_seq.insert(workspace_id, seq);
                    let _ = db.replace_notebook_folders_cache(workspace_id, &folders);
                });
            },
            web => {
                let _ = seq;
                if sgen != current_session_generation() {
                    return;
                }
                WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    let fmap: std::collections::HashMap<Uuid, _> =
                        folders.iter().cloned().map(|f| (f.id, f)).collect();
                    c.notebook_folders.insert(workspace_id, fmap);
                    c.notebook_folders_loaded.insert(workspace_id);
                    let fg = c.notebook_folders_replace_gen.entry(workspace_id).or_insert(0);
                    *fg = fg.wrapping_add(1);
                });
                web_idb_spawn_put_json(format!("nb_folders.{workspace_id}"), folders);
            }
        }
    }

    pub fn clear_notebook_cache_async(user_id: Option<Uuid>, workspace_id: Uuid) {
        let sgen = current_session_generation();
        let seq = next_cache_op_seq();
        dual_target! {
            native => {
                let _ = workspace_id;
                PENDING_NOTEBOOK_CLEAR_SEQ.fetch_max(seq, Ordering::SeqCst);
                spawn_native_write_io(sgen, user_id, move |db, io| {
                    ensure_pending_notebook_clear_applied(io, db);
                });
            },
            web => {
                let _ = (user_id, workspace_id, seq);
                let clear_gen = next_web_idb_mutation_gen();
                WEB_IDB_NOTEBOOK_CLEAR_GEN.with(|c| c.set(c.get().max(clear_gen)));
                WEB_IDB_DELETED_KEY_GENS.with(|cell| {
                    cell.borrow_mut()
                        .retain(|k, g| !(is_web_notebook_cache_idb_key(k) && *g <= clear_gen));
                });
                WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    c.notebook_notes.clear();
                    c.notebook_folders.clear();
                    c.notebook_notes_loaded.clear();
                    c.notebook_folders_loaded.clear();
                    c.notebook_deleted_notes.clear();
                    c.notebook_deleted_folders.clear();
                    c.notebook_notes_replace_gen.clear();
                    c.notebook_folders_replace_gen.clear();
                    c.notebook_clear_gen = c.notebook_clear_gen.wrapping_add(1);
                });
                WEB_IDB_PENDING_PUTS.with(|cell| {
                    cell.borrow_mut().retain(|k, p| {
                        !(is_web_notebook_cache_idb_key(k) && p.enqueued_gen <= clear_gen)
                    });
                });
                spawn_app(async move {
                    let _gate = acquire_idb_owner_gate().await;
                    if !web_apply_pending_wipe_under_gate().await {
                        return;
                    }
                    if current_session_generation() != sgen {
                        return;
                    }
                    if idb_delete_matching_keys(sgen, move |k| {
                        if !is_web_notebook_cache_idb_key(k) {
                            return false;
                        }
                        WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                            cell.borrow()
                                .get(k)
                                .copied()
                                .is_none_or(|fg| fg <= clear_gen)
                        })
                    })
                    .await
                    {
                        WEB_IDB_FLUSHED_KEY_GENS.with(|cell| {
                            cell.borrow_mut().retain(|k, g| {
                                !(is_web_notebook_cache_idb_key(k) && *g <= clear_gen)
                            });
                        });
                    }
                });
            }
        }
    }

    pub fn upsert_issues_cache_async(issues: Vec<oarchat_protocol::IssueDto>) {
        if issues.is_empty() {
            return;
        }
        let sgen = current_session_generation();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, _io| {
                    let _ = db.upsert_issues_cache(&issues);
                });
            },
            web => {
                let ws_id = issues[0].workspace_id;
                if current_session_generation() != sgen || ws_id.is_nil() {
                    return;
                }
                // Serialize through in-memory `WEB_CACHE.issues_cache` so concurrent
                // batch upserts never clobber sibling updates via racing IDB read-modify-writes.
                let snapshot = WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    let entry = c.issues_cache.entry(ws_id).or_default();
                    for iss in issues {
                        if let Some(pos) = entry.iter().position(|x| x.id == iss.id) {
                            if iss.updated_at >= entry[pos].updated_at {
                                entry[pos] = iss;
                            }
                        } else {
                            entry.insert(0, iss);
                        }
                    }
                    entry.clone()
                });
                web_idb_spawn_put_json(format!("issues_cache.{ws_id}"), snapshot);
            }
        }
    }

    pub fn replace_workspace_issues_cache_async(
        workspace_id: Uuid,
        issues: Vec<oarchat_protocol::IssueDto>,
    ) {
        if workspace_id.is_nil() {
            return;
        }
        let sgen = current_session_generation();
        dual_target! {
            native => {
                spawn_native_write_io(sgen, None, move |db, _io| {
                    let _ = db.replace_workspace_issues_cache(workspace_id, &issues);
                });
            },
            web => {
                if current_session_generation() == sgen {
                    WEB_CACHE.with(|cell| {
                        cell.borrow_mut().issues_cache.insert(workspace_id, issues.clone());
                    });
                    web_idb_spawn_put_json(format!("issues_cache.{workspace_id}"), issues);
                }
            }
        }
    }

    pub fn delete_issue_cache_async(workspace_id: Uuid, issue_id: Uuid) {
        if issue_id.is_nil() {
            return;
        }
        let sgen = current_session_generation();
        dual_target! {
            native => {
                let _ = workspace_id;
                spawn_native_write_io(sgen, None, move |db, _io| {
                    let _ = db.delete_cached_issue(issue_id);
                });
            },
            web => {
                if current_session_generation() != sgen || workspace_id.is_nil() {
                    return;
                }
                let snapshot = WEB_CACHE.with(|cell| {
                    let mut c = cell.borrow_mut();
                    let entry = c.issues_cache.entry(workspace_id).or_default();
                    entry.retain(|x| x.id != issue_id);
                    entry.clone()
                });
                web_idb_spawn_put_json(format!("issues_cache.{workspace_id}"), snapshot);
            }
        }
    }

    pub async fn search_cached_issues_async(
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        api_base_url: String,
        query: String,
        limit: usize,
    ) -> Vec<oarchat_protocol::IssueDto> {
        let q = query.trim().to_string();
        if workspace_id.is_nil() || q.is_empty() {
            return Vec::new();
        }
        dual_target! {
            native => {
                let sgen = current_session_generation();
                let origin = crate::state::normalize_api_origin(&api_base_url);
                read_native_user(sgen, user_id, origin, move |db, _io| {
                    db.search_cached_issues(workspace_id, &q, limit)
                        .ok()
                        .unwrap_or_default()
                })
                .await
            },
            web => {
                let all = load_cached_issues_async(workspace_id, user_id, api_base_url).await;
                let ql = q.to_ascii_lowercase();
                all.into_iter()
                    .filter(|i| {
                        i.key.to_ascii_lowercase().contains(&ql)
                            || i.title.to_ascii_lowercase().contains(&ql)
                            || i.description.to_ascii_lowercase().contains(&ql)
                            || i.labels.iter().any(|l| l.to_ascii_lowercase().contains(&ql))
                    })
                    .take(limit)
                    .collect()
            }
        }
    }

    pub async fn load_cached_issues_async(
        workspace_id: Uuid,
        user_id: Option<Uuid>,
        api_base_url: String,
    ) -> Vec<oarchat_protocol::IssueDto> {
        if workspace_id.is_nil() {
            return Vec::new();
        }
        let sgen = current_session_generation();
        let origin = crate::state::normalize_api_origin(&api_base_url);
        dual_target! {
            native => {
                read_native_user(sgen, user_id, origin, move |db, _io| {
                    db.list_cached_issues(workspace_id).ok().unwrap_or_default()
                })
                .await
            },
            web => {
                let Some(uid) = user_id else {
                    return Vec::new();
                };
                if !idb_ensure_owner(uid, &origin, false).await
                    || current_session_generation() != sgen
                {
                    return Vec::new();
                }
                if let Some(mem) = WEB_CACHE.with(|cell| cell.borrow().issues_cache.get(&workspace_id).cloned()) {
                    return mem;
                }
                let loaded: Vec<oarchat_protocol::IssueDto> = idb_get_str(&format!("issues_cache.{workspace_id}"))
                    .await
                    .and_then(|raw| serde_json::from_str(&raw).ok())
                    .unwrap_or_default();
                if current_session_generation() == sgen {
                    WEB_CACHE.with(|cell| {
                        cell.borrow_mut().issues_cache.entry(workspace_id).or_insert_with(|| loaded.clone());
                    });
                }
                loaded
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn item_to_dto_preserves_analytics_card_and_monitor_card() {
        let ch_id = Uuid::new_v4();
        let msg_id = Uuid::new_v4();
        let now = Utc::now();
        let item = ChatMessageItem {
            id: msg_id,
            client_key: Some(msg_id),
            seq: 42,
            channel_id: ch_id,
            parent_id: None,
            sender_id: None,
            sender_name: "OarChat Beacon".to_string(),
            sender_title: None,
            sender_avatar_url: None,
            is_webhook: true,
            reply_to: None,
            body: "Telemetry snapshot".to_string(),
            created_at: now,
            date_group: "Today".to_string(),
            edited: false,
            edited_at: None,
            pinned: false,
            saved: false,
            pending_outbox: false,
            reply_count: 0,
            reactions: Vec::new(),
            attachments: Vec::new(),
        };
        let preserved = json!({
            "text": "old text",
            "analytics_card": {
                "site_id": "oarchat-web",
                "title": "Daily Pulse Snapshot"
            },
            "monitor_card": {
                "node_id": "node-prod-db-01",
                "title": "Disk alert 86%"
            },
            "transient_unlisted": "drop-me"
        });
        let dto = item_to_dto(ch_id, item, Some(&preserved));
        assert_eq!(
            dto.body.get("analytics_card"),
            preserved.get("analytics_card"),
            "local cache item_to_dto must preserve analytics_card"
        );
        assert_eq!(
            dto.body.get("monitor_card"),
            preserved.get("monitor_card"),
            "local cache item_to_dto must preserve monitor_card"
        );
        assert!(
            dto.body.get("transient_unlisted").is_none(),
            "non-allowlisted body fields must not leak through"
        );
    }

    #[test]
    fn guest_downgrade_scrubs_cached_monitor_and_analytics_cards_in_local_store() {
        let store = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let ws_id = Uuid::new_v4();
        let ch_id = Uuid::new_v4();
        store
            .upsert_channels(&[sample_channel(ws_id, ch_id, "general")])
            .unwrap();

        let msg_id = Uuid::new_v4();
        let msg = MessageDto {
            id: msg_id,
            channel_id: ch_id,
            parent_id: None,
            sender_id: Uuid::nil(),
            sender_name: "OarChat Beacon".into(),
            webhook: true,
            seq: 1,
            body: json!({
                "text": "Server snapshot",
                "monitor_card": {
                    "redacted": false,
                    "node_id": "node-secret",
                    "node_name": "prod-db-secret-01",
                    "card_kind": "snapshot",
                    "severity": "crit",
                    "title": "prod-db-secret-01 · 10.24.0.12",
                    "summary": "CPU 98% · Disk 95%"
                },
                "analytics_card": {
                    "redacted": false,
                    "site_id": "site-secret",
                    "site_name": "secret.acme.internal",
                    "card_kind": "overview",
                    "title": "Internal traffic",
                    "summary": "12,400 UV"
                }
            }),
            client_msg_id: msg_id,
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        store.upsert_messages(&[msg]).unwrap();

        let scrubbed = apply_native_guest_card_scrub(&store, ws_id);
        assert_eq!(scrubbed, 1);

        let after = store.list_channel_messages(ch_id, 10).unwrap();
        let raw = serde_json::to_string(&after[0].body).unwrap();
        assert!(
            !raw.contains("prod-db-secret-01")
                && !raw.contains("10.24.0.12")
                && !raw.contains("secret.acme.internal"),
            "guest scrub must erase sensitive monitor_card & analytics_card fields from local cache: {raw}"
        );
        assert_eq!(after[0].body["monitor_card"]["redacted"], json!(true));
        assert_eq!(after[0].body["analytics_card"]["redacted"], json!(true));
        // Second call must be idempotent (0 rows rewritten)
        assert_eq!(apply_native_guest_card_scrub(&store, ws_id), 0);
    }

    fn sample_channel(ws: Uuid, id: Uuid, name: &str) -> ChannelDto {
        ChannelDto {
            id,
            workspace_id: ws,
            name: name.into(),
            topic: String::new(),
            kind: "private".into(),
            created_by: None,
            can_manage: false,
            is_default: false,
            last_seq: 1,
            last_read_seq: 1,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        }
    }

    fn fresh_io_state() -> LocalDbIoState {
        LocalDbIoState {
            last_gen: 0,
            last_wiped_gen: 0,
            verified_owner: None,
            verified_origin: None,
            legacy_outbox_adopted: false,
            workspace_channels_seq: BTreeMap::new(),
            channel_purge_seq: BTreeMap::new(),
            channel_live_seq: BTreeMap::new(),
            tracked_summary_pref_keys: BTreeSet::new(),
            notebook_clear_seq: 0,
            notebook_vault_seq: BTreeMap::new(),
            notebook_ws_notes_replace_seq: BTreeMap::new(),
            notebook_ws_notes_latest_seq: BTreeMap::new(),
            notebook_ws_folders_replace_seq: BTreeMap::new(),
            notebook_ws_folders_latest_seq: BTreeMap::new(),
            notebook_note_seq: BTreeMap::new(),
            notebook_folder_seq: BTreeMap::new(),
        }
    }

    #[test]
    fn stale_session_task_never_wipes_new_account_drafts_or_outbox() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let (user_a, user_b) = (Uuid::new_v4(), Uuid::new_v4());
        let (ws_b, ch_b) = (Uuid::new_v4(), Uuid::new_v4());

        // Account A initializes at generation 1.
        assert!(prepare_session_io_with(
            &mut io,
            &db,
            1,
            Some(user_a),
            true,
            || 1,
            || 0,
            || (1, Some(user_a)),
        ));

        // Account B logs in at generation 2 (cross-account switch wipes A and binds B).
        assert!(prepare_session_io_with(
            &mut io,
            &db,
            2,
            Some(user_b),
            true,
            || 2,
            || 2,
            || (2, Some(user_b)),
        ));
        let b_draft = LocalDraftRecord {
            channel_id: ch_b,
            owner_user_id: Some(user_b),
            text: "account B confidential draft".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        };
        let b_outbox = OutboxEntry {
            client_msg_id: Uuid::new_v4(),
            user_id: Some(user_b),
            channel_id: ch_b,
            parent_id: None,
            text: "account B pending outbox".into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: Utc::now(),
            attempts: 1,
        };
        db.upsert_channels(&[sample_channel(ws_b, ch_b, "b-private")])
            .unwrap();
        db.save_draft(&b_draft).unwrap();
        db.enqueue_outbox(&b_outbox).unwrap();

        // Delayed tasks from old session A (gen=1) arrive late: read, write, flush, seed.
        for is_write in [false, true] {
            assert!(
                !prepare_session_io_with(
                    &mut io,
                    &db,
                    1,
                    Some(user_a),
                    is_write,
                    || 2,
                    || 2,
                    || (2, Some(user_b)),
                ),
                "stale gen=1 task (is_write={is_write}) must be rejected before any cache side effects"
            );
        }

        // Account B's owner preference, channels, draft, and outbox must all remain intact.
        assert_eq!(
            db_pref(&db, CACHE_OWNER_PREF_KEY).as_deref(),
            Some(user_b.to_string().as_str())
        );
        assert_eq!(db.list_channels(ws_b).unwrap().len(), 1);
        assert_eq!(
            db.load_draft(ch_b).unwrap().map(|d| d.text),
            Some("account B confidential draft".to_string())
        );
        assert_eq!(db.list_outbox().unwrap().len(), 1);
    }

    #[test]
    fn mid_prepare_session_flip_rejects_old_task_before_binding_owner() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let (user_a, user_b) = (Uuid::new_v4(), Uuid::new_v4());

        // Simulate UI thread flipping session from gen 1 (A) to gen 2 (B) after initial check.
        let calls = Cell::new(0u32);
        let cur_gen = || {
            let n = calls.get();
            calls.set(n + 1);
            if n < 2 { 1 } else { 2 }
        };
        assert!(!prepare_session_io_with(
            &mut io,
            &db,
            1,
            None,
            true,
            cur_gen,
            || if calls.get() < 2 { 0 } else { 2 },
            || (2, Some(user_b)),
        ));
        assert_eq!(db_pref(&db, CACHE_OWNER_PREF_KEY), None);
        assert_ne!(io.verified_owner, Some(user_a));
    }

    #[test]
    fn out_of_order_channel_sync_cannot_resurrect_purged_channel() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let ws = Uuid::new_v4();
        let (ch_keep, ch_revoked) = (Uuid::new_v4(), Uuid::new_v4());
        let keep_dto = sample_channel(ws, ch_keep, "general");
        let revoked_dto = sample_channel(ws, ch_revoked, "secret");

        // Initial sync at seq=1 populates both channels.
        apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![keep_dto.clone(), revoked_dto.clone()],
            1,
        );
        assert_eq!(db.list_channels(ws).unwrap().len(), 2);

        // User leaves ch_revoked at seq=3, and its purge executes first.
        apply_native_channel_purge(&mut io, &db, ch_revoked, 3);
        assert_eq!(
            db.list_channels(ws)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            vec![ch_keep]
        );

        // An older workspace sync (seq=2) containing ch_revoked arrives late: must NOT restore ch_revoked.
        apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![keep_dto.clone(), revoked_dto.clone()],
            2,
        );
        assert_eq!(
            db.list_channels(ws)
                .unwrap()
                .into_iter()
                .map(|c| c.id)
                .collect::<Vec<_>>(),
            vec![ch_keep]
        );
        assert!(is_channel_write_superseded(&io, ch_revoked, 2));

        // Re-joining later at seq=4 succeeds because seq=4 > purge seq=3.
        assert!(!is_channel_write_superseded(&io, ch_revoked, 4));
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![keep_dto, revoked_dto],
            4
        ));
        assert_eq!(db.list_channels(ws).unwrap().len(), 2);
    }

    #[test]
    fn delayed_purge_never_deletes_channel_or_draft_created_after_rejoin() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let ch_dto = sample_channel(ws, ch, "rejoined-room");

        // seq=1: initial sync.
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![ch_dto.clone()],
            1
        ));

        // User leaves at seq=2 (purge task queued, delayed in threadpool),
        // then immediately rejoins at seq=3 and writes a draft + outbox + message at seq=4..5.
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![ch_dto.clone()],
            3
        ));
        let post_rejoin_draft = LocalDraftRecord {
            channel_id: ch,
            owner_user_id: None,
            text: "draft created after rejoin".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        };
        assert!(apply_native_draft_write(
            &mut io,
            &db,
            ch,
            Some(&post_rejoin_draft),
            4
        ));
        let post_rejoin_outbox = OutboxEntry {
            client_msg_id: Uuid::new_v4(),
            user_id: Some(Uuid::new_v4()),
            channel_id: ch,
            parent_id: None,
            text: "outbox after rejoin".into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: Utc::now(),
            attempts: 1,
        };
        assert!(apply_native_outbox_enqueue(
            &mut io,
            &db,
            &post_rejoin_outbox,
            5
        ));

        // Delayed purge (seq=2) finally executes: MUST be rejected!
        assert!(
            !apply_native_channel_purge(&mut io, &db, ch, 2),
            "stale purge seq=2 must be rejected after live writes at seq=3..5"
        );
        assert_eq!(db.list_channels(ws).unwrap().len(), 1);
        assert_eq!(
            db.load_draft(ch).unwrap().map(|d| d.text),
            Some("draft created after rejoin".to_string()),
            "draft created after rejoin must NOT be deleted by stale purge"
        );
        assert_eq!(db.list_outbox_for_channel(ch).unwrap().len(), 1);

        // A genuinely newer leave (seq=6 > live seq=5) DOES purge cleanly.
        assert!(apply_native_channel_purge(&mut io, &db, ch, 6));
        assert!(db.list_channels(ws).unwrap().is_empty());
        assert_eq!(db.load_draft(ch).unwrap(), None);
        assert!(db.list_outbox_for_channel(ch).unwrap().is_empty());
    }

    #[test]
    fn passive_workspace_sync_and_workspace_switch_never_block_sqlite_channel_exit_purge() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let (ws_a, ws_b) = (Uuid::new_v4(), Uuid::new_v4());
        let (ch_keep, ch_leaving, ch_b) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let keep_dto = sample_channel(ws_a, ch_keep, "general");
        let leaving_dto = sample_channel(ws_a, ch_leaving, "leaving-room");
        let b_dto = sample_channel(ws_b, ch_b, "b-general");

        // seq=1..2: Workspace A has [general, leaving-room] and an existing draft in leaving-room.
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws_a,
            vec![keep_dto.clone(), leaving_dto.clone()],
            1,
        ));
        assert!(apply_native_draft_write(
            &mut io,
            &db,
            ch_leaving,
            Some(&LocalDraftRecord {
                channel_id: ch_leaving,
                owner_user_id: None,
                text: "draft before leaving".into(),
                mentions: Vec::new(),
                updated_at: Utc::now(),
            }),
            2,
        ));

        // Leave request starts at seq=10; passive pre-leave refresh runs at seq=11;
        // user switches to Workspace B (seq=12); leave HTTP 200 commits purge at seq=13.
        let leave_req_seq = 10;
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws_a,
            vec![keep_dto.clone(), leaving_dto.clone()],
            11,
        ));
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws_b,
            vec![b_dto],
            12,
        ));
        // Passive refresh of an already-present channel must NOT advance channel_live_seq past 2,
        // so even leave_req_seq (10) is not superseded, and commit_seq (13) purges cleanly.
        assert!(!is_channel_purge_superseded(&io, ch_leaving, leave_req_seq));
        assert!(
            apply_native_channel_purge(&mut io, &db, ch_leaving, 13),
            "switched_exit SQLite purge must succeed after passive pre-leave sync"
        );
        assert_eq!(
            db.list_channels(ws_a)
                .unwrap()
                .into_iter()
                .filter(|c| c.id == ch_leaving)
                .count(),
            0,
            "purged channel must have 0 remaining rows in SQLite"
        );
        assert_eq!(db.load_draft(ch_leaving).unwrap(), None);

        // Conversely, an explicit rejoin at seq=21 MUST block a delayed purge from seq=20.
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws_a,
            vec![keep_dto, leaving_dto],
            19,
        ));
        assert!(apply_native_channel_rejoin(&mut io, ch_leaving, 21));
        assert!(
            !apply_native_channel_purge(&mut io, &db, ch_leaving, 20),
            "explicit rejoin at seq=21 must still protect against stale purge seq=20"
        );
        assert_eq!(db.list_channels(ws_a).unwrap().len(), 2);
    }

    #[test]
    fn failed_clear_all_or_owner_reset_denies_new_account_access_fail_closed() {
        use oarchat_core::{CoreError, CoreResult};

        struct FailingClearStore {
            inner: SqliteLocalStore,
            fail_clear: Cell<bool>,
        }
        impl LocalStore for FailingClearStore {
            fn upsert_channels(&self, channels: &[ChannelDto]) -> CoreResult<()> {
                self.inner.upsert_channels(channels)
            }
            fn sync_workspace_channels(
                &self,
                workspace_id: Uuid,
                channels: &[ChannelDto],
            ) -> CoreResult<Vec<Uuid>> {
                self.inner.sync_workspace_channels(workspace_id, channels)
            }
            fn purge_channel(&self, channel_id: Uuid) -> CoreResult<()> {
                self.inner.purge_channel(channel_id)
            }
            fn list_channels(&self, workspace_id: Uuid) -> CoreResult<Vec<ChannelDto>> {
                self.inner.list_channels(workspace_id)
            }
            fn upsert_messages(&self, messages: &[MessageDto]) -> CoreResult<()> {
                self.inner.upsert_messages(messages)
            }
            fn list_channel_messages(
                &self,
                channel_id: Uuid,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.list_channel_messages(channel_id, limit)
            }
            fn search_local_messages(
                &self,
                workspace_id: Option<Uuid>,
                query: &str,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.search_local_messages(workspace_id, query, limit)
            }
            fn enqueue_outbox(&self, entry: &OutboxEntry) -> CoreResult<()> {
                self.inner.enqueue_outbox(entry)
            }
            fn list_outbox(&self) -> CoreResult<Vec<OutboxEntry>> {
                self.inner.list_outbox()
            }
            fn remove_outbox(&self, client_msg_id: Uuid) -> CoreResult<()> {
                self.inner.remove_outbox(client_msg_id)
            }
            fn save_draft(&self, draft: &LocalDraftRecord) -> CoreResult<()> {
                self.inner.save_draft(draft)
            }
            fn load_draft(&self, channel_id: Uuid) -> CoreResult<Option<LocalDraftRecord>> {
                self.inner.load_draft(channel_id)
            }
            fn delete_draft(&self, channel_id: Uuid) -> CoreResult<()> {
                self.inner.delete_draft(channel_id)
            }
            fn set_preference(&self, key: &str, value: &str) -> CoreResult<()> {
                self.inner.set_preference(key, value)
            }
            fn get_preference(&self, key: &str) -> CoreResult<Option<String>> {
                self.inner.get_preference(key)
            }
            fn clear_message_cache(&self) -> CoreResult<()> {
                if self.fail_clear.get() {
                    return Err(CoreError::Storage(
                        "injected clear_message_cache failure".into(),
                    ));
                }
                self.inner.clear_message_cache()
            }
            fn clear_all(&self) -> CoreResult<()> {
                if self.fail_clear.get() {
                    return Err(CoreError::Storage("injected clear_all failure".into()));
                }
                self.inner.clear_all()
            }
            fn reset_for_owner(
                &self,
                owner_pref_key: &str,
                owner_value: &str,
                adopted_pref_key: &str,
            ) -> CoreResult<()> {
                if self.fail_clear.get() {
                    return Err(CoreError::Storage(
                        "injected reset_for_owner failure".into(),
                    ));
                }
                self.inner
                    .reset_for_owner(owner_pref_key, owner_value, adopted_pref_key)
            }
        }

        let db = FailingClearStore {
            inner: SqliteLocalStore::open_in_memory().expect("in-memory sqlite"),
            fail_clear: Cell::new(false),
        };
        let mut io = fresh_io_state();
        let (user_a, user_b) = (Uuid::new_v4(), Uuid::new_v4());
        let ch = Uuid::new_v4();

        // Account A writes private draft.
        assert!(prepare_session_io_with(
            &mut io,
            &db,
            1,
            Some(user_a),
            true,
            || 1,
            || 0,
            || (1, Some(user_a)),
        ));
        db.save_draft(&LocalDraftRecord {
            channel_id: ch,
            owner_user_id: Some(user_a),
            text: "A-only".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        })
        .unwrap();

        // Inject SQLite clear/reset failure on cross-account switch to B.
        db.fail_clear.set(true);

        // Case 1: pending wipe fails -> B must be denied (fail-closed) and verified_owner unchanged.
        for is_write in [false, true] {
            assert!(
                !prepare_session_io_with(
                    &mut io,
                    &db,
                    2,
                    Some(user_b),
                    is_write,
                    || 2,
                    || 2,
                    || (2, Some(user_b)),
                ),
                "B must be denied when pending wipe fails (is_write={is_write})"
            );
            assert_ne!(io.verified_owner, Some(user_b));
            assert_eq!(io.last_wiped_gen, 0);
        }

        // Case 2: owner mismatch reset fails (e.g., cold restart with stored owner A) -> B denied.
        let mut restart_io = fresh_io_state();
        for is_write in [false, true] {
            assert!(
                !prepare_session_io_with(
                    &mut restart_io,
                    &db,
                    2,
                    Some(user_b),
                    is_write,
                    || 2,
                    || 0,
                    || (2, Some(user_b)),
                ),
                "B must be denied when owner reset fails (is_write={is_write})"
            );
            assert_ne!(restart_io.verified_owner, Some(user_b));
            assert_eq!(
                db_pref(&db, CACHE_OWNER_PREF_KEY).as_deref(),
                Some(user_a.to_string().as_str())
            );
        }

        // Once SQLite recovers, B's atomic reset wipes A-only and grants B clean access.
        db.fail_clear.set(false);
        assert!(prepare_session_io_with(
            &mut restart_io,
            &db,
            2,
            Some(user_b),
            false,
            || 2,
            || 0,
            || (2, Some(user_b)),
        ));
        assert_eq!(restart_io.verified_owner, Some(user_b));
        assert_eq!(
            db_pref(&db, CACHE_OWNER_PREF_KEY).as_deref(),
            Some(user_b.to_string().as_str())
        );
        assert_eq!(db.load_draft(ch).unwrap(), None);
    }

    #[test]
    fn clear_native_message_cache_propagates_storage_and_session_errors() {
        use oarchat_core::store::SqliteLocalStore;
        use oarchat_core::{CoreError, CoreResult};
        use std::cell::Cell;

        struct FailingCacheClearStore {
            inner: SqliteLocalStore,
            fail_clear: Cell<bool>,
        }
        impl LocalStore for FailingCacheClearStore {
            fn upsert_channels(&self, channels: &[ChannelDto]) -> CoreResult<()> {
                self.inner.upsert_channels(channels)
            }
            fn sync_workspace_channels(
                &self,
                workspace_id: Uuid,
                channels: &[ChannelDto],
            ) -> CoreResult<Vec<Uuid>> {
                self.inner.sync_workspace_channels(workspace_id, channels)
            }
            fn list_channels(&self, workspace_id: Uuid) -> CoreResult<Vec<ChannelDto>> {
                self.inner.list_channels(workspace_id)
            }
            fn purge_channel(&self, channel_id: Uuid) -> CoreResult<()> {
                self.inner.purge_channel(channel_id)
            }
            fn upsert_messages(&self, messages: &[MessageDto]) -> CoreResult<()> {
                self.inner.upsert_messages(messages)
            }
            fn list_channel_messages(
                &self,
                channel_id: Uuid,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.list_channel_messages(channel_id, limit)
            }
            fn prune_channel_messages(
                &self,
                channel_id: Uuid,
                keep_latest: usize,
            ) -> CoreResult<usize> {
                self.inner.prune_channel_messages(channel_id, keep_latest)
            }
            fn search_local_messages(
                &self,
                workspace_id: Option<Uuid>,
                query: &str,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.search_local_messages(workspace_id, query, limit)
            }
            fn enqueue_outbox(&self, entry: &OutboxEntry) -> CoreResult<()> {
                self.inner.enqueue_outbox(entry)
            }
            fn list_outbox(&self) -> CoreResult<Vec<OutboxEntry>> {
                self.inner.list_outbox()
            }
            fn remove_outbox(&self, client_msg_id: Uuid) -> CoreResult<()> {
                self.inner.remove_outbox(client_msg_id)
            }
            fn save_draft(&self, draft: &LocalDraftRecord) -> CoreResult<()> {
                self.inner.save_draft(draft)
            }
            fn load_draft(&self, channel_id: Uuid) -> CoreResult<Option<LocalDraftRecord>> {
                self.inner.load_draft(channel_id)
            }
            fn delete_draft(&self, channel_id: Uuid) -> CoreResult<()> {
                self.inner.delete_draft(channel_id)
            }
            fn set_preference(&self, key: &str, value: &str) -> CoreResult<()> {
                self.inner.set_preference(key, value)
            }
            fn get_preference(&self, key: &str) -> CoreResult<Option<String>> {
                self.inner.get_preference(key)
            }
            fn clear_message_cache(&self) -> CoreResult<()> {
                if self.fail_clear.get() {
                    return Err(CoreError::Storage("disk I/O error".into()));
                }
                self.inner.clear_message_cache()
            }
            fn clear_all(&self) -> CoreResult<()> {
                self.inner.clear_all()
            }
            fn reset_for_owner(
                &self,
                owner_pref_key: &str,
                owner_value: &str,
                adopted_pref_key: &str,
            ) -> CoreResult<()> {
                self.inner
                    .reset_for_owner(owner_pref_key, owner_value, adopted_pref_key)
            }
        }

        let db = FailingCacheClearStore {
            inner: SqliteLocalStore::open_in_memory().expect("in-memory sqlite"),
            fail_clear: Cell::new(false),
        };
        let mut io = fresh_io_state();
        let uid = Uuid::new_v4();
        let ch = Uuid::new_v4();

        // 1. Missing native store returns Err instead of silently succeeding.
        let none_db: Option<&FailingCacheClearStore> = None;
        assert!(
            clear_native_message_cache_with(
                &mut io,
                none_db,
                1,
                Some(uid),
                || 1,
                || 0,
                || (1, Some(uid)),
            )
            .is_err()
        );

        // Seed cached message for user.
        assert!(prepare_session_io_with(
            &mut io,
            &db,
            1,
            Some(uid),
            true,
            || 1,
            || 0,
            || (1, Some(uid)),
        ));
        let msg_id = Uuid::new_v4();
        db.upsert_messages(&[MessageDto {
            id: msg_id,
            channel_id: ch,
            parent_id: None,
            sender_id: uid,
            sender_name: "Tester".into(),
            webhook: false,
            seq: 1,
            body: serde_json::json!({"text": "cached-hello"}),
            client_msg_id: msg_id,
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        }])
        .unwrap();
        assert_eq!(db.list_channel_messages(ch, 10).unwrap().len(), 1);

        // 2. Stale session / prepare_session_io_with == false returns Err and leaves cache intact.
        assert!(
            clear_native_message_cache_with(
                &mut io,
                Some(&db),
                1,
                Some(uid),
                || 2,
                || 0,
                || (2, Some(uid)),
            )
            .is_err()
        );
        assert_eq!(db.list_channel_messages(ch, 10).unwrap().len(), 1);

        // 3. SQLite clear_message_cache() failure propagates Err instead of returning Ok(()).
        db.fail_clear.set(true);
        assert!(
            clear_native_message_cache_with(
                &mut io,
                Some(&db),
                1,
                Some(uid),
                || 1,
                || 0,
                || (1, Some(uid)),
            )
            .is_err()
        );
        assert_eq!(db.list_channel_messages(ch, 10).unwrap().len(), 1);

        // 4. Retry after recovery succeeds and clears cached messages.
        db.fail_clear.set(false);
        assert!(
            clear_native_message_cache_with(
                &mut io,
                Some(&db),
                1,
                Some(uid),
                || 1,
                || 0,
                || (1, Some(uid)),
            )
            .is_ok()
        );
        assert!(db.list_channel_messages(ch, 10).unwrap().is_empty());
    }

    #[test]
    fn sort_msgs_keeps_channel_id_primary_and_hydrate_dedups_by_client_key() {
        let ch_a = Uuid::from_u128(1);
        let ch_b = Uuid::from_u128(2);
        let now = Utc::now();
        let mk = |id: u128, ch: Uuid, seq: i64| {
            let mut m = ChatMessageItem::new_base(
                Uuid::from_u128(id),
                ch,
                None,
                "Alice",
                format!("m-{id}"),
                now,
                "Today",
            );
            m.seq = seq;
            m
        };
        let mut msgs = vec![
            mk(10, ch_b, 1),
            mk(11, ch_a, 5),
            mk(12, ch_a, 2),
            mk(13, ch_b, 3),
        ];
        sort_msgs(&mut msgs);
        let ordered: Vec<(Uuid, i64)> = msgs.iter().map(|m| (m.channel_id, m.seq)).collect();
        assert_eq!(
            ordered,
            vec![(ch_a, 2), (ch_a, 5), (ch_b, 1), (ch_b, 3)],
            "sort_msgs must group by channel_id first to preserve partition_point ordering"
        );
    }

    #[test]
    fn same_uuid_different_origin_isolates_sqlite_and_outbox_without_boot_snapshot() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let uid = Uuid::from_u128(0xAA11_BB22);
        let ws_a = Uuid::from_u128(0xAA01);
        let ch_a = Uuid::from_u128(0xAA02);
        let origin_a = "https://server-a.example/Team";
        let origin_b = "https://server-b.example/Team";

        // Gen 1 on Origin A: prepare, write channel, draft, and outbox entry for `uid`.
        let bind_a = DesiredCacheBinding {
            sgen: 1,
            owner: Some(uid),
            origin: Some(origin_a.into()),
        };
        assert!(prepare_session_io_with_origin(
            &mut io,
            &db,
            1,
            Some(uid),
            Some(origin_a),
            true,
            || 1,
            || 0,
            || bind_a.clone(),
        ));
        assert_eq!(
            db_pref(&db, CACHE_ORIGIN_PREF_KEY).as_deref(),
            Some("https://server-a.example/Team")
        );
        db.upsert_channels(&[sample_channel(ws_a, ch_a, "origin-a-secret")])
            .unwrap();
        db.save_draft(&LocalDraftRecord {
            channel_id: ch_a,
            owner_user_id: Some(uid),
            text: "server A confidential draft".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        })
        .unwrap();
        db.enqueue_outbox(&OutboxEntry {
            client_msg_id: Uuid::new_v4(),
            user_id: Some(uid),
            channel_id: ch_a,
            parent_id: None,
            text: "server A queued message".into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: Utc::now(),
            attempts: 1,
        })
        .unwrap();

        // An unbound call (`origin: None`) for the same UUID must fail closed against an
        // origin-stamped SQLite DB instead of skipping origin verification.
        let unbound_same_uid = DesiredCacheBinding {
            sgen: 2,
            owner: Some(uid),
            origin: None,
        };
        assert!(
            !prepare_session_io_with_origin(
                &mut io,
                &db,
                2,
                Some(uid),
                None,
                false,
                || 2,
                || 0,
                || unbound_same_uid.clone(),
            ),
            "unbound origin must not skip verification on an origin-stamped DB"
        );

        // Gen 2: SAME user UUID signs into Origin B (with NO boot snapshot on disk).
        // Background prepare must detect origin mismatch, reset SQLite (wiping Origin A's
        // channels, drafts, and outbox), and stamp Origin B.
        let bind_b = DesiredCacheBinding {
            sgen: 2,
            owner: Some(uid),
            origin: Some(origin_b.into()),
        };
        assert!(prepare_session_io_with_origin(
            &mut io,
            &db,
            2,
            Some(uid),
            Some(origin_b),
            true,
            || 2,
            || 0,
            || bind_b.clone(),
        ));
        assert_eq!(
            db_pref(&db, CACHE_ORIGIN_PREF_KEY).as_deref(),
            Some("https://server-b.example/Team")
        );
        assert!(
            db.list_channels(ws_a).unwrap().is_empty(),
            "Origin A channels must be wiped when same UUID binds Origin B"
        );
        assert!(
            db.load_draft(ch_a).unwrap().is_none(),
            "Origin A draft must be wiped when same UUID binds Origin B"
        );
        assert!(
            db.list_outbox().unwrap().is_empty(),
            "Origin A outbox must be wiped so it can never flush to Origin B"
        );
    }

    #[test]
    fn persisted_link_previews_enforce_7d_ttl_cap_and_clear_cache_wipe() {
        let now_ts = Utc::now().timestamp();
        let mut records = Vec::new();
        // Expired > 7d entry must be pruned on upsert/decode
        upsert_persisted_link_preview_vec(
            &mut records,
            PersistedLinkPreviewRecord {
                url: "https://expired.example/old".into(),
                host: "expired.example".into(),
                provider: "web".into(),
                site_name: String::new(),
                title: "Old".into(),
                description: String::new(),
                remote_image_path: None,
                image_kind: None,
                remote_avatar_path: None,
                cached_at_ts: now_ts - LINK_PREVIEW_DISK_TTL_SECS - 60,
            },
            now_ts,
        );
        // Push MAX + 10 entries -> must cap strictly at MAX_PERSISTED_LINK_PREVIEWS, evicting oldest
        for i in 0..(MAX_PERSISTED_LINK_PREVIEWS + 10) {
            upsert_persisted_link_preview_vec(
                &mut records,
                PersistedLinkPreviewRecord {
                    url: format!("https://example.com/item/{i}"),
                    host: "example.com".into(),
                    provider: "web".into(),
                    site_name: "Example".into(),
                    title: format!("Title {i}"),
                    description: String::new(),
                    remote_image_path: Some(format!(
                        "/v1/links/image?url=https%3A%2F%2Fexample.com%2F{i}.png"
                    )),
                    image_kind: None,
                    remote_avatar_path: None,
                    cached_at_ts: now_ts,
                },
                now_ts,
            );
        }
        assert_eq!(records.len(), MAX_PERSISTED_LINK_PREVIEWS);
        assert!(
            records
                .iter()
                .all(|r| r.url != "https://expired.example/old")
        );
        assert!(
            records
                .iter()
                .all(|r| r.url != "https://example.com/item/0")
        );
        assert_eq!(
            records.last().map(|r| r.url.as_str()),
            Some("https://example.com/item/265")
        );

        let encoded = serde_json::to_string(&records).unwrap();
        let decoded = decode_persisted_link_previews(Some(&encoded), now_ts);
        assert_eq!(decoded.len(), MAX_PERSISTED_LINK_PREVIEWS);

        // Clearing native message cache must also wipe persisted link preview metadata.
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let uid = Uuid::from_u128(0xCC01);
        let origin = "https://chat.example";
        let binding = DesiredCacheBinding {
            sgen: 1,
            owner: Some(uid),
            origin: Some(origin.into()),
        };
        assert!(prepare_session_io_with_origin(
            &mut io,
            &db,
            1,
            Some(uid),
            Some(origin),
            true,
            || 1,
            || 0,
            || binding.clone(),
        ));
        db.set_preference(LINK_PREVIEWS_CACHE_PREF_KEY, &encoded)
            .unwrap();
        assert!(
            !decode_persisted_link_previews(
                db_pref(&db, LINK_PREVIEWS_CACHE_PREF_KEY).as_deref(),
                now_ts
            )
            .is_empty()
        );
        clear_native_message_cache_with_origin(
            &mut io,
            Some(&db),
            1,
            Some(uid),
            || 1,
            || 0,
            || binding.clone(),
        )
        .unwrap();
        assert!(
            decode_persisted_link_previews(
                db_pref(&db, LINK_PREVIEWS_CACHE_PREF_KEY).as_deref(),
                now_ts
            )
            .is_empty(),
            "clear_message_cache must wipe persisted link preview metadata"
        );
    }

    #[test]
    fn hide_channel_preserves_sqlite_draft_outbox_and_messages_across_workspace_sync() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let ws = Uuid::from_u128(0xDD01);
        let ch_keep = Uuid::from_u128(0xDD02);
        let ch_dm = Uuid::from_u128(0xDD03);
        let uid = Uuid::from_u128(0xDD04);

        db.upsert_channels(&[
            sample_channel(ws, ch_keep, "general"),
            sample_channel(ws, ch_dm, "Bob"),
        ])
        .unwrap();
        db.upsert_messages(&[MessageDto {
            id: Uuid::from_u128(0xDD10),
            channel_id: ch_dm,
            parent_id: None,
            sender_id: uid,
            sender_name: "Bob".into(),
            webhook: false,
            seq: 1,
            body: json!({ "text": "keep offline dm history" }),
            client_msg_id: Uuid::from_u128(0xDD10),
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        }])
        .unwrap();
        db.save_draft(&LocalDraftRecord {
            channel_id: ch_dm,
            owner_user_id: Some(uid),
            text: "unsent dm draft".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        })
        .unwrap();
        db.enqueue_outbox(&OutboxEntry {
            client_msg_id: Uuid::from_u128(0xDD11),
            user_id: Some(uid),
            channel_id: ch_dm,
            parent_id: None,
            text: "queued dm message".into(),
            attachments: Vec::new(),
            mention_user_ids: Vec::new(),
            reply_to_message_id: None,
            created_at: Utc::now(),
            attempts: 1,
        })
        .unwrap();

        // Hide DM (reversible): removes ONLY the channel listing row, NOT messages/drafts/outbox.
        assert!(apply_native_channel_hide(&mut io, &db, ch_dm, 10));
        // Subsequent workspace channel sync (without hidden DM) must NOT wipe the preserved data!
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![sample_channel(ws, ch_keep, "general")],
            11,
        ));
        assert_eq!(db.list_channels(ws).unwrap().len(), 1);
        assert_eq!(
            db.list_channel_messages(ch_dm, 10).unwrap().len(),
            1,
            "hidden DM offline message history must stay intact"
        );
        assert_eq!(
            db.load_draft(ch_dm).unwrap().map(|d| d.text),
            Some("unsent dm draft".to_string()),
            "hidden DM local draft must stay intact"
        );
        assert_eq!(
            db.list_outbox_for_channel(ch_dm).unwrap().len(),
            1,
            "hidden DM pending outbox must stay intact"
        );
    }

    #[test]
    fn multi_device_or_cold_start_sync_preserves_hidden_direct_data_but_purges_revoked_channels_and_workspaces()
     {
        let dir =
            std::env::temp_dir().join(format!("oarchat_multi_device_hide_sync_{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = SqliteLocalStore::open(&dir.join("cache.sqlite")).unwrap();
        let mut io = fresh_io_state();
        let ws = Uuid::from_u128(0xDD40);
        let uid = Uuid::from_u128(0xDD41);
        let ch_keep = Uuid::from_u128(0xDD42);
        let ch_dm = Uuid::from_u128(0xDD43);
        let ch_priv = Uuid::from_u128(0xDD44);
        let bind = DesiredCacheBinding {
            sgen: 1,
            owner: Some(uid),
            origin: Some("https://api.oarchat.test".into()),
        };
        assert!(prepare_session_io_with_origin(
            &mut io,
            &db,
            1,
            Some(uid),
            Some("https://api.oarchat.test"),
            true,
            || 1,
            || 0,
            || bind.clone(),
        ));
        let mut dm_dto = sample_channel(ws, ch_dm, "Bob");
        dm_dto.kind = "direct".into();
        db.upsert_channels(&[
            sample_channel(ws, ch_keep, "general"),
            dm_dto,
            sample_channel(ws, ch_priv, "secret-team"),
        ])
        .unwrap();
        for (cid, mid, oid, txt) in [
            (ch_dm, 0xDD51_u128, 0xDD61_u128, "dm offline history"),
            (ch_priv, 0xDD52_u128, 0xDD62_u128, "private channel history"),
        ] {
            db.upsert_messages(&[MessageDto {
                id: Uuid::from_u128(mid),
                channel_id: cid,
                parent_id: None,
                sender_id: uid,
                sender_name: "Alice".into(),
                webhook: false,
                seq: 1,
                body: json!({ "text": txt }),
                client_msg_id: Uuid::from_u128(mid),
                created_at: Utc::now(),
                edited_at: None,
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            }])
            .unwrap();
            db.save_draft(&LocalDraftRecord {
                channel_id: cid,
                owner_user_id: Some(uid),
                text: format!("draft for {txt}"),
                mentions: Vec::new(),
                updated_at: Utc::now(),
            })
            .unwrap();
            db.enqueue_outbox(&OutboxEntry {
                client_msg_id: Uuid::from_u128(oid),
                user_id: Some(uid),
                channel_id: cid,
                parent_id: None,
                text: format!("outbox for {txt}"),
                attachments: Vec::new(),
                mention_user_ids: Vec::new(),
                reply_to_message_id: None,
                created_at: Utc::now(),
                attempts: 1,
            })
            .unwrap();
        }

        // Simulate another device hiding `ch_dm` AND removing user from `ch_priv` before
        // this device ever saw a local hide action (or after cold start): sync only returns `ch_keep`.
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![sample_channel(ws, ch_keep, "general")],
            10,
        ));
        // Both `ch_dm` and `ch_priv` are removed from sidebar listing...
        let listed = db.list_channels(ws).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, ch_keep);
        // ...`ch_dm` preserves messages, draft, and outbox (reversible multi-device hide)...
        assert_eq!(db.list_channel_messages(ch_dm, 10).unwrap().len(), 1);
        assert_eq!(
            db.load_draft(ch_dm).unwrap().map(|d| d.text),
            Some("draft for dm offline history".to_string())
        );
        assert_eq!(db.list_outbox_for_channel(ch_dm).unwrap().len(), 1);
        // ...while non-direct `ch_priv` is fully purged!
        assert!(db.list_channel_messages(ch_priv, 10).unwrap().is_empty());
        assert!(db.load_draft(ch_priv).unwrap().is_none());
        assert!(db.list_outbox_for_channel(ch_priv).unwrap().is_empty());

        // Now verify workspace revocation (`preserve_hidden_direct = false`) purges EVEN a direct
        // channel if it is currently listed in that workspace.
        let mut dm_reopened = sample_channel(ws, ch_dm, "Bob");
        dm_reopened.kind = "direct".into();
        db.upsert_channels(&[dm_reopened]).unwrap();
        assert!(apply_native_workspace_channel_sync_with_policy(
            &mut io,
            &db,
            ws,
            Vec::new(),
            12,
            false,
        ));
        assert!(db.list_channels(ws).unwrap().is_empty());
        assert!(db.list_channel_messages(ch_dm, 10).unwrap().is_empty());
        assert!(db.load_draft(ch_dm).unwrap().is_none());
        assert!(db.list_outbox_for_channel(ch_dm).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn single_confirmed_message_upsert_preserves_existing_channel_history() {
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let ch = Uuid::from_u128(0xEE10);
        let uid = Uuid::from_u128(0xEE11);

        // Seed 50 existing cached history messages for an unvisited channel.
        let history: Vec<MessageDto> = (1..=50i64)
            .map(|seq| MessageDto {
                id: Uuid::from_u128(0xEE20_0000 + seq as u128),
                channel_id: ch,
                parent_id: None,
                sender_id: uid,
                sender_name: "Alice".into(),
                webhook: false,
                seq,
                body: json!({ "text": format!("hist-{seq}") }),
                client_msg_id: Uuid::from_u128(0xEE20_0000 + seq as u128),
                created_at: Utc::now(),
                edited_at: None,
                reactions: Vec::new(),
                mentions: Vec::new(),
                reply_count: 0,
                rank: None,
                pinned: false,
                saved: false,
            })
            .collect();
        assert!(apply_native_messages_upsert(&mut io, &db, ch, &history, 1));
        assert_eq!(db.list_channel_messages(ch, 60).unwrap().len(), 50);

        // Upsert a single newly confirmed forwarded message (seq 51).
        let fwd = MessageDto {
            id: Uuid::from_u128(0xEE30_0051),
            channel_id: ch,
            parent_id: None,
            sender_id: uid,
            sender_name: "Alice".into(),
            webhook: false,
            seq: 51,
            body: json!({ "text": "forwarded-51" }),
            client_msg_id: Uuid::from_u128(0xEE30_0051),
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };
        assert!(apply_native_messages_upsert(&mut io, &db, ch, &[fwd], 2));

        // All 50 original cached messages + the 51st forwarded message must be intact.
        let all = db.list_channel_messages(ch, 60).unwrap();
        assert_eq!(all.len(), 51);
        assert_eq!(all.first().map(|m| m.seq), Some(1));
        assert_eq!(all.last().map(|m| m.seq), Some(51));
    }

    #[test]
    fn workspace_members_rail_snapshots_and_replies_survive_reopen_and_wipe_on_owner_switch() {
        let dir = std::env::temp_dir().join(format!("oarchat-update-cache-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let db_path = dir.join("oarchat_nsh.sqlite");
        let ws = Uuid::from_u128(0xAA01);
        let ch = Uuid::from_u128(0xAA02);
        let root_id = Uuid::from_u128(0xAA03);
        let reply_id = Uuid::from_u128(0xAA04);
        let user_a = Uuid::from_u128(0xAA10);
        let user_b = Uuid::from_u128(0xAA20);
        let origin = "https://api.example.test";

        {
            let db = SqliteLocalStore::open(&db_path).expect("open sqlite");
            let mut io = fresh_io_state();
            assert!(prepare_session_io_with_origin(
                &mut io,
                &db,
                1,
                Some(user_a),
                Some(origin),
                true,
                || 1,
                || 0,
                || DesiredCacheBinding {
                    sgen: 1,
                    owner: Some(user_a),
                    origin: Some(origin.into()),
                },
            ));
            let mem = WorkspaceMemberDto {
                user_id: user_a,
                display_name: "Alice".into(),
                avatar_file_id: Some(Uuid::from_u128(0xF001)),
                role: "owner".into(),
                joined_at: Utc::now(),
                last_seen: Some(Utc::now()),
                title: Some("Design".into()),
                status: None,
                deactivated: false,
                profile_version: 1,
            };
            db.set_preference(
                &format!("oarchat.members.{ws}"),
                &serde_json::to_string(&vec![mem]).unwrap(),
            )
            .unwrap();
            db.set_preference(&format!("oarchat.threads.{ws}"), "[]")
                .unwrap();
            db.upsert_messages(&[
                MessageDto {
                    id: root_id,
                    channel_id: ch,
                    parent_id: None,
                    sender_id: user_a,
                    sender_name: "Alice".into(),
                    webhook: false,
                    seq: 1,
                    body: json!({ "text": "parent" }),
                    client_msg_id: root_id,
                    created_at: Utc::now(),
                    edited_at: None,
                    reactions: Vec::new(),
                    mentions: Vec::new(),
                    reply_count: 1,
                    rank: None,
                    pinned: false,
                    saved: false,
                },
                MessageDto {
                    id: reply_id,
                    channel_id: ch,
                    parent_id: Some(root_id),
                    sender_id: user_a,
                    sender_name: "Alice".into(),
                    webhook: false,
                    seq: 2,
                    body: json!({ "text": "cached reply" }),
                    client_msg_id: reply_id,
                    created_at: Utc::now(),
                    edited_at: None,
                    reactions: Vec::new(),
                    mentions: Vec::new(),
                    reply_count: 0,
                    rank: None,
                    pinned: false,
                    saved: false,
                },
            ])
            .unwrap();
            db.checkpoint_wal(true).expect("checkpoint before restart");
        }

        // Simulated post-update launch for SAME user + SAME origin: everything survives!
        let db2 = SqliteLocalStore::open(&db_path).expect("reopen sqlite");
        let mut io2 = fresh_io_state();
        assert!(prepare_session_io_with_origin(
            &mut io2,
            &db2,
            2,
            Some(user_a),
            Some(origin),
            false,
            || 2,
            || 0,
            || DesiredCacheBinding {
                sgen: 2,
                owner: Some(user_a),
                origin: Some(origin.into()),
            },
        ));
        assert!(
            db2.get_preference(&format!("oarchat.members.{ws}"))
                .unwrap()
                .is_some()
        );
        assert_eq!(db2.list_thread_replies(root_id, 10).unwrap().len(), 1);

        // Switching to a DIFFERENT user must fail-closed reset members, rail snapshots, and replies!
        assert!(prepare_session_io_with_origin(
            &mut io2,
            &db2,
            3,
            Some(user_b),
            Some(origin),
            true,
            || 3,
            || 0,
            || DesiredCacheBinding {
                sgen: 3,
                owner: Some(user_b),
                origin: Some(origin.into()),
            },
        ));
        assert!(
            db2.get_preference(&format!("oarchat.members.{ws}"))
                .unwrap()
                .is_none()
        );
        assert!(
            db2.get_preference(&format!("oarchat.threads.{ws}"))
                .unwrap()
                .is_none()
        );
        assert!(db2.list_thread_replies(root_id, 10).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn v2_v9_summary_and_web_idb_key_classification_and_native_purges() {
        let ws = Uuid::from_u128(0xBB01);
        let ch = Uuid::from_u128(0xBB02);
        let user = Uuid::from_u128(0xBB10);
        let origin = "https://api.example.test";

        // V2: Web message-cache clear preserves drafts, tombstones, channels, members, prefs, and owner.
        for clearable in [
            "link_previews",
            &format!("ch_msgs:{ch}"),
            &format!("thread_replies:{ch}"),
            &format!("ch_pinned:{ch}"),
            &format!("ws_files:{ws}"),
            &format!("ws_threads:{ws}"),
            &format!("ws_mentions:{ws}"),
            &format!("ws_saved:{ws}"),
            &format!("ws_later:{ws}"),
            &format!("oarchat.pinned.{ch}"),
            &format!("oarchat.threads.{ws}"),
            &format!("oarchat.mentions.{ws}"),
            &format!("oarchat.saved.{ws}"),
            &format!("oarchat.later.{ws}"),
            &format!("oarchat.files.{ws}"),
        ] {
            assert!(
                is_web_message_cache_idb_key(clearable),
                "expected clearable message/summary IDB key: {clearable}"
            );
        }
        for preserved in [
            "owner",
            "deleted_tombstones",
            "user_prefs_v1",
            &format!("draft:{ch}"),
            &format!("ws_channels:{ws}"),
            &format!("ws_cats:{ws}"),
            &format!("ws_members:{ws}"),
            &format!("ws_billing:{ws}"),
        ] {
            assert!(
                !is_web_message_cache_idb_key(preserved),
                "must preserve durable/non-message IDB key: {preserved}"
            );
        }

        // V9: Native channel purge clears oarchat.pinned.{ch}; clear_native_message_cache clears
        // tracked oarchat.{pinned,threads,mentions,saved,later,files}.* while preserving user_prefs
        // and drafts; workspace purge clears all 8 workspace summary preference keys.
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        assert!(prepare_session_io_with_origin(
            &mut io,
            &db,
            1,
            Some(user),
            Some(origin),
            true,
            || 1,
            || 0,
            || DesiredCacheBinding {
                sgen: 1,
                owner: Some(user),
                origin: Some(origin.into()),
            },
        ));
        assert!(apply_native_workspace_channel_sync(
            &mut io,
            &db,
            ws,
            vec![sample_channel(ws, ch, "general")],
            1,
        ));
        db.set_preference("oarchat.user_prefs.v1", r#"{"theme":"dark"}"#)
            .unwrap();
        let draft = LocalDraftRecord {
            channel_id: ch,
            owner_user_id: Some(user),
            text: "keep my draft".into(),
            mentions: Vec::new(),
            updated_at: Utc::now(),
        };
        assert!(apply_native_draft_write(&mut io, &db, ch, Some(&draft), 2));

        let pinned_key = format!("oarchat.pinned.{ch}");
        db.set_preference(&pinned_key, r#"[{"id":"p1"}]"#).unwrap();
        record_native_summary_pref_key(&mut io, &db, &pinned_key);
        for prefix in ["threads", "mentions", "saved", "later", "files"] {
            let k = format!("oarchat.{prefix}.{ws}");
            db.set_preference(&k, r#"[{"x":1}]"#).unwrap();
            record_native_summary_pref_key(&mut io, &db, &k);
        }
        for prefix in ["members", "billing", "cats"] {
            db.set_preference(&format!("oarchat.{prefix}.{ws}"), r#"[{"keep":1}]"#)
                .unwrap();
        }

        // Clear Cache clears pinned/threads/mentions/saved/later/files but preserves drafts & user_prefs.
        clear_native_message_cache_with_origin(
            &mut io,
            Some(&db),
            1,
            Some(user),
            || 1,
            || 0,
            || DesiredCacheBinding {
                sgen: 1,
                owner: Some(user),
                origin: Some(origin.into()),
            },
        )
        .expect("clear_native_message_cache_with_origin");
        assert_eq!(db.get_preference(&pinned_key).unwrap().as_deref(), Some(""));
        for prefix in ["threads", "mentions", "saved", "later", "files"] {
            assert_eq!(
                db.get_preference(&format!("oarchat.{prefix}.{ws}"))
                    .unwrap()
                    .as_deref(),
                Some(""),
                "clear cache must clear oarchat.{prefix}.{ws}"
            );
        }
        assert_eq!(
            db.load_draft(ch).unwrap().map(|d| d.text),
            Some("keep my draft".to_string())
        );
        assert_eq!(
            db.get_preference("oarchat.user_prefs.v1")
                .unwrap()
                .as_deref(),
            Some(r#"{"theme":"dark"}"#)
        );

        // Channel purge clears oarchat.pinned.{ch}.
        db.set_preference(&pinned_key, r#"[{"id":"p2"}]"#).unwrap();
        assert!(apply_native_channel_purge(&mut io, &db, ch, 10));
        assert_eq!(db.get_preference(&pinned_key).unwrap().as_deref(), Some(""));

        // Workspace purge clears all 8 workspace summary preference keys.
        for prefix in WORKSPACE_SUMMARY_PREF_PREFIXES {
            db.set_preference(&format!("oarchat.{prefix}.{ws}"), r#"[{"v":2}]"#)
                .unwrap();
        }
        assert!(apply_native_workspace_purge(&mut io, &db, ws, 20));
        for prefix in WORKSPACE_SUMMARY_PREF_PREFIXES {
            assert_eq!(
                db.get_preference(&format!("oarchat.{prefix}.{ws}"))
                    .unwrap()
                    .as_deref(),
                Some(""),
                "workspace purge must clear oarchat.{prefix}.{ws}"
            );
        }
    }

    #[test]
    fn r2_2_web_upsert_channel_dto_if_cached_never_wipes_unhydrated_or_on_reply() {
        let ch = Uuid::from_u128(0xC201);
        let uid = Uuid::from_u128(0xC202);
        let mk_dto = |id: u128, seq: i64, parent_id: Option<Uuid>, text: &str| MessageDto {
            id: Uuid::from_u128(id),
            channel_id: ch,
            parent_id,
            sender_id: uid,
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body: json!({ "text": text }),
            client_msg_id: Uuid::from_u128(id),
            created_at: Utc::now(),
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };

        let mut channel_dtos: std::collections::HashMap<Uuid, Vec<MessageDto>> =
            std::collections::HashMap::new();
        let mut deleted: HashSet<Uuid> = HashSet::new();

        // 1. Unhydrated channel: neither a root message nor a thread reply may create `[]` or `[dto]`.
        assert!(
            upsert_channel_dto_if_cached_in_map(
                &mut channel_dtos,
                &deleted,
                false,
                ch,
                mk_dto(0xC210, 10, None, "unhydrated-root"),
            )
            .is_none(),
            "unhydrated channel must return None and never overwrite IDB with [dto]"
        );
        assert!(
            !channel_dtos.contains_key(&ch),
            "unhydrated channel must not be inserted into channel_dtos"
        );
        assert!(
            upsert_channel_dto_if_cached_in_map(
                &mut channel_dtos,
                &deleted,
                false,
                ch,
                mk_dto(
                    0xC211,
                    11,
                    Some(Uuid::from_u128(0xC210)),
                    "unhydrated-reply"
                ),
            )
            .is_none()
        );
        assert!(!channel_dtos.contains_key(&ch));

        // 2. Hydrate channel with 2 existing root messages.
        let m1 = mk_dto(0xC221, 1, None, "first");
        let m2 = mk_dto(0xC222, 2, None, "second");
        channel_dtos.insert(ch, vec![m1.clone(), m2.clone()]);

        // 3. Thread reply on a hydrated channel must return None and never clear `ch_msgs:{cid}`.
        assert!(
            upsert_channel_dto_if_cached_in_map(
                &mut channel_dtos,
                &deleted,
                false,
                ch,
                mk_dto(0xC223, 3, Some(m1.id), "reply-to-first"),
            )
            .is_none(),
            "thread reply must not trigger ch_msgs overwrite"
        );
        assert_eq!(channel_dtos[&ch].len(), 2);

        // 4. Tombstoned or superseded root updates return None without mutating hydrated cache.
        let tomb_id = Uuid::from_u128(0xC224);
        deleted.insert(tomb_id);
        assert!(
            upsert_channel_dto_if_cached_in_map(
                &mut channel_dtos,
                &deleted,
                false,
                ch,
                mk_dto(0xC224, 4, None, "deleted-root"),
            )
            .is_none()
        );
        assert!(
            upsert_channel_dto_if_cached_in_map(
                &mut channel_dtos,
                &deleted,
                true,
                ch,
                mk_dto(0xC225, 5, None, "superseded-root"),
            )
            .is_none()
        );
        assert_eq!(channel_dtos[&ch].len(), 2);

        // 5. New root message on hydrated channel appends cleanly while preserving history.
        let updated = upsert_channel_dto_if_cached_in_map(
            &mut channel_dtos,
            &deleted,
            false,
            ch,
            mk_dto(0xC226, 3, None, "third"),
        )
        .expect("root message on hydrated channel must return updated snapshot");
        assert_eq!(updated.len(), 3);
        assert_eq!(
            updated.iter().map(|m| m.seq).collect::<Vec<_>>(),
            vec![1, 2, 3]
        );

        // 6. Updating an existing root message updates in-place and preserves sibling messages.
        let edited = upsert_channel_dto_if_cached_in_map(
            &mut channel_dtos,
            &deleted,
            false,
            ch,
            mk_dto(0xC222, 2, None, "second-edited"),
        )
        .expect("in-place root edit must return updated snapshot");
        assert_eq!(edited.len(), 3);
        assert_eq!(edited[1].id, m2.id);
        assert_eq!(edited[1].body["text"], "second-edited");
        assert_eq!(edited[0].id, m1.id);
        assert_eq!(edited[2].id, Uuid::from_u128(0xC226));
    }

    #[test]
    fn r2_10_staged_web_idb_write_drops_stale_pre_clear_and_pre_delete_entries() {
        let ch_key = format!("ch_msgs:{}", Uuid::from_u128(0xD101));
        let thread_key = format!("thread_replies:{}", Uuid::from_u128(0xD102));
        let draft_key = format!("draft:{}", Uuid::from_u128(0xD101));
        let other_draft = format!("draft:{}", Uuid::from_u128(0xD103));
        let mut deleted_gens: std::collections::HashMap<String, u64> =
            std::collections::HashMap::new();

        // Before any clear/delete, staged writes survive.
        assert!(!should_drop_staged_web_idb_write(
            &ch_key,
            1,
            0,
            &deleted_gens
        ));
        assert!(!should_drop_staged_web_idb_write(
            &draft_key,
            1,
            0,
            &deleted_gens
        ));

        // Cache clear at gen=5 drops pre-clear message-cache writes (<=5) but preserves drafts.
        assert!(should_drop_staged_web_idb_write(
            &ch_key,
            4,
            5,
            &deleted_gens
        ));
        assert!(should_drop_staged_web_idb_write(
            &thread_key,
            5,
            5,
            &deleted_gens
        ));
        assert!(should_drop_staged_web_idb_write(
            "link_previews",
            3,
            5,
            &deleted_gens
        ));
        assert!(
            !should_drop_staged_web_idb_write(&draft_key, 4, 5, &deleted_gens),
            "cache clear must not drop non-message durable keys like drafts"
        );
        // Newer post-clear message-cache write (gen=6 > 5) survives.
        assert!(!should_drop_staged_web_idb_write(
            &ch_key,
            6,
            5,
            &deleted_gens
        ));

        // Explicit key deletion at gen=8 drops pre-delete writes for that exact key only.
        record_web_idb_deleted_key_gen(&mut deleted_gens, draft_key.clone(), 8, 5);
        record_web_idb_deleted_key_gen(&mut deleted_gens, ch_key.clone(), 8, 5);
        assert!(should_drop_staged_web_idb_write(
            &draft_key,
            7,
            5,
            &deleted_gens
        ));
        assert!(should_drop_staged_web_idb_write(
            &ch_key,
            8,
            5,
            &deleted_gens
        ));
        assert!(
            !should_drop_staged_web_idb_write(&other_draft, 7, 5, &deleted_gens),
            "unrelated key must not be affected by per-key deletion"
        );
        // Post-delete newer writes (gen=9 > 8) survive.
        assert!(!should_drop_staged_web_idb_write(
            &draft_key,
            9,
            5,
            &deleted_gens
        ));
        assert!(!should_drop_staged_web_idb_write(
            &ch_key,
            9,
            5,
            &deleted_gens
        ));

        // Cross-session monotonicity: retaining `deleted_gens` across an old-session wipe
        // still drops a drained write from the current session (`gen=10`) deleted at `gen=11`
        // while never dropping a subsequent session's write (`gen=12 > 11`).
        record_web_idb_deleted_key_gen(&mut deleted_gens, draft_key.clone(), 11, 5);
        assert!(
            should_drop_staged_web_idb_write(&draft_key, 10, 5, &deleted_gens),
            "drained write older than retained deleted_key_gen must stay dropped after old-session wipe"
        );
        assert!(
            !should_drop_staged_web_idb_write(&draft_key, 12, 5, &deleted_gens),
            "retained deleted_key_gens must never block higher-generation writes from a newer session"
        );
    }

    #[test]
    fn notebook_web_cache_merge_preserves_siblings_and_deletes_target() {
        use oarchat_protocol::notebook::{NotebookFolderDto, NotebookNoteDto};
        use std::collections::{HashMap, HashSet};

        let ws = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let n1 = Uuid::new_v4();
        let n2 = Uuid::new_v4();
        let now = chrono::Utc::now();

        let mk_note = |id: Uuid, ver: i64| NotebookNoteDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            scope: "private".into(),
            channel_id: None,
            archived_channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: format!("ct_{ver}"),
            ciphertext_nonce_b64: "nonce".into(),
            content_size_bytes: 16,
            version: ver,
            trashed_at: None,
            created_at: now,
            updated_at: now,
            member_count: 1,
            envelope: None,
        };

        let mut notes_map: HashMap<Uuid, HashMap<Uuid, NotebookNoteDto>> = HashMap::new();
        let mut deleted_notes: HashSet<Uuid> = HashSet::new();
        merge_notebook_notes_in_map(&mut notes_map, &mut deleted_notes, vec![mk_note(n1, 1)]);
        // Single-note upsert for n2 MUST preserve sibling n1 (P1 #10 regression)
        merge_notebook_notes_in_map(&mut notes_map, &mut deleted_notes, vec![mk_note(n2, 1)]);
        assert_eq!(notes_map[&ws].len(), 2);
        assert!(notes_map[&ws].contains_key(&n1));
        assert!(notes_map[&ws].contains_key(&n2));

        // Updating n1 preserves n2 and advances n1 version
        merge_notebook_notes_in_map(&mut notes_map, &mut deleted_notes, vec![mk_note(n1, 2)]);
        assert_eq!(notes_map[&ws].len(), 2);
        assert_eq!(notes_map[&ws][&n1].version, 2);

        // Deleting n1 removes ONLY n1 and records deletion tombstone
        let affected = remove_notebook_note_in_map(&mut notes_map, &mut deleted_notes, ws, n1);
        assert_eq!(affected.len(), 1);
        assert_eq!(affected[0].0, ws);
        assert_eq!(affected[0].1.len(), 1);
        assert_eq!(affected[0].1[0].id, n2);
        assert!(deleted_notes.contains(&n1));

        // Same invariant for encrypted folders
        let f1 = Uuid::new_v4();
        let f2 = Uuid::new_v4();
        let mk_folder = |id: Uuid, ver: i64| NotebookFolderDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            parent_folder_id: None,
            sort_order: 0,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: format!("fct_{ver}"),
            ciphertext_nonce_b64: "fnonce".into(),
            version: ver,
            created_at: now,
            updated_at: now,
        };
        let mut folders_map: HashMap<Uuid, HashMap<Uuid, NotebookFolderDto>> = HashMap::new();
        let mut deleted_folders: HashSet<Uuid> = HashSet::new();
        merge_notebook_folders_in_map(
            &mut folders_map,
            &mut deleted_folders,
            vec![mk_folder(f1, 1)],
        );
        merge_notebook_folders_in_map(
            &mut folders_map,
            &mut deleted_folders,
            vec![mk_folder(f2, 1)],
        );
        assert_eq!(folders_map[&ws].len(), 2);
        let f_affected =
            remove_notebook_folder_in_map(&mut folders_map, &mut deleted_folders, ws, f1);
        assert_eq!(f_affected.len(), 1);
        assert_eq!(f_affected[0].1.len(), 1);
        assert_eq!(f_affected[0].1[0].id, f2);
        assert!(deleted_folders.contains(&f1));
    }

    #[test]
    fn wave2_notebook_clear_gen_and_atomic_sqlite_replace() {
        use oarchat_protocol::notebook::{NotebookFolderDto, NotebookNoteDto};

        let ws = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let deleted_gens = std::collections::HashMap::new();

        // #041: Staged Web IDB notebook writes (nb_vault./nb_notes./nb_folders.) must be
        // dropped when enqueued_gen <= notebook_clear_gen, unaffected by message cache_clear_gen.
        for nb_key in [
            format!("nb_vault.{owner}"),
            format!("nb_notes.{ws}"),
            format!("nb_folders.{ws}"),
        ] {
            assert!(is_web_notebook_cache_idb_key(&nb_key));
            assert!(
                should_drop_staged_web_idb_write_with_nb(&nb_key, 4, 0, 5, &deleted_gens),
                "stale write enqueued before clear_notebook_cache_async must be dropped: {nb_key}"
            );
            assert!(
                should_drop_staged_web_idb_write_with_nb(&nb_key, 5, 0, 5, &deleted_gens),
                "write at exact clear_gen must be dropped: {nb_key}"
            );
            assert!(
                !should_drop_staged_web_idb_write_with_nb(&nb_key, 6, 99, 5, &deleted_gens),
                "newer notebook write must survive even if message cache_clear_gen is higher: {nb_key}"
            );
        }
        // Non-notebook keys are NOT dropped by notebook_clear_gen.
        assert!(!should_drop_staged_web_idb_write_with_nb(
            &format!("draft:{ws}"),
            2,
            0,
            10,
            &deleted_gens
        ));

        // #040: Single-transaction replace_notebook_workspace_cache / notes / folders in SQLite.
        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let now = chrono::Utc::now();
        let mk_note = |id: Uuid, ver: i64| NotebookNoteDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            scope: "private".into(),
            channel_id: None,
            archived_channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: format!("ct_{ver}"),
            ciphertext_nonce_b64: "nonce".into(),
            content_size_bytes: 16,
            version: ver,
            trashed_at: None,
            created_at: now,
            updated_at: now,
            member_count: 1,
            envelope: None,
        };
        let mk_folder = |id: Uuid, ver: i64| NotebookFolderDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            parent_folder_id: None,
            sort_order: 0,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: format!("fct_{ver}"),
            ciphertext_nonce_b64: "fnonce".into(),
            version: ver,
            created_at: now,
            updated_at: now,
        };
        let (n1, n2, n3) = (Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4());
        let (f1, f2) = (Uuid::new_v4(), Uuid::new_v4());
        db.replace_notebook_workspace_cache(
            ws,
            &[mk_note(n1, 1), mk_note(n2, 1)],
            &[mk_folder(f1, 1)],
        )
        .unwrap();
        assert_eq!(db.list_notebook_notes(ws).unwrap().len(), 2);
        assert_eq!(db.list_notebook_folders(ws).unwrap().len(), 1);

        // Authoritative replace prunes n2 and adds n3 + f2 atomically.
        db.replace_notebook_workspace_cache(
            ws,
            &[mk_note(n1, 2), mk_note(n3, 1)],
            &[mk_folder(f2, 1)],
        )
        .unwrap();
        let listed_notes: HashSet<Uuid> = db
            .list_notebook_notes(ws)
            .unwrap()
            .into_iter()
            .map(|n| n.id)
            .collect();
        assert_eq!(listed_notes, HashSet::from([n1, n3]));
        let listed_folders: HashSet<Uuid> = db
            .list_notebook_folders(ws)
            .unwrap()
            .into_iter()
            .map(|f| f.id)
            .collect();
        assert_eq!(listed_folders, HashSet::from([f2]));

        // Notes-only replace leaves folders intact; folders-only replace leaves notes intact.
        db.replace_notebook_notes_cache(ws, &[mk_note(n3, 2)])
            .unwrap();
        assert_eq!(db.list_notebook_notes(ws).unwrap().len(), 1);
        assert_eq!(db.list_notebook_folders(ws).unwrap().len(), 1);
        db.replace_notebook_folders_cache(ws, &[]).unwrap();
        assert_eq!(db.list_notebook_notes(ws).unwrap().len(), 1);
        assert!(db.list_notebook_folders(ws).unwrap().is_empty());
    }

    #[test]
    fn wave2b_native_workspace_purge_and_pending_notebook_clear_barrier() {
        use oarchat_protocol::notebook::{NotebookFolderDto, NotebookNoteDto, NotebookVaultDto};

        let db = SqliteLocalStore::open_in_memory().expect("in-memory sqlite");
        let mut io = fresh_io_state();
        let ws = Uuid::new_v4();
        let owner = Uuid::new_v4();
        let now = chrono::Utc::now();

        let mk_note = |id: Uuid, ver: i64| NotebookNoteDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            scope: "private".into(),
            channel_id: None,
            archived_channel_id: None,
            folder_id: None,
            is_pinned: false,
            is_starred: false,
            is_locked: false,
            key_epoch: 1,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: format!("ct_{ver}"),
            ciphertext_nonce_b64: "nonce".into(),
            content_size_bytes: 16,
            version: ver,
            trashed_at: None,
            created_at: now,
            updated_at: now,
            member_count: 1,
            envelope: None,
        };
        let mk_folder = |id: Uuid| NotebookFolderDto {
            id,
            workspace_id: ws,
            owner_id: owner,
            parent_folder_id: None,
            sort_order: 0,
            cipher_alg: "xchacha20poly1305-v1".into(),
            ciphertext_b64: "fct".into(),
            ciphertext_nonce_b64: "fnonce".into(),
            version: 1,
            created_at: now,
            updated_at: now,
        };

        // W2b-03: `apply_native_workspace_purge` advances all 4 notebook workspace seq maps
        // so pre-revocation writes at seq < purge_seq are rejected.
        let n1 = Uuid::new_v4();
        let f1 = Uuid::new_v4();
        db.replace_notebook_workspace_cache(ws, &[mk_note(n1, 1)], &[mk_folder(f1)])
            .unwrap();
        assert!(apply_native_workspace_purge(&mut io, &db, ws, 50));
        assert!(db.list_notebook_notes(ws).unwrap().is_empty());
        assert!(db.list_notebook_folders(ws).unwrap().is_empty());
        assert_eq!(io.notebook_ws_notes_replace_seq.get(&ws).copied(), Some(50));
        assert_eq!(io.notebook_ws_notes_latest_seq.get(&ws).copied(), Some(50));
        assert_eq!(
            io.notebook_ws_folders_replace_seq.get(&ws).copied(),
            Some(50)
        );
        assert_eq!(
            io.notebook_ws_folders_latest_seq.get(&ws).copied(),
            Some(50)
        );

        // W2b-05: Out-of-order `clear_notebook_cache` (seq=100) vs newer `save_notebook_vault`
        // (seq=101): applying pending clear barrier (100) before write (101) clears stale rows,
        // lets write (101) succeed, and turns the delayed clear (100) into a safe no-op!
        let old_vault = NotebookVaultDto {
            user_id: owner,
            kdf_algorithm: "argon2id".into(),
            kdf_salt_b64: "old_salt".into(),
            kdf_mem_kib: 65_536,
            kdf_iters: 3,
            kdf_parallelism: 1,
            wrapped_master_key_b64: "old_mk".into(),
            wrapped_master_key_nonce_b64: "old_n".into(),
            has_recovery_code: false,
            recovery_wrapped_master_key_b64: None,
            recovery_wrapped_master_key_nonce_b64: None,
            x25519_public_key_b64: "old_pk".into(),
            wrapped_x25519_private_key_b64: "old_sk".into(),
            wrapped_x25519_private_key_nonce_b64: "old_skn".into(),
            key_fingerprint: "old_fp".into(),
            vault_version: 1,
            updated_at: now,
        };
        let mut new_vault = old_vault.clone();
        new_vault.key_fingerprint = "new_fp".into();
        new_vault.vault_version = 2;

        db.save_notebook_vault(owner, &old_vault).unwrap();
        // Simulate `clear_notebook_cache_async` setting pending barrier = 100,
        // and `save_notebook_vault_async(seq=101)` winning the lock first:
        ensure_pending_notebook_clear_applied_with(&mut io, &db, 100);
        assert!(db.load_notebook_vault(owner).unwrap().is_none());
        assert!(101 >= io.notebook_clear_seq);
        io.notebook_vault_seq.insert(owner, 101);
        db.save_notebook_vault(owner, &new_vault).unwrap();
        // Now the delayed clear task for seq=100 acquires the lock:
        ensure_pending_notebook_clear_applied_with(&mut io, &db, 100);
        assert_eq!(
            db.load_notebook_vault(owner)
                .unwrap()
                .map(|v| v.key_fingerprint),
            Some("new_fp".to_string()),
            "delayed clear (seq=100) must NOT wipe newer vault written at seq=101"
        );
    }

    #[test]
    fn f6c591bc095_native_channel_purge_scrubs_cached_workspace_files_and_summaries() {
        use oarchat_core::LocalStore;
        let db = SqliteLocalStore::open_in_memory().expect("sqlite");
        let mut io = LocalDbIoState::default();
        let ws = Uuid::from_u128(0xF601);
        let ch_revoked = Uuid::from_u128(0xF602);
        let ch_keep = Uuid::from_u128(0xF603);
        let now = Utc::now();

        let mk_msg = |cid: Uuid, text: &str| MessageDto {
            id: Uuid::new_v4(),
            channel_id: cid,
            parent_id: None,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq: 1,
            body: serde_json::json!({"text": text}),
            client_msg_id: Uuid::new_v4(),
            created_at: now,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        };

        let files_key = format!("oarchat.files.{ws}");
        let threads_key = format!("oarchat.threads.{ws}");
        let mentions_key = format!("oarchat.mentions.{ws}");
        let saved_key = format!("oarchat.saved.{ws}");
        let later_key = format!("oarchat.later.{ws}");

        let files = vec![
            FileDto {
                id: Uuid::new_v4(),
                name: "secret.pdf".into(),
                mime: "application/pdf".into(),
                size: 123,
                created_at: now,
                uploader_id: Uuid::new_v4(),
                uploader_name: "Alice".into(),
                uploader_avatar_file_id: None,
                channel_id: Some(ch_revoked),
                channel_kind: Some("private".into()),
                channel_name: Some("secret".into()),
                message_id: None,
                parent_id: None,
                width: None,
                height: None,
                thumbhash: None,
            },
            FileDto {
                id: Uuid::new_v4(),
                name: "public.pdf".into(),
                mime: "application/pdf".into(),
                size: 456,
                created_at: now,
                uploader_id: Uuid::new_v4(),
                uploader_name: "Bob".into(),
                uploader_avatar_file_id: None,
                channel_id: Some(ch_keep),
                channel_kind: Some("public".into()),
                channel_name: Some("general".into()),
                message_id: None,
                parent_id: None,
                width: None,
                height: None,
                thumbhash: None,
            },
        ];
        db.set_preference(&files_key, &serde_json::to_string(&files).unwrap())
            .unwrap();
        record_native_summary_pref_key(&mut io, &db, &files_key);

        let threads = vec![ThreadSummaryDto {
            parent: mk_msg(ch_revoked, "revoked root"),
            channel_name: "secret".into(),
            last_reply_text: "secret reply".into(),
            last_reply_sender_name: "Alice".into(),
            last_reply_sender_id: None,
            last_reply_attachment_kind: None,
            last_reply_seq: 2,
            last_reply_id: None,
            last_reply_at: now,
            unread_reply_count: 1,
            following: true,
            participant_ids: Vec::new(),
            participant_names: Vec::new(),
        }];
        db.set_preference(&threads_key, &serde_json::to_string(&threads).unwrap())
            .unwrap();
        record_native_summary_pref_key(&mut io, &db, &threads_key);

        let mentions = vec![MentionDto {
            message: mk_msg(ch_revoked, "@victim secret"),
            channel_name: "secret".into(),
            unread: true,
        }];
        db.set_preference(&mentions_key, &serde_json::to_string(&mentions).unwrap())
            .unwrap();
        record_native_summary_pref_key(&mut io, &db, &mentions_key);

        let saved = vec![SavedItemDto {
            message: mk_msg(ch_revoked, "saved secret"),
            channel_name: "secret".into(),
            saved_at: now,
        }];
        db.set_preference(&saved_key, &serde_json::to_string(&saved).unwrap())
            .unwrap();
        record_native_summary_pref_key(&mut io, &db, &saved_key);

        let later = vec![LaterItemDto {
            message: mk_msg(ch_revoked, "later secret"),
            channel_name: "secret".into(),
            saved_at: now,
        }];
        db.set_preference(&later_key, &serde_json::to_string(&later).unwrap())
            .unwrap();
        record_native_summary_pref_key(&mut io, &db, &later_key);

        assert!(apply_native_channel_purge(&mut io, &db, ch_revoked, 10));

        let remaining_files: Vec<FileDto> =
            serde_json::from_str(&db.get_preference(&files_key).unwrap().unwrap()).unwrap();
        assert_eq!(remaining_files.len(), 1);
        assert_eq!(remaining_files[0].name, "public.pdf");
        assert_eq!(
            db.get_preference(&threads_key).unwrap().as_deref(),
            Some("")
        );
        assert_eq!(
            db.get_preference(&mentions_key).unwrap().as_deref(),
            Some("")
        );
        assert_eq!(db.get_preference(&saved_key).unwrap().as_deref(), Some(""));
        assert_eq!(db.get_preference(&later_key).unwrap().as_deref(), Some(""));
    }
}
