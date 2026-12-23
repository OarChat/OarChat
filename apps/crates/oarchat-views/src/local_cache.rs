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
use oarchat_protocol::models::{
    AttachmentRequest, ChannelCategoryDto, ChannelDto, DraftDto, MessageDto, SendMessageRequest,
};
use oarchat_theme::OpsToastTone;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use uuid::Uuid;

#[cfg(not(target_arch = "wasm32"))]
const LINK_PREVIEWS_CACHE_PREF_KEY: &str = "oarchat.link_previews.v1";
const MAX_PERSISTED_LINK_PREVIEWS: usize = 256;
const LINK_PREVIEW_DISK_TTL_SECS: i64 = 7 * 86_400;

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
        use oarchat_core::{LocalStore, store::SqliteLocalStore};
        use oarchat_protocol::models::ReactionDto;
        use std::collections::BTreeMap;
        use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
        static PENDING_WIPE_GEN: AtomicU64 = AtomicU64::new(0);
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
        const KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY: &str = "oarchat.cred_keychain_unsynced_v1";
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
        struct LocalDbIoState {
            last_gen: u64,
            last_wiped_gen: u64,
            verified_owner: Option<Uuid>,
            verified_origin: Option<String>,
            legacy_outbox_adopted: bool,
            workspace_channels_seq: BTreeMap<Uuid, u64>,
            channel_purge_seq: BTreeMap<Uuid, u64>,
            channel_live_seq: BTreeMap<Uuid, u64>,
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
        });
        fn lock_unpoisoned<T>(m: &Mutex<T>) -> MutexGuard<'_, T> { m.lock().unwrap_or_else(|e| e.into_inner()) }
        fn db_pref<S: LocalStore>(db: &S, key: &str) -> Option<String> { db.get_preference(key).ok().flatten() }
        fn clear_io_seq_maps(io: &mut LocalDbIoState) {
            io.workspace_channels_seq.clear();
            io.channel_purge_seq.clear();
            io.channel_live_seq.clear();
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
            }
            true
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
            let _ = db.set_preference(LINK_PREVIEWS_CACHE_PREF_KEY, "");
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
                let dir = oarchat_nshm::platform_app_data_dir()?;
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
        fn item_to_dto(channel_id: Uuid, m: ChatMessageItem) -> MessageDto {
            let atts: Vec<_> = m.attachments.iter().map(|a| {
                let mut obj = json!({ "file_id": a.id, "name": a.name, "mime": a.mime, "size": a.size_bytes, "thumbhash": a.thumbhash });
                if let (Some(w), Some(h), Some(map)) = (a.width, a.height, obj.as_object_mut()) {
                    map.insert("width".into(), json!(w));
                    map.insert("height".into(), json!(h));
                }
                obj
            }).collect();
            let mut body = json!({ "text": m.body, "attachments": atts });
            if let (Some(q), Some(map)) = (&m.reply_to, body.as_object_mut()) {
                map.insert("reply_to".into(), json!({ "message_id": q.message_id, "sender_id": q.sender_id, "sender_name": q.sender_name, "text": q.text, "attachment_count": q.attachment_count }));
            }
            let reactions = m.reactions.into_iter().map(|r| ReactionDto { emoji: r.emoji, count: r.count as i64, mine: r.mine }).collect();
            MessageDto {
                id: m.id, channel_id, parent_id: m.parent_id, sender_id: m.sender_id.unwrap_or_else(Uuid::nil),
                sender_name: m.sender_name, webhook: m.is_webhook, seq: m.seq, body, client_msg_id: m.id,
                created_at: m.created_at, edited_at: m.edited.then_some(m.created_at), reactions,
                mentions: Vec::new(), reply_count: m.reply_count as i64, rank: None, pinned: m.pinned, saved: m.saved,
            }
        }
    }
    web => {
        use crate::state::ChannelItem;
        #[derive(Default)]
        struct WebSessionCache {
            owner_user_id: Option<Uuid>,
            owner_origin: Option<String>,
            workspace_channels: std::collections::HashMap<Uuid, Vec<ChannelItem>>,
            workspace_categories: std::collections::HashMap<Uuid, Vec<ChannelCategoryDto>>,
            channels: std::collections::HashMap<Uuid, Vec<ChatMessageItem>>,
            deleted_message_ids: std::collections::HashSet<Uuid>,
            channel_lru: std::collections::VecDeque<Uuid>,
            outbox: Vec<OutboxEntry>,
            drafts: std::collections::HashMap<Uuid, LocalDraftRecord>,
            link_previews: Vec<PersistedLinkPreviewRecord>,
            workspace_channels_seq: std::collections::HashMap<Uuid, u64>,
            channel_purge_seq: std::collections::HashMap<Uuid, u64>,
            channel_live_seq: std::collections::HashMap<Uuid, u64>,
        }
        impl WebSessionCache {
            fn mark_live(&mut self, channel_id: Uuid, seq: u64) {
                let e = self.channel_live_seq.entry(channel_id).or_insert(0);
                *e = (*e).max(seq);
            }
            fn write_superseded(&self, channel_id: Uuid, seq: u64) -> bool {
                self.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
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
            fn delete_message(&mut self, message_id: Uuid) {
                self.deleted_message_ids.insert(message_id);
                for msgs in self.channels.values_mut() {
                    for m in msgs.iter() {
                        if m.parent_id == Some(message_id) {
                            self.deleted_message_ids.insert(m.id);
                        }
                    }
                    msgs.retain(|m| m.id != message_id && m.parent_id != Some(message_id));
                }
            }
            fn clear_channel_messages_up_to(&mut self, channel_id: Uuid, max_seq: i64) {
                if let Some(list) = self.channels.get_mut(&channel_id) {
                    list.retain(|m| m.pending_outbox || m.seq > max_seq);
                }
            }
            fn purge_channel_entries(&mut self, channel_id: Uuid) {
                self.channels.remove(&channel_id);
                self.channel_lru.retain(|&id| id != channel_id);
                self.drafts.remove(&channel_id);
                self.outbox.retain(|e| e.channel_id != channel_id);
            }
            fn hide_channel(&mut self, channel_id: Uuid, seq: u64) {
                if self.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq {
                    return;
                }
                self.workspace_channels.retain(|_, list| {
                    list.retain(|ch| ch.id != channel_id);
                    !list.is_empty()
                });
                for cats in self.workspace_categories.values_mut() {
                    for cat in cats.iter_mut() {
                        cat.channel_ids.retain(|id| *id != channel_id);
                    }
                }
            }
            fn purge_channel(&mut self, channel_id: Uuid, seq: u64) {
                if self.channel_live_seq.get(&channel_id).copied().unwrap_or(0) > seq
                    || self.channel_purge_seq.get(&channel_id).copied().unwrap_or(0) > seq
                {
                    return;
                }
                self.channel_purge_seq.insert(channel_id, seq);
                self.purge_channel_entries(channel_id);
                self.workspace_channels.retain(|_, list| {
                    list.retain(|ch| ch.id != channel_id);
                    !list.is_empty()
                });
                for cats in self.workspace_categories.values_mut() {
                    for cat in cats.iter_mut() {
                        cat.channel_ids.retain(|id| *id != channel_id);
                    }
                }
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
        thread_local! {
            static WEB_CACHE: std::cell::RefCell<WebSessionCache> = std::cell::RefCell::new(WebSessionCache::default());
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
            });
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
            let _ = sgen;
            WEB_CACHE.with(|cell| {
                let mut c = cell.borrow_mut();
                c.channels.clear();
                c.channel_lru.clear();
                c.link_previews.clear();
            });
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
            let _ = sgen;
            WEB_CACHE.with(|cell| *cell.borrow_mut() = WebSessionCache::default());
            nsh_core::storage::Storage::remove_item("oarchat.session.v1");
            nsh_core::storage::Storage::remove_item("oarchat.outbox.v1");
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
            if let Some(prev) = c.workspace_channels.get(&workspace_id) {
                let mut removed = Vec::new();
                for ch in prev {
                    if !snapshot_ids.contains(&ch.id) {
                        if !c.write_superseded(ch.id, seq)
                            && c.channel_live_seq.get(&ch.id).copied().unwrap_or(0) > seq
                        {
                            next.push(ch.clone());
                        } else if preserve_hidden_direct && ch.kind == "dm" {
                            // Keep cached messages/draft/outbox for hidden DMs omitted from sync.
                        } else {
                            removed.push(ch.id);
                        }
                    }
                }
                for cid in removed {
                    c.purge_channel_entries(cid);
                    let e = c.channel_purge_seq.entry(cid).or_insert(0);
                    *e = (*e).max(seq);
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
            } else {
                c.workspace_channels.insert(workspace_id, next);
            }
        }
    }
}
pub fn cache_workspace_channels_at(workspace_id: Uuid, dtos: Vec<ChannelDto>, seq: u64) {
    cache_workspace_channels_with_policy_at(workspace_id, dtos, seq, true);
}
pub fn purge_workspace_channels_at(workspace_id: Uuid, seq: u64) {
    cache_workspace_channels_with_policy_at(workspace_id, Vec::new(), seq, false);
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
            } else {
                c.workspace_categories.insert(workspace_id, dtos);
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
            for cats in c.workspace_categories.values_mut() {
                for cat in cats.iter_mut() {
                    cat.channel_ids.retain(|id| *id != channel_id);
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
        web |c| { c.hide_channel(channel_id, seq); }
    }
}
pub fn purge_cached_channel_at(channel_id: Uuid, seq: u64) {
    if channel_id.is_nil() {
        return;
    }
    cache_write! {
        owner: None,
        native |db, io| { let _ = apply_native_channel_purge(io, db, channel_id, seq); },
        web |c| { c.purge_channel(channel_id, seq); }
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
        native |db, _io| { let _ = db.clear_channel_messages_up_to(channel_id, max_seq); },
        web |c| { c.clear_channel_messages_up_to(channel_id, max_seq); }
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
                WEB_CACHE.with(|cell| cell.borrow_mut().insert_channel_messages(channel_id, clean, seq));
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
                WEB_CACHE.with(|cell| {
                    cell.borrow_mut()
                        .upsert_confirmed_message_if_cached(channel_id, confirmed, seq);
                });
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
                let dtos: Vec<_> = items.into_iter().filter(|m| !m.pending_outbox).map(|m| item_to_dto(channel_id, m)).collect();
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
            if !has_confirmed {
                for item in cached_items {
                    if store.recently_deleted_message_ids.with(|d| {
                        d.contains(&item.id)
                            || item.parent_id.is_some_and(|p| d.contains(&p))
                            || item.client_key.is_some_and(|ck| d.contains(&ck))
                    }) {
                        continue;
                    }
                    let already = seen.contains(&item.id)
                        || item.client_key.is_some_and(|ck| seen.contains(&ck));
                    if !already {
                        seen.insert(item.id);
                        if let Some(ck) = item.client_key {
                            seen.insert(ck);
                        }
                        existing.push(item);
                        added = true;
                    }
                }
            }
            for e in pending_entries {
                if seen.insert(e.client_msg_id) {
                    let item = outbox_to_item(store, e, now, existing);
                    existing.push(item);
                    added = true;
                }
            }
            if added { sort_msgs(existing); }
        });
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
                (dtos.iter().map(|d| message_from_dto_at(d, locale, now)).collect::<Vec<_>>(), outbox, tombstone_vec)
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
                let pending = c.outbox.iter().filter(|e| e.channel_id == channel_id && uid.is_some() && e.user_id == uid).cloned().collect::<Vec<_>>();
                let tombstone_vec: Vec<Uuid> = c.deleted_message_ids.iter().copied().collect();
                (msgs, pending, tombstone_vec)
            },
            then |triple| {
                if store.current_user_id.get_untracked() == uid
                    && store.active_channel_id.get_untracked() == channel_id
                    && store.channel_purge_seq.with(|m| m.get(&channel_id).copied().unwrap_or(0) <= req_seq)
                {
                    if !triple.2.is_empty() {
                        store.recently_deleted_message_ids.with(|set| {
                            for id in triple.2 {
                                set.insert(id);
                            }
                        });
                    }
                    apply_hydrated_messages(store, channel_id, triple.0, triple.1);
                }
            }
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
        let sgen = current_session_generation();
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
                        nsh_core::prelude::blocking(|| {
                            let _io = lock_unpoisoned(&LOCAL_DB_IO_LOCK);
                            native_store()
                                .and_then(|db| db.list_outbox().ok())
                                .is_some_and(|v| !v.is_empty())
                        })
                        .await
                        .unwrap_or(false)
                    },
                    web => {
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
            native |db, _io| { let _ = db.delete_message(message_id); },
            web |c| { c.delete_message(message_id); }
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
                            },
                            backing,
                        );
                    }
                });
            }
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
                            c.drafts.insert(channel_id, r);
                        }
                        None => { c.drafts.remove(&channel_id); }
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
                if sgen == current_session_generation() && store.active_channel_id.get_untracked() == active_cid {
                    let origin_opt = (!origin.is_empty()).then_some(origin.as_str());
                    let seeded = WEB_CACHE.with(|cell| {
                        let mut c = cell.borrow_mut();
                        c.matches_session(uid, origin_opt).then_some(())?;
                        let mut active = None;
                        for rec in recs {
                            if c.write_superseded(rec.channel_id, seq) { continue; }
                            c.mark_live(rec.channel_id, seq);
                            c.drafts.entry(rec.channel_id).or_insert_with(|| {
                                if rec.channel_id == active_cid { active = Some(rec.clone()); }
                                rec
                            });
                        }
                        active
                    });
                    if let Some(d) = seeded { apply_hydrated_draft(store, active_cid, d, false); }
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
    pub fn save_credentials_async(creds: oarchat_core::StoredCredentials) {
        let sgen = current_session_generation();
        dual_target! {
            native => {
                spawn_app(async move {
                    let needs_retry = nsh_core::prelude::blocking(move || {
                        let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        if sgen >= st.last_applied_gen && sgen == current_session_generation() {
                            st.last_applied_gen = sgen;
                            st.last_saved_gen = sgen;
                            match oarchat_nshm::global_credential_store().save(&creds) {
                                Ok(()) => {
                                    st.dirty_creds = None;
                                    persist_unsynced_cred_marker(false);
                                    false
                                }
                                Err(_) => {
                                    // Preserve dirty credentials for retry AND persist a non-secret
                                    // marker in local SQLite so if the app exits before the retry
                                    // succeeds, a subsequent boot 401 on the stale refresh token
                                    // triggers re-auth WITHOUT wiping offline drafts/outbox.
                                    st.dirty_creds = Some((sgen, creds));
                                    persist_unsynced_cred_marker(true);
                                    if !st.retry_scheduled {
                                        st.retry_scheduled = true;
                                        true
                                    } else {
                                        false
                                    }
                                }
                            }
                        } else {
                            false
                        }
                    }).await.unwrap_or(false);
                    if needs_retry {
                        retry_dirty_credentials_async(sgen);
                    }
                });
            },
            web => {
                if sgen == current_session_generation() {
                    let _ = oarchat_nshm::global_credential_store().save(&creds);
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
                let done = nsh_core::prelude::blocking(move || {
                    let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                    if current_session_generation() != sgen {
                        st.dirty_creds = None;
                        st.retry_scheduled = false;
                        return true;
                    }
                    let Some((dirty_gen, creds)) = st.dirty_creds.clone() else {
                        st.retry_scheduled = false;
                        return true;
                    };
                    if dirty_gen != sgen {
                        st.retry_scheduled = false;
                        return true;
                    }
                    if oarchat_nshm::global_credential_store().save(&creds).is_ok() {
                        st.dirty_creds = None;
                        st.retry_scheduled = false;
                        persist_unsynced_cred_marker(false);
                        true
                    } else {
                        false
                    }
                })
                .await
                .unwrap_or(true);
                if done {
                    return;
                }
            }
        });
    }
    pub fn flush_pending_credential_save_if_needed() {
        dual_target! {
            native => {
                let sgen = current_session_generation();
                spawn_app(async move {
                    let _ = nsh_core::prelude::blocking(move || {
                        let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                        let Some((dirty_gen, creds)) = st.dirty_creds.clone() else {
                            return;
                        };
                        if dirty_gen != sgen || current_session_generation() != sgen {
                            if dirty_gen < current_session_generation() {
                                st.dirty_creds = None;
                            }
                            return;
                        }
                        if oarchat_nshm::global_credential_store().save(&creds).is_ok() {
                            st.dirty_creds = None;
                            persist_unsynced_cred_marker(false);
                        }
                    })
                    .await;
                });
            },
            web => {}
        }
    }
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_credentials_serialized() -> (bool, Result<Option<oarchat_core::StoredCredentials>, ()>) {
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
    pub async fn clear_credentials_and_wait() -> bool {
        let sgen = current_session_generation();
        dual_target! {
            native => {
                nsh_core::prelude::blocking(move || {
                    let mut st = lock_unpoisoned(&CREDENTIAL_IO_LOCK);
                    if sgen >= st.last_saved_gen {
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
                let _ = sgen;
                oarchat_nshm::global_credential_store().clear().is_ok()
            }
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use std::cell::Cell;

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
                query: &str,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.search_local_messages(query, limit)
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
                query: &str,
                limit: usize,
            ) -> CoreResult<Vec<MessageDto>> {
                self.inner.search_local_messages(query, limit)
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
        assert!(prepare_native_session_io(
            &mut io,
            &db,
            1,
            Some(uid),
            Some("https://api.oarchat.test"),
            true,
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
}
