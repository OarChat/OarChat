//! Reactive client state for OarChat's End-to-End Encrypted Notebook.
//!
//! Designed for 240Hz fluidity (`4.16ms` frame budget):
//! - Decrypted notes and RAM image URIs live strictly in memory and are wiped
//!   immediately when the vault locks or the user logs out.
//! - Local 0ms full-text search uses an in-memory SQLite `:memory:` FTS5 index
//!   (`NotebookSearchIndex`) so zero plaintext ever touches disk.

use crate::state::PerKeyLru;
use chrono::{DateTime, Utc};
use nsh_core::prelude::*;
use oarchat_core::{
    FolderCryptoContext, FolderPlaintextPayload, NOTEBOOK_FOLDER_MAX_DEPTH, NoteBlock,
    NoteCryptoContext, NoteImageItem, NotePlaintextPayload, NotebookFolderColor,
    NotebookSearchIndex, VaultSecrets, notebook_crypto,
};
use oarchat_protocol::notebook::{
    NotebookFolderDto, NotebookMemberKeyDto, NotebookNoteDto, NotebookVaultDto,
    UpdateNotebookRecoveryRequest,
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use uuid::Uuid;

pub const MAX_NOTEBOOK_IMAGE_RAM_ENTRIES: usize = 64;
pub const MAX_NOTEBOOK_IMAGE_RAM_BYTES: usize = 24 * 1024 * 1024;
pub const NB_FOCUS_TITLE: &str = "__nb_doc_title__";
pub const NB_FOCUS_TAG_ADD: &str = "__nb_tag_add__";
pub const NB_FOCUS_QUICK_TODO: &str = "__nb_quick_todo__";
pub const NB_FOCUS_MD_SOURCE: &str = "__nb_md_source__";

pub fn is_focusable_notebook_block(block: &NoteBlock) -> bool {
    !matches!(block, NoteBlock::Images { .. } | NoteBlock::Divider { .. })
}

fn is_focus_sentinel(key: &str) -> bool {
    matches!(
        key,
        NB_FOCUS_TITLE | NB_FOCUS_TAG_ADD | NB_FOCUS_QUICK_TODO | NB_FOCUS_MD_SOURCE
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotebookVaultStage {
    Loading,
    Setup,
    RecoveryOptional,
    NewDeviceUnlock,
    BiometricLocked,
    Unlocked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotebookScopeFilter {
    All,
    Unfiled,
    Private,
    ChannelAll,
    Channel(Uuid),
    Folder(Uuid),
    Starred,
    Locked,
    Trash,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotebookSyncStatus {
    Synced,
    Syncing,
    OfflineSaved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotebookEditorMode {
    RichBlocks,
    MarkdownSource,
    ReadPreview,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotebookTextFieldKind {
    Title,
    MarkdownSource,
    Search,
    TagDraft,
    QuickTodo,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotebookContextTarget {
    Block {
        note_id: Uuid,
        block_id: String,
        selection_start: u32,
        selection_end: u32,
        selected_text: String,
    },
    NoteCard {
        note_id: Uuid,
    },
    Folder {
        folder_id: Uuid,
    },
    Image {
        note_id: Uuid,
        block_id: String,
        image_id: String,
        image_index: usize,
    },
    Canvas {
        note_id: Uuid,
    },
    TextField {
        note_id: Option<Uuid>,
        field: NotebookTextFieldKind,
        selection_start: u32,
        selection_end: u32,
        selected_text: String,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotebookContextMenuState {
    pub target: NotebookContextTarget,
    pub client_x: f32,
    pub client_y: f32,
    pub is_mobile_sheet: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookMobileSelectionState {
    pub note_id: Uuid,
    pub block_id: String,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookBlockDragPayload {
    pub note_id: Uuid,
    pub block_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotebookBlockDropTarget {
    pub note_id: Uuid,
    pub source_block_id: String,
    pub target_block_id: Option<String>,
    pub after: bool,
    pub raw_slot: usize,
    pub is_noop: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotebookMobileDragState {
    pub note_id: Uuid,
    pub source_block_id: String,
    pub source_idx: usize,
    pub delta_y: f32,
    pub target_slot: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecryptedNotebookFolder {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub owner_id: Uuid,
    pub parent_folder_id: Option<Uuid>,
    pub sort_order: i32,
    pub version: i64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub payload: FolderPlaintextPayload,
}

#[derive(Clone, PartialEq, Eq)]
pub struct DecryptedNotebookNote {
    pub id: Uuid,
    pub workspace_id: Uuid,
    pub owner_id: Uuid,
    pub scope: String,
    pub channel_id: Option<Uuid>,
    pub archived_channel_id: Option<Uuid>,
    pub folder_id: Option<Uuid>,
    pub is_pinned: bool,
    pub is_starred: bool,
    pub is_locked: bool,
    pub unlocked_in_session: bool,
    pub key_epoch: i32,
    pub version: i64,
    pub trashed_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
    pub member_count: i64,
    pub payload: NotePlaintextPayload,
    pub dek: Option<[u8; 32]>,
}

impl std::fmt::Debug for DecryptedNotebookNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DecryptedNotebookNote")
            .field("id", &self.id)
            .field("workspace_id", &self.workspace_id)
            .field("owner_id", &self.owner_id)
            .field("scope", &self.scope)
            .field("channel_id", &self.channel_id)
            .field("archived_channel_id", &self.archived_channel_id)
            .field("folder_id", &self.folder_id)
            .field("is_pinned", &self.is_pinned)
            .field("is_starred", &self.is_starred)
            .field("is_locked", &self.is_locked)
            .field("unlocked_in_session", &self.unlocked_in_session)
            .field("key_epoch", &self.key_epoch)
            .field("version", &self.version)
            .field("trashed_at", &self.trashed_at)
            .field("updated_at", &self.updated_at)
            .field("member_count", &self.member_count)
            .field("dek", &self.dek.as_ref().map(|_| "[REDACTED]"))
            .finish()
    }
}

impl Drop for DecryptedNotebookNote {
    fn drop(&mut self) {
        if let Some(ref mut dek) = self.dek {
            zeroize::Zeroize::zeroize(dek);
        }
    }
}

impl DecryptedNotebookNote {
    pub fn is_trashed(&self) -> bool {
        self.trashed_at.is_some()
    }

    pub fn is_locked_hidden(&self) -> bool {
        self.is_locked && !self.unlocked_in_session
    }
}

#[derive(Clone, Copy)]
pub struct NotebookClientState {
    pub vault_stage: Signal<NotebookVaultStage>,
    pub vault_dto: Signal<Option<NotebookVaultDto>>,
    pub has_recovery_code: Signal<bool>,
    pub key_fingerprint: Signal<String>,
    pub notes: Signal<Vec<DecryptedNotebookNote>>,
    pub folders: Signal<Vec<DecryptedNotebookFolder>>,
    pub expanded_folder_ids: Signal<HashSet<Uuid>>,
    pub active_note_id: Signal<Option<Uuid>>,
    pub scope_filter: Signal<NotebookScopeFilter>,
    pub tag_filter: Signal<Option<String>>,
    pub search_query: Signal<String>,
    pub focus_mode: Signal<bool>,
    pub desktop_dir_drawer_open: Signal<bool>,
    pub sync_status: Signal<NotebookSyncStatus>,
    pub mobile_detail_open: Signal<bool>,
    pub mobile_folders_open: Signal<bool>,
    pub mobile_active_folder_id: Signal<Option<Uuid>>,
    pub mobile_editing: Signal<bool>,
    pub mobile_reordering: Signal<bool>,
    pub dragging_note_id: Signal<Option<Uuid>>,
    /// Drop highlight target while dragging a note card onto a folder row
    /// (`Some(Some(fid))` = specific folder, `Some(None)` = Unfiled).
    pub drag_hover_folder: Signal<Option<Option<Uuid>>>,
    pub folder_picker_popover_open: Signal<bool>,
    pub folder_editor_name: Signal<String>,
    pub folder_editor_parent: Signal<Option<Uuid>>,
    pub folder_editor_color: Signal<NotebookFolderColor>,
    pub folder_editor_error: Signal<Option<String>>,
    /// Targeted `(channel_id, note_id)` opened in-place inside the Docked /
    /// Mobile `RightPanel::ChannelNotebook` preview panel (never jumps away
    /// from chat).
    pub panel_preview_note: Signal<Option<(Uuid, Uuid)>>,
    /// Whether the in-place `RightPanel::ChannelNotebook` preview panel is
    /// currently in quick-edit mode (`false` = calm Read Preview by default).
    pub panel_editing: Signal<bool>,
    pub block_drop_target: Signal<Option<NotebookBlockDropTarget>>,
    pub mobile_drag: Signal<Option<NotebookMobileDragState>>,
    pub mobile_reorder_rects: Stored<HashMap<String, (f32, f32)>>,
    pub touch_id_enabled: Signal<bool>,
    pub biometric_available: Signal<bool>,
    pub auto_lock_minutes: Signal<u32>,
    pub busy: Signal<bool>,
    pub error_text: Signal<Option<String>>,
    pub failed_attempts: Signal<u32>,
    pub pending_recovery_code: Signal<Option<String>>,
    pub pending_recovery_req: Stored<Option<UpdateNotebookRecoveryRequest>>,
    pub md_source_debounce_gen: Stored<u64>,
    pub md_source_dirty_note: Stored<Option<Uuid>>,
    pub pw_input: Signal<String>,
    pub pw_confirm_input: Signal<String>,
    pub pw_old_input: Signal<String>,
    pub pw_ack: Signal<bool>,
    pub rec_ack: Signal<bool>,
    pub rec_input: Signal<String>,
    pub single_lock_pw_input: Signal<String>,
    pub single_lock_error: Signal<Option<String>>,
    pub toc_popover_open: Signal<bool>,
    pub mode_popover_open: Signal<bool>,
    pub more_popover_open: Signal<bool>,
    pub new_note_popover_open: Signal<bool>,
    pub slash_popover_open: Signal<bool>,
    pub context_menu: Signal<Option<NotebookContextMenuState>>,
    pub mobile_selection: Signal<Option<NotebookMobileSelectionState>>,
    pub block_selections: Stored<HashMap<String, (u32, u32)>>,
    pub change_pw_expanded: Signal<bool>,
    pub quick_todo_draft: Signal<String>,
    pub share_selected_scope: Signal<String>,
    pub share_selected_channel_id: Signal<Option<Uuid>>,
    pub share_send_card: Signal<bool>,
    pub channel_member_keys: Signal<Vec<NotebookMemberKeyDto>>,
    pub channel_member_keys_loading: Signal<bool>,
    pub drag_hover: Signal<bool>,
    pub tag_draft_input: Signal<String>,
    pub tag_editor_note_id: Signal<Option<Uuid>>,
    pub struct_rev: Signal<u64>,
    pub pending_vault_reset: Signal<bool>,
    pub editor_mode: Signal<NotebookEditorMode>,
    pub md_source_draft: Signal<String>,
    pub md_preserved_images: Stored<HashMap<String, NoteImageItem>>,
    pub md_preserved_quotes: Stored<Vec<NoteBlock>>,
    pub pending_focus_block_id: Stored<Option<String>>,
    pub active_block_id: Signal<Option<String>>,
    pub focus_block_req: Signal<Option<(String, u64)>>,
    pub decrypted_image_uris: PerKeyLru<Uuid, SharedString>,
    pub full_image_uris: PerKeyLru<Uuid, SharedString>,
    pub secrets: Stored<Option<VaultSecrets>>,
    pub search_index: Stored<Arc<NotebookSearchIndex>>,
    pub raw_encrypted_notes: Stored<Vec<NotebookNoteDto>>,
    pub raw_encrypted_folders: Stored<Vec<NotebookFolderDto>>,
    pub auto_lock_gen: Stored<u64>,
    pub auto_lock_deadline_ms: Stored<u64>,
    pub auto_lock_worker_id: Stored<u64>,
    pub auto_lock_worker_session: Stored<Option<u64>>,
    pub save_debounce_gen: Stored<HashMap<Uuid, u64>>,
    pub in_flight_creates: Stored<HashSet<Uuid>>,
    pub in_flight_saves: Stored<HashMap<Uuid, (u64, Uuid)>>,
    pub note_save_token_seq: Stored<u64>,
    pub in_flight_shares: Stored<HashSet<Uuid>>,
    pub in_flight_deletes: Stored<HashSet<Uuid>>,
    pub in_flight_trash_ops: Stored<HashSet<Uuid>>,
    pub in_flight_folder_ops: Stored<HashMap<Uuid, u64>>,
    pub in_flight_folder_deletes: Stored<HashMap<Uuid, u64>>,
    pub in_flight_note_folder_moves: Stored<HashMap<Uuid, u64>>,
    pub folder_op_token_seq: Stored<u64>,
    pub note_folder_move_gen: Stored<HashMap<Uuid, u64>>,
    pub pending_note_folder_move_prev: Stored<HashMap<Uuid, Option<Uuid>>>,
    pub lock_flushed_while_saving: Stored<HashMap<Uuid, NotebookNoteDto>>,
    pub unlock_gen: Stored<u64>,
    pub vault_op_gen: Stored<u64>,
    /// Independent monotonic generation for single-note unlock operations so
    /// unlocking a single note NEVER bumps shared `unlock_gen` and aborts
    /// in-flight folder/move callbacks (W6-05).
    pub single_note_unlock_gen: Stored<u64>,
    /// Independent monotonic generation for full async note/folder decryption
    /// so concurrent `reindex_all()` (which bumps `search_index.epoch`) NEVER
    /// aborts hydration commits or page 51+ continuation (W6-10).
    pub decrypt_gen: Stored<u64>,
    /// Security dialog state lifted to store-owned signals so detached
    /// clipboard callbacks never panic on disposed local signals (W6-01) and
    /// `Escape` / Android hardware back share one state machine (W6-02).
    pub security_recovery_copied: Signal<bool>,
    pub security_confirm_regen_open: Signal<bool>,
    pub security_confirm_uncopied_close_open: Signal<bool>,
    pub security_pending_lock_after_uncopied: Signal<bool>,
    /// Tracks whether the current `nb.busy` state belongs to a workspace-scoped
    /// single-note unlock so `reset_for_workspace_switch()` clears it without
    /// clobbering an in-flight user-scoped vault operation (W3-F3).
    pub single_note_unlock_busy: Stored<bool>,
    /// Tracks the last single-note lock gate target ID so switching locked notes
    /// via any path (channel switch, chat card, expand, list) clears stale
    /// password/error state (W4a-F09).
    pub single_lock_gate_note_id: Stored<Option<Uuid>>,
    /// Tracks which `note_id` currently owns `md_preserved_images` /
    /// `md_preserved_quotes` so same-note re-renders merge incrementally
    /// instead of wiping cut image/quote metadata (#023).
    pub md_preserved_assets_note_id: Stored<Option<Uuid>>,
    pub pending_save_after_create: Stored<HashSet<Uuid>>,
    pub pending_resave_after_save: Stored<HashSet<Uuid>>,
    pub pending_blob_deletes: Stored<HashMap<Uuid, Vec<Uuid>>>,
    pub pending_offline_creates: Stored<HashSet<Uuid>>,
    pub pending_offline_saves: Stored<HashSet<Uuid>>,
    pub pending_offline_deletes: Stored<HashSet<Uuid>>,
    pub pending_note_trash_ops: Stored<HashMap<Uuid, bool>>,
    pub pending_folder_creates: Stored<HashSet<Uuid>>,
    pub pending_folder_updates: Stored<HashSet<Uuid>>,
    pub pending_folder_deletes: Stored<HashSet<Uuid>>,
    pub pending_note_folder_moves: Stored<HashMap<Uuid, Option<Uuid>>>,
    pub in_flight_image_fetches: Stored<HashSet<Uuid>>,
    pub in_flight_conflict_reencrypts: Stored<HashSet<Uuid>>,
    pub notebook_md_cache_keys: Stored<HashMap<Uuid, HashSet<(u64, u64)>>>,
    pub md_evict_gen: Stored<u64>,
    pub parsed_markdown_cache:
        Stored<Option<crate::state::PerKeyLru<(u64, u64), crate::state::CachedMarkdownEntry>>>,
    pub last_sync_seq: Stored<i64>,
    pub hydrated_workspace: Stored<Option<Uuid>>,
    pub hydrate_gen: Stored<u64>,
    pub search_fts_hits: Signal<Option<(String, Arc<HashSet<Uuid>>)>>,
    pub search_index_rev: Signal<u64>,
    pub search_query_gen: Stored<u64>,
    /// Equality-filtered memo of `notes.len()` so structural views & counters
    /// never wake up on plain-text keystrokes (W5-04, W5-10).
    pub notes_len_memo: Memo<usize>,
    /// Single-pass O(F + N) recursive folder note counts shared across shells,
    /// subscribed ONLY to `struct_rev`, `notes_len_memo`, and `folders` (W5-10).
    pub folder_counts_memo: Memo<Arc<HashMap<Uuid, usize>>>,
    /// Lightweight per-note content edit notification `(edited_note_id, seq)`
    /// so `render_note_list_card_reactive` refreshes ONLY the 1 edited card
    /// in O(1) while skipping the other N-1 cards (W5-05).
    pub last_edited_note: Signal<(Option<Uuid>, u64)>,
    pub filtered_ids_memo: Memo<Arc<Vec<Uuid>>>,
    pub visible_active_note_id_memo: Memo<Option<Uuid>>,
}

const PREF_NB_TOUCH_ID: &str = "oarchat.pref.notebook_touch_id";
const PREF_NB_AUTO_LOCK_MINS: &str = "oarchat.pref.notebook_auto_lock_mins";
const NB_OFFLINE_QUEUE_PREFIX: &str = "oarchat.nb_queue.v1.";
const NB_OFFLINE_QUEUE_IDX_PREFIX: &str = "oarchat.nb_queue_idx.v1.";

/// Persisted per-(account, origin, workspace) offline notebook sync queue.
/// Contains strictly UUIDs (zero plaintext) so offline creates, edits,
/// permanent deletions, folder mutations, and folder moves survive app restarts
/// and workspace switches without leaking note content into key-value storage.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct NotebookOfflineQueue {
    #[serde(default)]
    pub pending_note_creates: HashSet<Uuid>,
    #[serde(default)]
    pub pending_note_saves: HashSet<Uuid>,
    #[serde(default)]
    pub pending_note_deletes: HashSet<Uuid>,
    #[serde(default)]
    pub pending_note_trash_ops: HashMap<Uuid, bool>,
    #[serde(default)]
    pub pending_folder_creates: HashSet<Uuid>,
    #[serde(default)]
    pub pending_folder_updates: HashSet<Uuid>,
    #[serde(default)]
    pub pending_folder_deletes: HashSet<Uuid>,
    #[serde(default)]
    pub pending_note_folder_moves: HashMap<Uuid, Option<Uuid>>,
}

impl NotebookOfflineQueue {
    pub fn is_empty(&self) -> bool {
        self.pending_note_creates.is_empty()
            && self.pending_note_saves.is_empty()
            && self.pending_note_deletes.is_empty()
            && self.pending_note_trash_ops.is_empty()
            && self.pending_folder_creates.is_empty()
            && self.pending_folder_updates.is_empty()
            && self.pending_folder_deletes.is_empty()
            && self.pending_note_folder_moves.is_empty()
    }
}

fn nb_offline_queue_acct_tag(uid: Uuid, origin: &str) -> String {
    let norm = crate::state::normalize_api_origin(origin);
    let src = if norm.is_empty() {
        origin
    } else {
        norm.as_str()
    };
    let mut h: u64 = 0xcbf29ce484222325;
    for b in src.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{uid}.{h:016x}")
}

fn nb_offline_queue_key(uid: Uuid, origin: &str, ws_id: Uuid) -> String {
    format!(
        "{NB_OFFLINE_QUEUE_PREFIX}{}.{ws_id}",
        nb_offline_queue_acct_tag(uid, origin)
    )
}

fn nb_offline_queue_idx_key(uid: Uuid, origin: &str) -> String {
    format!(
        "{NB_OFFLINE_QUEUE_IDX_PREFIX}{}",
        nb_offline_queue_acct_tag(uid, origin)
    )
}

pub fn load_persisted_notebook_offline_queue(
    uid: Uuid,
    origin: &str,
    ws_id: Uuid,
) -> NotebookOfflineQueue {
    if uid.is_nil() || ws_id.is_nil() {
        return NotebookOfflineQueue::default();
    }
    let key = nb_offline_queue_key(uid, origin, ws_id);
    nsh_core::storage::Storage::get_item(&key)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

pub fn save_persisted_notebook_offline_queue(
    uid: Uuid,
    origin: &str,
    ws_id: Uuid,
    queue: &NotebookOfflineQueue,
) {
    if uid.is_nil() || ws_id.is_nil() {
        return;
    }
    let key = nb_offline_queue_key(uid, origin, ws_id);
    let idx_key = nb_offline_queue_idx_key(uid, origin);
    let mut idx: Vec<Uuid> = nsh_core::storage::Storage::get_item(&idx_key)
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    if queue.is_empty() {
        nsh_core::storage::Storage::remove_item(&key);
        idx.retain(|id| *id != ws_id);
        if idx.is_empty() {
            nsh_core::storage::Storage::remove_item(&idx_key);
        } else if let Ok(json) = serde_json::to_string(&idx) {
            let _ = nsh_core::storage::Storage::set_item(&idx_key, &json);
        }
    } else if let Ok(json) = serde_json::to_string(queue) {
        let _ = nsh_core::storage::Storage::set_item(&key, &json);
        if !idx.contains(&ws_id) {
            idx.push(ws_id);
            if let Ok(idx_json) = serde_json::to_string(&idx) {
                let _ = nsh_core::storage::Storage::set_item(&idx_key, &idx_json);
            }
        }
    }
}

pub fn clear_persisted_notebook_offline_queue_for_workspace(uid: Uuid, origin: &str, ws_id: Uuid) {
    save_persisted_notebook_offline_queue(uid, origin, ws_id, &NotebookOfflineQueue::default());
}

pub fn remove_note_from_persisted_notebook_offline_queue(
    uid: Uuid,
    origin: &str,
    ws_id: Uuid,
    note_id: Uuid,
) {
    let mut q = load_persisted_notebook_offline_queue(uid, origin, ws_id);
    let changed = q.pending_note_creates.remove(&note_id)
        | q.pending_note_saves.remove(&note_id)
        | q.pending_note_deletes.remove(&note_id)
        | q.pending_note_trash_ops.remove(&note_id).is_some()
        | q.pending_note_folder_moves.remove(&note_id).is_some();
    if changed {
        save_persisted_notebook_offline_queue(uid, origin, ws_id, &q);
    }
}

pub fn clear_persisted_notebook_offline_queues_for_account(uid: Uuid, origin: &str) {
    if uid.is_nil() {
        return;
    }
    let idx_key = nb_offline_queue_idx_key(uid, origin);
    if let Some(raw) = nsh_core::storage::Storage::get_item(&idx_key)
        && let Ok(ws_ids) = serde_json::from_str::<Vec<Uuid>>(&raw)
    {
        for wid in ws_ids {
            nsh_core::storage::Storage::remove_item(&nb_offline_queue_key(uid, origin, wid));
        }
    }
    nsh_core::storage::Storage::remove_item(&idx_key);
}

pub(crate) fn load_persisted_touch_id_pref_flag() -> bool {
    match nsh_core::storage::Storage::get_item(PREF_NB_TOUCH_ID).as_deref() {
        Some("0" | "false") => false,
        Some("1" | "true") => true,
        _ => true,
    }
}

fn load_persisted_auto_lock_mins() -> u32 {
    nsh_core::storage::Storage::get_item(PREF_NB_AUTO_LOCK_MINS)
        .and_then(|s| s.trim().parse::<u32>().ok())
        .filter(|m| matches!(m, 0 | 1 | 5 | 15 | 30))
        .unwrap_or(5)
}

impl NotebookClientState {
    pub fn new(
        live_mode: bool,
        ws_id: Uuid,
        default_channel_id: Option<Uuid>,
        owner_id: Uuid,
    ) -> Self {
        let notes = signal(Vec::<DecryptedNotebookNote>::new());
        let folders = signal(Vec::<DecryptedNotebookFolder>::new());
        let active_note_id = signal(None::<Uuid>);
        let scope_filter = signal(NotebookScopeFilter::All);
        let tag_filter = signal(None::<String>);
        let search_query = signal(String::new());
        let search_fts_hits = signal(None::<(String, Arc<HashSet<Uuid>>)>);
        let struct_rev = signal(0u64);
        let notes_len_memo = computed(move || notes.with(Vec::len));
        let folder_counts_memo = computed(move || {
            let _rev = struct_rev.get();
            let _nlen = notes_len_memo.get();
            folders.with(|fs| {
                notes.with_untracked(|ns| Arc::new(Self::folder_recursive_counts_in(fs, ns)))
            })
        });
        let last_edited_note = signal((None::<Uuid>, 0u64));

        let filtered_ids_memo = computed(move || {
            let scope = scope_filter.get();
            let tag = tag_filter.get();
            let q = search_query.get();
            let q_trimmed = q.trim();
            let fts_hits_opt = search_fts_hits.get();
            let _rev = struct_rev.get();
            let _note_len = notes_len_memo.get();
            let _folder_len = folders.with(Vec::len);

            let q_lower = q_trimmed.to_lowercase();
            let matching_fts: Option<Arc<HashSet<Uuid>>> = if !q_lower.is_empty() {
                fts_hits_opt
                    .filter(|(cached_q, _)| cached_q == q_trimmed)
                    .map(|(_, set)| set)
            } else {
                None
            };
            let folder_subtree: Option<HashSet<Uuid>> = match scope {
                NotebookScopeFilter::Folder(fid) => {
                    Some(folders.with_untracked(|fs| Self::folder_subtree_ids_in(fs, fid)))
                }
                _ => None,
            };
            let folder_names: HashMap<Uuid, String> = if !q_lower.is_empty() {
                folders.with_untracked(|fs| {
                    fs.iter()
                        .map(|f| (f.id, f.payload.name.to_lowercase()))
                        .collect()
                })
            } else {
                HashMap::new()
            };

            let ids = notes.with_untracked(|all| {
                let mut rows: Vec<(Uuid, bool, DateTime<Utc>)> = all
                    .iter()
                    .filter(|n| match scope {
                        NotebookScopeFilter::Trash => n.is_trashed(),
                        NotebookScopeFilter::All => !n.is_trashed(),
                        NotebookScopeFilter::Unfiled => !n.is_trashed() && n.folder_id.is_none(),
                        NotebookScopeFilter::Private => !n.is_trashed() && n.scope == "private",
                        NotebookScopeFilter::ChannelAll => !n.is_trashed() && n.scope == "channel",
                        NotebookScopeFilter::Channel(cid) => {
                            !n.is_trashed() && n.scope == "channel" && n.channel_id == Some(cid)
                        }
                        NotebookScopeFilter::Folder(_) => {
                            !n.is_trashed()
                                && n.folder_id.is_some_and(|fid| {
                                    folder_subtree
                                        .as_ref()
                                        .is_some_and(|set| set.contains(&fid))
                                })
                        }
                        NotebookScopeFilter::Starred => !n.is_trashed() && n.is_starred,
                        NotebookScopeFilter::Locked => !n.is_trashed() && n.is_locked,
                    })
                    .filter(|n| {
                        tag.as_deref().is_none_or(|t| {
                            !n.is_locked_hidden()
                                && n.payload.tags.iter().any(|nt| nt.eq_ignore_ascii_case(t))
                        })
                    })
                    .filter(|n| {
                        if q_lower.is_empty() {
                            return true;
                        }
                        let folder_hit = n
                            .folder_id
                            .and_then(|fid| folder_names.get(&fid))
                            .is_some_and(|name| name.contains(&q_lower));
                        if n.is_locked_hidden() {
                            return folder_hit;
                        }
                        let tag_hit = n
                            .payload
                            .tags
                            .iter()
                            .any(|t| t.to_lowercase().contains(&q_lower));
                        folder_hit
                            || tag_hit
                            || matching_fts.as_ref().is_some_and(|set| set.contains(&n.id))
                            || n.payload.title.to_lowercase().contains(&q_lower)
                    })
                    .map(|n| (n.id, n.is_pinned, n.updated_at))
                    .collect();
                rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
                rows.into_iter().map(|(id, _, _)| id).collect::<Vec<Uuid>>()
            });
            Arc::new(ids)
        });

        let visible_active_note_id_memo = computed(move || {
            let ids = filtered_ids_memo.get();
            let cur = active_note_id.get();
            if ids.is_empty() {
                return None;
            }
            if let Some(cid) = cur
                && ids.contains(&cid)
            {
                return Some(cid);
            }
            ids.first().copied()
        });

        let state = Self {
            vault_stage: signal(if live_mode {
                NotebookVaultStage::Loading
            } else {
                NotebookVaultStage::Unlocked
            }),
            vault_dto: signal(None),
            has_recovery_code: signal(false),
            key_fingerprint: signal(String::new()),
            notes,
            folders,
            expanded_folder_ids: signal(HashSet::new()),
            active_note_id,
            scope_filter,
            tag_filter,
            search_query,
            focus_mode: signal(false),
            desktop_dir_drawer_open: signal(false),
            sync_status: signal(NotebookSyncStatus::Synced),
            mobile_detail_open: signal(false),
            mobile_folders_open: signal(false),
            mobile_active_folder_id: signal(None),
            mobile_editing: signal(false),
            mobile_reordering: signal(false),
            dragging_note_id: signal(None),
            drag_hover_folder: signal(None),
            folder_picker_popover_open: signal(false),
            folder_editor_name: signal(String::new()),
            folder_editor_parent: signal(None),
            folder_editor_color: signal(NotebookFolderColor::Tide),
            folder_editor_error: signal(None),
            panel_preview_note: signal(None),
            panel_editing: signal(false),
            block_drop_target: signal(None),
            mobile_drag: signal(None),
            mobile_reorder_rects: stored(HashMap::new()),
            touch_id_enabled: signal(false),
            biometric_available: signal(false),
            auto_lock_minutes: signal(load_persisted_auto_lock_mins()),
            busy: signal(false),
            error_text: signal(None),
            failed_attempts: signal(0),
            pending_recovery_code: signal(None),
            pending_recovery_req: stored(None),
            md_source_debounce_gen: stored(0),
            md_source_dirty_note: stored(None),
            pw_input: signal(String::new()),
            pw_confirm_input: signal(String::new()),
            pw_old_input: signal(String::new()),
            pw_ack: signal(false),
            rec_ack: signal(false),
            rec_input: signal(String::new()),
            single_lock_pw_input: signal(String::new()),
            single_lock_error: signal(None),
            toc_popover_open: signal(false),
            mode_popover_open: signal(false),
            more_popover_open: signal(false),
            new_note_popover_open: signal(false),
            slash_popover_open: signal(false),
            context_menu: signal(None),
            mobile_selection: signal(None),
            block_selections: stored(HashMap::new()),
            change_pw_expanded: signal(false),
            quick_todo_draft: signal(String::new()),
            share_selected_scope: signal("private".to_string()),
            share_selected_channel_id: signal(default_channel_id),
            share_send_card: signal(true),
            channel_member_keys: signal(Vec::new()),
            channel_member_keys_loading: signal(false),
            drag_hover: signal(false),
            tag_draft_input: signal(String::new()),
            tag_editor_note_id: signal(None),
            struct_rev,
            pending_vault_reset: signal(false),
            editor_mode: signal(NotebookEditorMode::RichBlocks),
            md_source_draft: signal(String::new()),
            md_preserved_images: stored(HashMap::new()),
            md_preserved_quotes: stored(Vec::new()),
            pending_focus_block_id: stored(None),
            active_block_id: signal(None),
            focus_block_req: signal(None),
            decrypted_image_uris: PerKeyLru::new(
                MAX_NOTEBOOK_IMAGE_RAM_ENTRIES,
                MAX_NOTEBOOK_IMAGE_RAM_BYTES,
            ),
            full_image_uris: PerKeyLru::new(
                MAX_NOTEBOOK_IMAGE_RAM_ENTRIES,
                MAX_NOTEBOOK_IMAGE_RAM_BYTES * 2,
            ),
            secrets: stored(None),
            search_index: stored(Arc::new(NotebookSearchIndex::new())),
            raw_encrypted_notes: stored(Vec::new()),
            raw_encrypted_folders: stored(Vec::new()),
            auto_lock_gen: stored(0),
            auto_lock_deadline_ms: stored(0),
            auto_lock_worker_id: stored(0),
            auto_lock_worker_session: stored(None),
            save_debounce_gen: stored(HashMap::new()),
            in_flight_creates: stored(HashSet::new()),
            in_flight_saves: stored(HashMap::new()),
            note_save_token_seq: stored(0),
            in_flight_shares: stored(HashSet::new()),
            in_flight_deletes: stored(HashSet::new()),
            in_flight_trash_ops: stored(HashSet::new()),
            in_flight_folder_ops: stored(HashMap::new()),
            in_flight_folder_deletes: stored(HashMap::new()),
            in_flight_note_folder_moves: stored(HashMap::new()),
            folder_op_token_seq: stored(0),
            note_folder_move_gen: stored(HashMap::new()),
            pending_note_folder_move_prev: stored(HashMap::new()),
            lock_flushed_while_saving: stored(HashMap::new()),
            unlock_gen: stored(0),
            vault_op_gen: stored(0),
            single_note_unlock_gen: stored(0),
            decrypt_gen: stored(0),
            security_recovery_copied: signal(false),
            security_confirm_regen_open: signal(false),
            security_confirm_uncopied_close_open: signal(false),
            security_pending_lock_after_uncopied: signal(false),
            single_note_unlock_busy: stored(false),
            single_lock_gate_note_id: stored(None),
            md_preserved_assets_note_id: stored(None),
            pending_save_after_create: stored(HashSet::new()),
            pending_resave_after_save: stored(HashSet::new()),
            pending_blob_deletes: stored(HashMap::new()),
            pending_offline_creates: stored(HashSet::new()),
            pending_offline_saves: stored(HashSet::new()),
            pending_offline_deletes: stored(HashSet::new()),
            pending_note_trash_ops: stored(HashMap::new()),
            pending_folder_creates: stored(HashSet::new()),
            pending_folder_updates: stored(HashSet::new()),
            pending_folder_deletes: stored(HashSet::new()),
            pending_note_folder_moves: stored(HashMap::new()),
            in_flight_image_fetches: stored(HashSet::new()),
            in_flight_conflict_reencrypts: stored(HashSet::new()),
            notebook_md_cache_keys: stored(HashMap::new()),
            md_evict_gen: stored(0),
            parsed_markdown_cache: stored(None),
            last_sync_seq: stored(0),
            hydrated_workspace: stored(None),
            hydrate_gen: stored(0),
            search_fts_hits,
            search_index_rev: signal(0u64),
            search_query_gen: stored(0),
            notes_len_memo,
            folder_counts_memo,
            last_edited_note,
            filtered_ids_memo,
            visible_active_note_id_memo,
        };
        if !live_mode {
            state.seed_demo_vault_and_notes(ws_id, default_channel_id, owner_id);
        }
        state
    }

    pub fn persist_touch_id_pref(self, enabled: bool) {
        let bio_avail = self.biometric_available.get_untracked();
        let effective = enabled && bio_avail;
        self.touch_id_enabled.set(effective);
        let _ = nsh_core::storage::Storage::set_item(
            PREF_NB_TOUCH_ID,
            if effective { "1" } else { "0" },
        );
    }

    pub fn current_md_evict_gen(self) -> u64 {
        self.md_evict_gen.with(|g| *g)
    }

    pub fn record_notebook_md_cache_key(self, note_id: Uuid, key: (u64, u64)) {
        self.notebook_md_cache_keys.with(|map| {
            map.entry(note_id).or_default().insert(key);
        });
    }

    pub fn evict_note_markdown_cache(self, note_id: Uuid) {
        self.md_evict_gen.with(|g| *g = g.wrapping_add(1));
        let removed = self.notebook_md_cache_keys.with(|map| map.remove(&note_id));
        if let Some(keys) = removed
            && !keys.is_empty()
            && let Some(cache) = self.parsed_markdown_cache.with(|c| *c)
        {
            cache.retain_with(|k, _| !keys.contains(k), |_| {});
        }
    }

    pub fn evict_all_notebook_markdown_cache(self) {
        self.md_evict_gen.with(|g| *g = g.wrapping_add(1));
        let mut all_keys: HashSet<(u64, u64)> = HashSet::new();
        self.notebook_md_cache_keys.with(|map| {
            for (_, ks) in map.drain() {
                all_keys.extend(ks);
            }
        });
        if !all_keys.is_empty()
            && let Some(cache) = self.parsed_markdown_cache.with(|c| *c)
        {
            cache.retain_with(|k, _| !all_keys.contains(k), |_| {});
        }
    }

    pub fn purge_note_image_ram_caches(self, note: &DecryptedNotebookNote) {
        let mut to_drop = HashSet::new();
        let mut img_keys = Vec::new();
        for b in &note.payload.blocks {
            if let NoteBlock::Images { items, .. } = b {
                for im in items {
                    to_drop.insert(im.blob_id);
                    img_keys.push(im.id.clone());
                    img_keys.push(im.blob_id.to_string());
                    if let Some(tid) = im.thumb_blob_id {
                        to_drop.insert(tid);
                    }
                }
            }
        }
        if !to_drop.is_empty() {
            self.decrypted_image_uris
                .retain_with(|k, _| !to_drop.contains(k), |_| {});
            self.full_image_uris
                .retain_with(|k, _| !to_drop.contains(k), |_| {});
        }
        if !img_keys.is_empty() {
            self.md_preserved_images.with(|map| {
                for k in &img_keys {
                    map.remove(k);
                }
            });
        }
    }

    pub fn reset_security_dialog_state(self) {
        batch(|| {
            self.security_recovery_copied.set(false);
            self.security_confirm_regen_open.set(false);
            self.security_confirm_uncopied_close_open.set(false);
            self.security_pending_lock_after_uncopied.set(false);
        });
    }

    pub fn mark_note_content_edited(self, note_id: Uuid) {
        let next = self
            .last_edited_note
            .get_untracked()
            .1
            .wrapping_add(1)
            .max(1);
        self.last_edited_note.set((Some(note_id), next));
    }

    pub fn sync_md_source_draft_for_active(self) {
        self.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
        self.md_source_dirty_note.replace(None);
        if self.editor_mode.get_untracked() != NotebookEditorMode::MarkdownSource {
            return;
        }
        // Use `with_untracked` so callers inside reactive scopes (e.g.
        // `render_desktop_editor_pane` dynamic/effect) NEVER accidentally
        // subscribe to `self.notes` (W5-06).
        let next_draft = self
            .active_note_id
            .get_untracked()
            .and_then(|id| {
                self.notes
                    .with_untracked(|all| all.iter().find(|n| n.id == id).cloned())
            })
            .filter(|n| !n.is_locked_hidden())
            .map(|n| {
                self.cache_note_markdown_assets_for(n.id, &n.payload);
                n.payload.to_editable_markdown()
            })
            .unwrap_or_default();
        self.md_source_draft.set(next_draft);
    }

    pub fn clear_search_index_async(self) {
        let idx = self.search_index.with(|i| i.clone());
        let ep = idx.invalidate_for_clear();
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let _ = nsh_core::prelude::blocking(move || idx.clear_storage_for_epoch(ep)).await;
            #[cfg(target_arch = "wasm32")]
            {
                nsh_core::prelude::next_frame().await;
                idx.clear_storage_for_epoch(ep);
            }
        });
    }

    pub fn persist_auto_lock_pref(self, mins: u32) {
        self.auto_lock_minutes.set(mins);
        let _ = nsh_core::storage::Storage::set_item(PREF_NB_AUTO_LOCK_MINS, mins.to_string());
    }

    /// Updates `search_query` and runs full-text SQLite FTS5 matching off the
    /// Engine/UI thread so keystrokes never exceed the 240Hz frame budget.
    pub fn set_search_query(self, query: String) {
        self.search_query.set(query.clone());
        let trimmed = query.trim().to_string();
        let next_gen = self.search_query_gen.with(|g| {
            *g = g.wrapping_add(1);
            *g
        });
        if trimmed.is_empty() {
            self.search_fts_hits.set(None);
            return;
        }
        let idx = self.search_index.with(|i| i.clone());
        let trimmed_for_task = trimmed.clone();
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let hits: HashSet<Uuid> = nsh_core::prelude::blocking(move || {
                idx.search(&trimmed_for_task, 200).into_iter().collect()
            })
            .await
            .unwrap_or_default();
            #[cfg(target_arch = "wasm32")]
            let hits: HashSet<Uuid> = {
                nsh_core::prelude::next_frame().await;
                idx.search(&trimmed_for_task, 200).into_iter().collect()
            };
            if self.search_query_gen.with(|g| *g) == next_gen {
                self.search_fts_hits.set(Some((trimmed, Arc::new(hits))));
                self.sync_active_note_to_filtered();
            }
        });
    }

    /// Seeds real XChaCha20-Poly1305 / Argon2id demo notes for offline preview &
    /// deterministic headless testing (zero raw CJK — English fixture titles).
    pub fn seed_demo_vault_and_notes(
        self,
        ws_id: Uuid,
        default_channel_id: Option<Uuid>,
        owner_id: Uuid,
    ) {
        let demo_pw = "OarChat-Quiet-Precision-2026";
        let Ok((secrets, setup_req, _)) = notebook_crypto::setup_vault(
            owner_id,
            demo_pw,
            false,
            oarchat_core::KdfParams::TEST_FAST,
        ) else {
            return;
        };
        let now = Utc::now();
        let vault = NotebookVaultDto {
            user_id: owner_id,
            kdf_algorithm: setup_req.kdf_algorithm,
            kdf_salt_b64: setup_req.kdf_salt_b64,
            kdf_mem_kib: setup_req.kdf_mem_kib,
            kdf_iters: setup_req.kdf_iters,
            kdf_parallelism: setup_req.kdf_parallelism,
            wrapped_master_key_b64: setup_req.wrapped_master_key_b64,
            wrapped_master_key_nonce_b64: setup_req.wrapped_master_key_nonce_b64,
            recovery_wrapped_master_key_b64: None,
            recovery_wrapped_master_key_nonce_b64: None,
            has_recovery_code: false,
            x25519_public_key_b64: setup_req.x25519_public_key_b64,
            wrapped_x25519_private_key_b64: setup_req.wrapped_x25519_private_key_b64,
            wrapped_x25519_private_key_nonce_b64: setup_req.wrapped_x25519_private_key_nonce_b64,
            key_fingerprint: setup_req.key_fingerprint.clone(),
            vault_version: 1,
            updated_at: now,
        };

        let n1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0001);
        let n2_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0002);
        let n3_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0001_0003);

        let p1 = NotePlaintextPayload {
            title: "Quiet Precision v5.0 Walkthrough Notes".to_string(),
            tags: vec!["#design-system".to_string(), "#240hz".to_string()],
            blocks: vec![
                NoteBlock::Callout {
                    id: "c1".into(),
                    tone: "security".into(),
                    title: "End-to-End Encrypted Channel Note".into(),
                    text: "Encrypted locally with XChaCha20-Poly1305 before cloud sync. Only verified channel members hold wrapped DEK envelopes.".into(),
                },
                NoteBlock::Heading {
                    id: "h1".into(),
                    level: 2,
                    text: "Core Architecture & 240Hz Budget".into(),
                },
                NoteBlock::Paragraph {
                    id: "p1".into(),
                    text: "All Argon2id derivation, XChaCha20 encryption, EXIF stripping, and SQLite WAL persistence run strictly off the UI thread so every frame stays under 4.16ms.".into(),
                },
                NoteBlock::Heading {
                    id: "h2".into(),
                    level: 2,
                    text: "Release Verification Checklist".into(),
                },
                NoteBlock::Todo {
                    id: "t1".into(),
                    done: true,
                    text: "Verify optional Recovery Code skip flow".into(),
                },
                NoteBlock::Todo {
                    id: "t2".into(),
                    done: true,
                    text: "Verify independent Notebook Password separated from login password".into(),
                },
                NoteBlock::Todo {
                    id: "t3".into(),
                    done: false,
                    text: "Attach EXIF-stripped encrypted design walkthrough screenshots".into(),
                },
                NoteBlock::Code {
                    id: "code1".into(),
                    lang: "Rust".into(),
                    code: "let (payload, dek) = decrypt_note_payload(&note_dto, &vault_secrets)?;".into(),
                },
            ],
        };

        let p2 = NotePlaintextPayload {
            title: "Production Key Rotation Runbook".to_string(),
            tags: vec!["#security".to_string()],
            blocks: vec![
                NoteBlock::Paragraph {
                    id: "p2_1".into(),
                    text: "Protected by independent single-note lock. Snippet is masked in note lists until unlocked with biometrics or Notebook Password.".into(),
                },
                NoteBlock::Todo {
                    id: "t2_1".into(),
                    done: false,
                    text: "Verify identity fingerprint with security lead before key rotation".into(),
                },
            ],
        };

        let p3 = NotePlaintextPayload {
            title: "Weekly Personal Architecture Scratchpad".to_string(),
            tags: vec!["#architecture".to_string()],
            blocks: vec![
                NoteBlock::Paragraph {
                    id: "p3_1".into(),
                    text: "In-memory SQLite :memory: FTS5 gives instant local search across unlocked notes while ensuring zero plaintext touches disk.".into(),
                },
            ],
        };

        let f1_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0001);
        let f2_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0002);
        let f3_id = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0002_0003);
        let folder_specs = [
            (f1_id, None, 0i32, "Projects", NotebookFolderColor::Tide),
            (
                f2_id,
                Some(f1_id),
                0i32,
                "Design System",
                NotebookFolderColor::Violet,
            ),
            (
                f3_id,
                None,
                1i32,
                "Personal Notes",
                NotebookFolderColor::Terracotta,
            ),
        ];
        let mut decrypted_folders = Vec::new();
        let mut raw_folder_dtos = Vec::new();
        for (fid, parent, order, fname, color) in folder_specs {
            let fp = FolderPlaintextPayload {
                name: fname.to_string(),
                color,
            };
            let fctx = FolderCryptoContext {
                workspace_id: ws_id,
                folder_id: fid,
                owner_id,
            };
            if let Ok(enc_f) = notebook_crypto::encrypt_folder_payload(&fp, &fctx, &secrets) {
                raw_folder_dtos.push(NotebookFolderDto {
                    id: fid,
                    workspace_id: ws_id,
                    owner_id,
                    parent_folder_id: parent,
                    sort_order: order,
                    cipher_alg: enc_f.cipher_alg,
                    ciphertext_b64: enc_f.ciphertext_b64,
                    ciphertext_nonce_b64: enc_f.ciphertext_nonce_b64,
                    version: 1,
                    created_at: now,
                    updated_at: now,
                });
                decrypted_folders.push(DecryptedNotebookFolder {
                    id: fid,
                    workspace_id: ws_id,
                    owner_id,
                    parent_folder_id: parent,
                    sort_order: order,
                    version: 1,
                    created_at: now,
                    updated_at: now,
                    payload: fp,
                });
            }
        }

        let specs = [
            (
                n1_id,
                if default_channel_id.is_some() {
                    "channel"
                } else {
                    "private"
                },
                default_channel_id,
                Some(f2_id),
                true,
                true,
                false,
                3i64,
                p1,
            ),
            (n2_id, "private", None, None, true, false, true, 1i64, p2),
            (
                n3_id,
                "private",
                None,
                Some(f3_id),
                false,
                true,
                false,
                1i64,
                p3,
            ),
        ];

        let mut decrypted = Vec::new();
        let mut raw_dtos = Vec::new();
        let idx = self.search_index.with(|i| i.clone());
        idx.clear();

        for (id, scope, ch_id, folder_id, pinned, starred, locked, members, payload) in specs {
            let nctx = NoteCryptoContext {
                workspace_id: ws_id,
                note_id: id,
                owner_id,
                scope,
                channel_id: ch_id,
                key_epoch: 1,
                is_locked: locked,
            };
            if let Ok(enc) = notebook_crypto::encrypt_note_payload(&payload, &nctx, &secrets, &[]) {
                let dto = NotebookNoteDto {
                    id,
                    workspace_id: ws_id,
                    owner_id,
                    scope: scope.to_string(),
                    channel_id: ch_id,
                    archived_channel_id: None,
                    folder_id,
                    is_pinned: pinned,
                    is_starred: starred,
                    is_locked: locked,
                    key_epoch: 1,
                    cipher_alg: notebook_crypto::NOTEBOOK_CIPHER_ALG.to_string(),
                    ciphertext_b64: enc.ciphertext_b64.clone(),
                    ciphertext_nonce_b64: enc.ciphertext_nonce_b64.clone(),
                    content_size_bytes: 256,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    envelope: enc.envelopes.first().cloned(),
                    member_count: members,
                };
                raw_dtos.push(dto);
                if !locked {
                    let fname = folder_id.and_then(|fid| {
                        decrypted_folders
                            .iter()
                            .find(|f| f.id == fid)
                            .map(|f| f.payload.name.as_str())
                    });
                    idx.upsert_with_folder(id, &payload, fname);
                }
                let (stored_payload, stored_dek) = if locked {
                    (
                        NotePlaintextPayload {
                            title: String::new(),
                            tags: Vec::new(),
                            blocks: Vec::new(),
                        },
                        None,
                    )
                } else {
                    (payload, Some(enc.dek))
                };
                decrypted.push(DecryptedNotebookNote {
                    id,
                    workspace_id: ws_id,
                    owner_id,
                    scope: scope.to_string(),
                    channel_id: ch_id,
                    archived_channel_id: None,
                    folder_id,
                    is_pinned: pinned,
                    is_starred: starred,
                    is_locked: locked,
                    unlocked_in_session: false,
                    key_epoch: 1,
                    version: 1,
                    trashed_at: None,
                    created_at: now,
                    updated_at: now,
                    member_count: members,
                    payload: stored_payload,
                    dek: stored_dek,
                });
            }
        }

        self.secrets.replace(Some(secrets));
        self.raw_encrypted_notes.replace(raw_dtos);
        self.raw_encrypted_folders.replace(raw_folder_dtos);
        self.vault_dto.set(Some(vault));
        self.has_recovery_code.set(false);
        self.key_fingerprint.set(setup_req.key_fingerprint);
        self.folders.set(decrypted_folders);
        self.expanded_folder_ids.set(HashSet::from([f1_id]));
        self.notes.set(decrypted);
        self.active_note_id.set(Some(n1_id));
        self.vault_stage.set(NotebookVaultStage::Unlocked);
    }

    pub fn is_unlocked(self) -> bool {
        self.vault_stage.get() == NotebookVaultStage::Unlocked
    }

    pub fn is_unlocked_untracked(self) -> bool {
        self.vault_stage.get_untracked() == NotebookVaultStage::Unlocked
    }

    pub fn find_active_note(self, note_id: Uuid) -> Option<DecryptedNotebookNote> {
        self.notes.with(|all| {
            all.iter()
                .find(|n| n.id == note_id && !n.is_trashed())
                .cloned()
        })
    }

    pub fn find_any_note(self, note_id: Uuid) -> Option<DecryptedNotebookNote> {
        self.notes
            .with(|all| all.iter().find(|n| n.id == note_id).cloned())
    }

    pub fn find_channel_note(self, channel_id: Uuid) -> Option<DecryptedNotebookNote> {
        self.notes.with(|all| {
            all.iter()
                .find(|n| {
                    !n.is_trashed() && n.scope == "channel" && n.channel_id == Some(channel_id)
                })
                .cloned()
        })
    }

    pub fn clear_inputs(self) {
        batch(|| {
            self.pw_input.set(String::new());
            self.pw_confirm_input.set(String::new());
            self.pw_old_input.set(String::new());
            self.pw_ack.set(false);
            self.rec_ack.set(false);
            self.rec_input.set(String::new());
            self.single_lock_pw_input.set(String::new());
            self.single_lock_error.set(None);
            self.error_text.set(None);
        });
    }

    pub fn bump_structure(self) {
        self.struct_rev
            .set(self.struct_rev.get_untracked().wrapping_add(1));
    }

    pub fn close_popovers(self) {
        batch(|| {
            self.toc_popover_open.set(false);
            self.mode_popover_open.set(false);
            self.more_popover_open.set(false);
            self.new_note_popover_open.set(false);
            self.slash_popover_open.set(false);
            self.folder_picker_popover_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            self.tag_editor_note_id.set(None);
            self.tag_draft_input.set(String::new());
            self.context_menu.set(None);
        });
    }

    pub fn has_open_popover_or_menu(self) -> bool {
        self.toc_popover_open.get()
            || self.mode_popover_open.get()
            || self.more_popover_open.get()
            || self.new_note_popover_open.get()
            || self.slash_popover_open.get()
            || self.folder_picker_popover_open.get()
            || self.tag_editor_note_id.with(Option::is_some)
            || self.context_menu.with(Option::is_some)
    }

    pub fn has_open_popover_or_menu_untracked(self) -> bool {
        self.toc_popover_open.get_untracked()
            || self.mode_popover_open.get_untracked()
            || self.more_popover_open.get_untracked()
            || self.new_note_popover_open.get_untracked()
            || self.slash_popover_open.get_untracked()
            || self.folder_picker_popover_open.get_untracked()
            || self.tag_editor_note_id.with_untracked(Option::is_some)
            || self.context_menu.with_untracked(Option::is_some)
    }

    /// Steps back exactly ONE mobile navigation level inside Notebook:
    /// `Reorder -> Detail -> Subfolder -> Parent Folder -> All Folders -> List`.
    /// Returns `true` if a Notebook sub-level was popped, or `false` when
    /// already at the Notebook root screen (List / Vault Gate).
    pub fn step_back_mobile(self) -> bool {
        if self.vault_stage.get_untracked() != NotebookVaultStage::Unlocked {
            return false;
        }
        if self.mobile_detail_open.get_untracked() && self.mobile_reordering.get_untracked() {
            batch(|| {
                self.mobile_reordering.set(false);
                self.mobile_drag.set(None);
            });
            return true;
        }
        if self.mobile_detail_open.get_untracked() {
            batch(|| {
                self.mobile_detail_open.set(false);
                self.desktop_dir_drawer_open.set(false);
                self.mobile_editing.set(false);
                self.mobile_reordering.set(false);
                self.mobile_drag.set(None);
                self.mobile_selection.set(None);
            });
            return true;
        }
        if let Some(active_fid) = self.mobile_active_folder_id.get_untracked() {
            let parent = self
                .find_folder_untracked(active_fid)
                .and_then(|f| f.parent_folder_id);
            self.mobile_active_folder_id.set(parent);
            return true;
        }
        if self.mobile_folders_open.get_untracked() {
            self.mobile_folders_open.set(false);
            return true;
        }
        false
    }

    pub fn reset_mobile_nav(self) {
        batch(|| {
            self.mobile_detail_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            self.mobile_folders_open.set(false);
            self.mobile_active_folder_id.set(None);
            self.mobile_editing.set(false);
            self.mobile_reordering.set(false);
            self.mobile_drag.set(None);
            self.mobile_selection.set(None);
        });
    }

    pub fn open_tag_editor(self, note_id: Uuid) {
        batch(|| {
            self.toc_popover_open.set(false);
            self.mode_popover_open.set(false);
            self.more_popover_open.set(false);
            self.new_note_popover_open.set(false);
            self.slash_popover_open.set(false);
            self.folder_picker_popover_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            self.context_menu.set(None);
            self.mobile_selection.set(None);
            self.tag_draft_input.set(String::new());
            self.tag_editor_note_id.set(Some(note_id));
        });
        self.request_focus_block(NB_FOCUS_TAG_ADD.to_string());
    }

    pub fn find_folder(self, folder_id: Uuid) -> Option<DecryptedNotebookFolder> {
        self.folders
            .with(|all| all.iter().find(|f| f.id == folder_id).cloned())
    }

    pub fn find_folder_untracked(self, folder_id: Uuid) -> Option<DecryptedNotebookFolder> {
        self.folders
            .with_untracked(|all| all.iter().find(|f| f.id == folder_id).cloned())
    }

    pub fn folder_children(
        self,
        parent_id: Option<Uuid>,
        track: bool,
    ) -> Vec<DecryptedNotebookFolder> {
        let collect = |all: &Vec<DecryptedNotebookFolder>| {
            let mut kids: Vec<_> = all
                .iter()
                .filter(|f| f.parent_folder_id == parent_id)
                .cloned()
                .collect();
            kids.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            kids
        };
        if track {
            self.folders.with(collect)
        } else {
            self.folders.with_untracked(collect)
        }
    }

    /// 0-indexed depth of a folder (`0` = root, `1` = subfolder, `2` = level 3).
    pub fn folder_depth_in(folders: &[DecryptedNotebookFolder], folder_id: Uuid) -> usize {
        let mut depth = 0usize;
        let mut cur = folders.iter().find(|f| f.id == folder_id);
        let mut seen = HashSet::new();
        while let Some(f) = cur {
            if !seen.insert(f.id) || depth >= NOTEBOOK_FOLDER_MAX_DEPTH {
                break;
            }
            if let Some(pid) = f.parent_folder_id {
                depth += 1;
                cur = folders.iter().find(|x| x.id == pid);
            } else {
                break;
            }
        }
        depth
    }

    pub fn folder_subtree_ids_in(
        folders: &[DecryptedNotebookFolder],
        folder_id: Uuid,
    ) -> HashSet<Uuid> {
        let mut out = HashSet::from([folder_id]);
        let mut stack = vec![folder_id];
        while let Some(cur) = stack.pop() {
            for f in folders {
                if f.parent_folder_id == Some(cur) && out.insert(f.id) {
                    stack.push(f.id);
                }
            }
        }
        out
    }

    pub fn folder_path_in(
        folders: &[DecryptedNotebookFolder],
        folder_id: Uuid,
    ) -> Vec<DecryptedNotebookFolder> {
        let mut out = Vec::new();
        let mut cur = folders.iter().find(|f| f.id == folder_id);
        let mut seen = HashSet::new();
        while let Some(f) = cur {
            if !seen.insert(f.id) || out.len() >= NOTEBOOK_FOLDER_MAX_DEPTH {
                break;
            }
            out.push(f.clone());
            cur = f
                .parent_folder_id
                .and_then(|pid| folders.iter().find(|x| x.id == pid));
        }
        out.reverse();
        out
    }

    /// Validates whether `editing_id` (or a new folder when `None`) can be
    /// placed under `new_parent` without cycles or exceeding 3 levels total.
    pub fn can_assign_folder_parent(
        folders: &[DecryptedNotebookFolder],
        editing_id: Option<Uuid>,
        new_parent: Option<Uuid>,
    ) -> bool {
        let Some(pid) = new_parent else {
            return true;
        };
        if editing_id == Some(pid) || !folders.iter().any(|f| f.id == pid) {
            return false;
        }
        if let Some(eid) = editing_id
            && Self::folder_subtree_ids_in(folders, eid).contains(&pid)
        {
            return false;
        }
        let parent_depth = Self::folder_depth_in(folders, pid);
        let mut subtree_height = 0usize;
        if let Some(eid) = editing_id {
            let mut stack = vec![(eid, 0usize)];
            let mut seen = HashSet::from([eid]);
            while let Some((node, h)) = stack.pop() {
                subtree_height = subtree_height.max(h);
                for f in folders {
                    if f.parent_folder_id == Some(node) && seen.insert(f.id) {
                        stack.push((f.id, h + 1));
                    }
                }
            }
        }
        (parent_depth + 1) + 1 + subtree_height <= NOTEBOOK_FOLDER_MAX_DEPTH
    }

    /// Returns all folders in deterministic pre-order DFS traversal `(folder, depth)`.
    pub fn ordered_folders_with_depth(
        all: &[DecryptedNotebookFolder],
    ) -> Vec<(DecryptedNotebookFolder, usize)> {
        fn walk(
            all: &[DecryptedNotebookFolder],
            parent_id: Option<Uuid>,
            depth: usize,
            out: &mut Vec<(DecryptedNotebookFolder, usize)>,
        ) {
            if depth >= NOTEBOOK_FOLDER_MAX_DEPTH {
                return;
            }
            let mut kids: Vec<_> = all
                .iter()
                .filter(|f| f.parent_folder_id == parent_id)
                .cloned()
                .collect();
            kids.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            for k in kids {
                let fid = k.id;
                out.push((k, depth));
                walk(all, Some(fid), depth + 1, out);
            }
        }
        let mut out = Vec::with_capacity(all.len());
        walk(all, None, 0, &mut out);
        out
    }

    /// Returns currently visible folders `(folder, depth, has_children)` respecting `expanded`.
    pub fn visible_folders_with_depth(
        all: &[DecryptedNotebookFolder],
        expanded: &HashSet<Uuid>,
    ) -> Vec<(DecryptedNotebookFolder, usize, bool)> {
        fn walk(
            all: &[DecryptedNotebookFolder],
            expanded: &HashSet<Uuid>,
            parent_id: Option<Uuid>,
            depth: usize,
            out: &mut Vec<(DecryptedNotebookFolder, usize, bool)>,
        ) {
            if depth >= NOTEBOOK_FOLDER_MAX_DEPTH {
                return;
            }
            let mut kids: Vec<_> = all
                .iter()
                .filter(|f| f.parent_folder_id == parent_id)
                .cloned()
                .collect();
            kids.sort_by(|a, b| {
                a.sort_order
                    .cmp(&b.sort_order)
                    .then_with(|| a.created_at.cmp(&b.created_at))
            });
            for k in kids {
                let fid = k.id;
                let has_children = all.iter().any(|x| x.parent_folder_id == Some(fid));
                out.push((k, depth, has_children));
                if has_children && expanded.contains(&fid) {
                    walk(all, expanded, Some(fid), depth + 1, out);
                }
            }
        }
        let mut out = Vec::with_capacity(all.len());
        walk(all, expanded, None, 0, &mut out);
        out
    }

    pub fn toggle_folder_expanded(self, folder_id: Uuid) {
        self.expanded_folder_ids.update(|set| {
            if !set.remove(&folder_id) {
                set.insert(folder_id);
            }
        });
    }

    pub fn ensure_folder_expanded(self, folder_id: Uuid) {
        self.expanded_folder_ids.update(|set| {
            set.insert(folder_id);
        });
    }

    /// Computes recursive non-trashed note counts for ALL folders in a single
    /// O(F + N) pass by walking each note's ancestor chain (depth <= 3) instead
    /// of running O(F) BFS scans per folder (#071, #081).
    pub fn folder_recursive_counts_in(
        folders: &[DecryptedNotebookFolder],
        notes: &[DecryptedNotebookNote],
    ) -> HashMap<Uuid, usize> {
        let mut parent_of: HashMap<Uuid, Option<Uuid>> = HashMap::with_capacity(folders.len());
        for f in folders {
            parent_of.insert(f.id, f.parent_folder_id);
        }
        let mut counts: HashMap<Uuid, usize> = HashMap::with_capacity(folders.len());
        for n in notes {
            if n.is_trashed() {
                continue;
            }
            let Some(mut cur) = n.folder_id else {
                continue;
            };
            let mut visited = [Uuid::nil(); NOTEBOOK_FOLDER_MAX_DEPTH + 2];
            let mut depth = 0usize;
            while depth < visited.len() {
                if !parent_of.contains_key(&cur) || visited[..depth].contains(&cur) {
                    break;
                }
                visited[depth] = cur;
                depth += 1;
                *counts.entry(cur).or_insert(0) += 1;
                match parent_of.get(&cur).copied().flatten() {
                    Some(parent) => cur = parent,
                    None => break,
                }
            }
        }
        counts
    }

    pub fn folder_note_count_in(
        folders: &[DecryptedNotebookFolder],
        notes: &[DecryptedNotebookNote],
        folder_id: Uuid,
        recursive: bool,
    ) -> usize {
        if recursive {
            let ids = Self::folder_subtree_ids_in(folders, folder_id);
            notes
                .iter()
                .filter(|n| !n.is_trashed() && n.folder_id.is_some_and(|fid| ids.contains(&fid)))
                .count()
        } else {
            notes
                .iter()
                .filter(|n| !n.is_trashed() && n.folder_id == Some(folder_id))
                .count()
        }
    }

    pub fn close_tag_editor(self) {
        batch(|| {
            self.tag_editor_note_id.set(None);
            self.tag_draft_input.set(String::new());
        });
    }

    pub fn all_known_tags(self) -> Vec<String> {
        let mut set = std::collections::BTreeSet::new();
        self.notes.with(|all| {
            for n in all {
                if !n.is_trashed() {
                    for t in &n.payload.tags {
                        set.insert(t.clone());
                    }
                }
            }
        });
        set.into_iter().collect()
    }

    pub fn close_context_menu(self) {
        self.context_menu.set(None);
    }

    pub fn open_context_menu(
        self,
        target: NotebookContextTarget,
        client_x: f32,
        client_y: f32,
        is_mobile_sheet: bool,
    ) {
        let keep_tag_editor = matches!(
            target,
            NotebookContextTarget::TextField {
                field: NotebookTextFieldKind::TagDraft,
                ..
            }
        );
        batch(|| {
            self.toc_popover_open.set(false);
            self.mode_popover_open.set(false);
            self.more_popover_open.set(false);
            self.new_note_popover_open.set(false);
            self.slash_popover_open.set(false);
            self.folder_picker_popover_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            if !keep_tag_editor {
                self.tag_editor_note_id.set(None);
                self.tag_draft_input.set(String::new());
            }
            self.context_menu.set(Some(NotebookContextMenuState {
                target,
                client_x,
                client_y,
                is_mobile_sheet,
            }));
        });
    }

    pub fn record_selection(self, key: &str, start: u32, end: u32) {
        let (s, e) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        self.block_selections.with(|map| {
            map.insert(key.to_string(), (s, e));
        });
    }

    pub fn selection_for(self, key: &str) -> (u32, u32) {
        self.block_selections
            .with(|map| map.get(key).copied().unwrap_or((0, 0)))
    }

    pub fn cache_note_markdown_assets(self, payload: &NotePlaintextPayload) {
        self.md_preserved_assets_note_id.replace(None);
        self.md_preserved_images.with(|map| {
            map.clear();
            for b in &payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        map.insert(im.id.clone(), im.clone());
                        map.insert(im.blob_id.to_string(), im.clone());
                    }
                }
            }
        });
        self.md_preserved_quotes.with(|qs| {
            qs.clear();
            for b in &payload.blocks {
                if let NoteBlock::Quote {
                    channel_id: Some(_),
                    ..
                } = b
                    && !qs.iter().any(|existing| existing == b)
                {
                    qs.push(b.clone());
                }
            }
        });
    }

    /// Caches Markdown image & quote metadata for `note_id`: clears previous
    /// entries ONLY when switching to a different note, and merges incrementally
    /// on same-note re-renders so temporarily cut `e2ee://` images / channel
    /// quotes survive unrelated `struct_rev` bumps (#023).
    pub fn cache_note_markdown_assets_for(self, note_id: Uuid, payload: &NotePlaintextPayload) {
        let same_note = self.md_preserved_assets_note_id.get() == Some(note_id);
        self.md_preserved_assets_note_id.replace(Some(note_id));
        self.md_preserved_images.with(|map| {
            if !same_note {
                map.clear();
            }
            for b in &payload.blocks {
                if let NoteBlock::Images { items, .. } = b {
                    for im in items {
                        map.insert(im.id.clone(), im.clone());
                        map.insert(im.blob_id.to_string(), im.clone());
                    }
                }
            }
        });
        self.md_preserved_quotes.with(|qs| {
            if !same_note {
                qs.clear();
            }
            for b in &payload.blocks {
                if let NoteBlock::Quote {
                    channel_id: Some(_),
                    ..
                } = b
                    && !qs.iter().any(|existing| existing == b)
                {
                    qs.push(b.clone());
                }
            }
        });
    }

    pub fn set_pending_focus_block(self, block_id: String) {
        if is_focus_sentinel(&block_id) {
            self.active_block_id.set(None);
        } else {
            self.active_block_id.set(Some(block_id.clone()));
        }
        self.pending_focus_block_id.replace(Some(block_id));
    }

    pub fn request_focus_block(self, block_id: String) {
        let next_seq = self
            .focus_block_req
            .with_untracked(|cur| cur.as_ref().map_or(1, |(_, n)| n.wrapping_add(1)));
        let active_val = (!is_focus_sentinel(&block_id)).then(|| block_id.clone());
        batch(|| {
            self.active_block_id.set(active_val);
            self.focus_block_req.set(Some((block_id, next_seq)));
        });
    }

    pub fn take_pending_focus_block(self, block_id: &str) -> bool {
        self.pending_focus_block_id.with(|slot| {
            if slot.as_deref() == Some(block_id) {
                *slot = None;
                true
            } else {
                false
            }
        })
    }

    /// Wipes all decrypted plaintext notes, RAM image URIs, `:memory:` FTS5
    /// search index, Markdown AST cache entries, search/filter drafts, and
    /// `VaultSecrets` (ZeroizeOnDrop).
    pub fn wipe_decrypted_memory(self, next_stage: NotebookVaultStage) {
        self.secrets.replace(None);
        self.clear_search_index_async();
        self.evict_all_notebook_markdown_cache();
        self.decrypted_image_uris.clear();
        self.full_image_uris.clear();
        self.save_debounce_gen.with(|m| m.clear());
        self.in_flight_creates.with(|s| s.clear());
        self.in_flight_shares.with(|s| s.clear());
        self.in_flight_deletes.with(|s| s.clear());
        self.in_flight_trash_ops.with(|s| s.clear());
        self.in_flight_folder_ops.with(|m| m.clear());
        self.in_flight_folder_deletes.with(|m| m.clear());
        self.in_flight_note_folder_moves.with(|m| m.clear());
        self.note_folder_move_gen.with(|m| m.clear());
        self.pending_note_folder_move_prev.with(|m| m.clear());
        self.unlock_gen.with(|g| *g = g.wrapping_add(1));
        self.vault_op_gen.with(|g| *g = g.wrapping_add(1));
        self.single_note_unlock_gen.with(|g| *g = g.wrapping_add(1));
        self.decrypt_gen.with(|g| *g = g.wrapping_add(1));
        // NOTE: `in_flight_saves` (token-guarded) and `lock_flushed_while_saving`
        // are intentionally preserved across lock/workspace-switch so in-flight
        // PATCHes remain mutually excluded on quick unlock or ws A->B->A (W2b-F1/F2).
        self.pending_save_after_create.with(|s| s.clear());
        self.pending_resave_after_save.with(|s| s.clear());
        self.pending_blob_deletes.with(|m| m.clear());
        // Preserve `pending_offline_*` / `pending_folder_*` / `pending_note_folder_moves`
        // across lock/auto-lock so offline work still flushes on unlock/reconnect;
        // `reset_for_logout` and `reset_for_workspace_switch` clear in-memory sets explicitly.
        self.in_flight_image_fetches.with(|s| s.clear());
        self.in_flight_conflict_reencrypts.with(|s| s.clear());
        self.auto_lock_gen.with(|g| *g = g.wrapping_add(1));
        self.auto_lock_deadline_ms.replace(0);
        self.auto_lock_worker_id.replace(0);
        self.auto_lock_worker_session.replace(None);
        self.pending_recovery_req.replace(None);
        self.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
        self.md_source_dirty_note.replace(None);
        self.md_preserved_assets_note_id.replace(None);
        self.md_preserved_images.with(|m| m.clear());
        self.md_preserved_quotes.with(|q| q.clear());
        self.single_note_unlock_busy.replace(false);
        self.single_lock_gate_note_id.replace(None);
        self.pending_focus_block_id.replace(None);
        self.block_selections.with(|m| m.clear());
        self.mobile_reorder_rects.with(|m| m.clear());
        self.search_query_gen.with(|g| *g = g.wrapping_add(1));
        batch(|| {
            self.busy.set(false);
            self.notes.set(Vec::new());
            self.folders.set(Vec::new());
            self.expanded_folder_ids.set(HashSet::new());
            self.active_note_id.set(None);
            self.scope_filter.set(NotebookScopeFilter::All);
            self.search_query.set(String::new());
            self.search_fts_hits.set(None);
            self.tag_filter.set(None);
            self.quick_todo_draft.set(String::new());
            self.pending_recovery_code.set(None);
            self.security_recovery_copied.set(false);
            self.security_confirm_regen_open.set(false);
            self.security_confirm_uncopied_close_open.set(false);
            self.security_pending_lock_after_uncopied.set(false);
            self.mobile_detail_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            self.mobile_folders_open.set(false);
            self.mobile_active_folder_id.set(None);
            self.mobile_editing.set(false);
            self.mobile_reordering.set(false);
            self.dragging_note_id.set(None);
            self.drag_hover_folder.set(None);
            self.folder_picker_popover_open.set(false);
            self.folder_editor_name.set(String::new());
            self.folder_editor_parent.set(None);
            self.folder_editor_color.set(NotebookFolderColor::Tide);
            self.folder_editor_error.set(None);
            self.panel_preview_note.set(None);
            self.panel_editing.set(false);
            self.mobile_selection.set(None);
            self.block_drop_target.set(None);
            self.mobile_drag.set(None);
            self.drag_hover.set(false);
            self.change_pw_expanded.set(false);
            self.share_selected_scope.set("private".to_string());
            self.share_selected_channel_id.set(None);
            self.share_send_card.set(true);
            self.channel_member_keys.set(Vec::new());
            self.channel_member_keys_loading.set(false);
            self.tag_draft_input.set(String::new());
            self.tag_editor_note_id.set(None);
            self.md_source_draft.set(String::new());
            self.active_block_id.set(None);
            self.focus_block_req.set(None);
            self.editor_mode.set(NotebookEditorMode::RichBlocks);
            self.sync_status.set(NotebookSyncStatus::Synced);
            self.bump_structure();
            self.close_popovers();
            self.clear_inputs();
            self.vault_stage.set(next_stage);
        });
    }

    /// Clears all workspace-scoped notes, folders, FTS5 index, filters, and
    /// panel preview state while keeping the user's unlocked `VaultSecrets`
    /// intact (vault is user-scoped across workspaces).
    pub fn reset_for_workspace_switch(self) {
        self.raw_encrypted_notes.replace(Vec::new());
        self.raw_encrypted_folders.replace(Vec::new());
        self.hydrated_workspace.replace(None);
        self.hydrate_gen.with(|g| *g = g.wrapping_add(1));
        self.last_sync_seq.replace(0);
        self.save_debounce_gen.with(|m| m.clear());
        self.in_flight_creates.with(|s| s.clear());
        self.in_flight_shares.with(|s| s.clear());
        self.in_flight_deletes.with(|s| s.clear());
        self.in_flight_trash_ops.with(|s| s.clear());
        self.in_flight_folder_ops.with(|m| m.clear());
        self.in_flight_folder_deletes.with(|m| m.clear());
        self.in_flight_note_folder_moves.with(|m| m.clear());
        self.note_folder_move_gen.with(|m| m.clear());
        self.pending_note_folder_move_prev.with(|m| m.clear());
        self.unlock_gen.with(|g| *g = g.wrapping_add(1));
        self.single_note_unlock_gen.with(|g| *g = g.wrapping_add(1));
        self.decrypt_gen.with(|g| *g = g.wrapping_add(1));
        // NOTE: Do NOT bump `vault_op_gen` on workspace switch: the vault is
        // user-scoped across workspaces, so bumping it here would silently
        // cancel in-flight user-level vault HTTP ops (setup/recovery/unlock/
        // change-password/regenerate-recovery). Workspace-scoped single-note
        // unlock uses `unlock_gen` + `active_workspace_id` instead (W3-F3).
        // NOTE: `in_flight_saves` (token-guarded) and `lock_flushed_while_saving`
        // are intentionally preserved across lock/workspace-switch so in-flight
        // PATCHes remain mutually excluded on quick unlock or ws A->B->A (W2b-F1/F2).
        self.pending_save_after_create.with(|s| s.clear());
        self.pending_resave_after_save.with(|s| s.clear());
        self.pending_blob_deletes.with(|m| m.clear());
        self.pending_offline_creates.with(|s| s.clear());
        self.pending_offline_saves.with(|s| s.clear());
        self.pending_offline_deletes.with(|s| s.clear());
        self.pending_note_trash_ops.with(|m| m.clear());
        self.pending_folder_creates.with(|s| s.clear());
        self.pending_folder_updates.with(|s| s.clear());
        self.pending_folder_deletes.with(|s| s.clear());
        self.pending_note_folder_moves.with(|m| m.clear());
        self.in_flight_image_fetches.with(|s| s.clear());
        self.in_flight_conflict_reencrypts.with(|s| s.clear());
        self.evict_all_notebook_markdown_cache();
        self.decrypted_image_uris.clear();
        self.full_image_uris.clear();
        self.md_source_debounce_gen.with(|g| *g = g.wrapping_add(1));
        self.md_source_dirty_note.replace(None);
        self.md_preserved_assets_note_id.replace(None);
        self.md_preserved_images.with(|m| m.clear());
        self.md_preserved_quotes.with(|q| q.clear());
        self.pending_focus_block_id.replace(None);
        self.block_selections.with(|m| m.clear());
        self.mobile_reorder_rects.with(|m| m.clear());
        self.search_query_gen.with(|g| *g = g.wrapping_add(1));
        self.clear_search_index_async();
        let in_recovery_optional =
            self.vault_stage.get_untracked() == NotebookVaultStage::RecoveryOptional;
        if !in_recovery_optional {
            self.pending_recovery_req.replace(None);
        }
        // Only clear `busy` if a workspace-scoped single-note unlock owned it;
        // preserve `busy` for in-flight user-scoped vault ops (W3-F3).
        let clear_single_note_busy = self.single_note_unlock_busy.replace(false);
        self.single_lock_gate_note_id.replace(None);
        batch(|| {
            if clear_single_note_busy {
                self.busy.set(false);
            }
            self.notes.set(Vec::new());
            self.folders.set(Vec::new());
            self.expanded_folder_ids.set(HashSet::new());
            self.active_note_id.set(None);
            self.panel_preview_note.set(None);
            self.panel_editing.set(false);
            self.mobile_detail_open.set(false);
            self.desktop_dir_drawer_open.set(false);
            self.mobile_folders_open.set(false);
            self.mobile_active_folder_id.set(None);
            self.mobile_editing.set(false);
            self.mobile_reordering.set(false);
            self.dragging_note_id.set(None);
            self.drag_hover_folder.set(None);
            self.folder_picker_popover_open.set(false);
            self.folder_editor_name.set(String::new());
            self.folder_editor_parent.set(None);
            self.folder_editor_color.set(NotebookFolderColor::Tide);
            self.folder_editor_error.set(None);
            self.mobile_selection.set(None);
            self.block_drop_target.set(None);
            self.mobile_drag.set(None);
            self.drag_hover.set(false);
            self.share_selected_scope.set("private".to_string());
            self.share_selected_channel_id.set(None);
            self.change_pw_expanded.set(false);
            if !in_recovery_optional {
                self.pending_recovery_code.set(None);
                self.security_recovery_copied.set(false);
                self.security_confirm_regen_open.set(false);
                self.security_confirm_uncopied_close_open.set(false);
                self.security_pending_lock_after_uncopied.set(false);
            }
            self.search_query.set(String::new());
            self.search_fts_hits.set(None);
            self.tag_filter.set(None);
            self.quick_todo_draft.set(String::new());
            self.md_source_draft.set(String::new());
            self.active_block_id.set(None);
            self.focus_block_req.set(None);
            self.channel_member_keys.set(Vec::new());
            self.channel_member_keys_loading.set(false);
            self.sync_status.set(NotebookSyncStatus::Synced);
            if matches!(
                self.scope_filter.get_untracked(),
                NotebookScopeFilter::Folder(_) | NotebookScopeFilter::Channel(_)
            ) {
                self.scope_filter.set(NotebookScopeFilter::All);
            }
            self.clear_inputs();
            self.close_popovers();
            self.bump_structure();
        });
    }

    pub fn reset_for_logout(self) {
        self.raw_encrypted_notes.replace(Vec::new());
        self.raw_encrypted_folders.replace(Vec::new());
        self.hydrated_workspace.replace(None);
        self.hydrate_gen.with(|g| *g = g.wrapping_add(1));
        self.last_sync_seq.replace(0);
        self.pending_offline_creates.with(|s| s.clear());
        self.pending_offline_saves.with(|s| s.clear());
        self.pending_offline_deletes.with(|s| s.clear());
        self.pending_note_trash_ops.with(|m| m.clear());
        self.pending_folder_creates.with(|s| s.clear());
        self.pending_folder_updates.with(|s| s.clear());
        self.pending_folder_deletes.with(|s| s.clear());
        self.pending_note_folder_moves.with(|m| m.clear());
        self.pending_note_folder_move_prev.with(|m| m.clear());
        self.in_flight_saves.with(|m| m.clear());
        self.lock_flushed_while_saving.with(|m| m.clear());
        self.vault_op_gen.with(|g| *g = g.wrapping_add(1));
        self.vault_dto.set(None);
        self.has_recovery_code.set(false);
        self.key_fingerprint.set(String::new());
        self.active_note_id.set(None);
        self.failed_attempts.set(0);
        self.pending_vault_reset.set(false);
        self.focus_mode.set(false);
        self.scope_filter.set(NotebookScopeFilter::All);
        self.wipe_decrypted_memory(NotebookVaultStage::Loading);
        oarchat_nshm::clear_all_ram_notebook_keys();
    }

    pub fn filtered_note_ids(self) -> Arc<Vec<Uuid>> {
        self.filtered_ids_memo.get()
    }

    /// Filters notes according to active scope, tag, and off-thread FTS5 search.
    pub fn filtered_notes(self) -> Vec<DecryptedNotebookNote> {
        let ids = self.filtered_ids_memo.get();
        self.notes.with(|all| {
            let mut by_id: HashMap<Uuid, &DecryptedNotebookNote> =
                HashMap::with_capacity(all.len());
            for n in all {
                by_id.insert(n.id, n);
            }
            ids.iter()
                .filter_map(|id| by_id.get(id).copied().cloned())
                .collect()
        })
    }

    /// O(1) 240Hz-safe resolution of the note ID visible in the desktop editor.
    /// Reads the shared `Memo<Option<Uuid>>` without executing FTS5 or cloning notes.
    pub fn visible_active_note_id(self) -> Option<Uuid> {
        self.visible_active_note_id_memo.get()
    }

    /// Synchronizes `active_note_id` with the current filtered note list
    /// (clearing it to `None` when the selected scope/tag/search has 0 notes).
    pub fn sync_active_note_to_filtered(self) {
        let ids = self.filtered_ids_memo.get_untracked();
        let cur = self.active_note_id.get_untracked();
        let resolved = if let Some(cid) = cur
            && ids.contains(&cid)
        {
            Some(cid)
        } else {
            ids.first().copied()
        };
        if cur != resolved {
            batch(|| {
                self.active_note_id.set(resolved);
                self.single_lock_pw_input.set(String::new());
                self.single_lock_error.set(None);
                self.block_drop_target.set(None);
            });
            self.sync_md_source_draft_for_active();
        }
    }

    pub fn index_decrypted_note_async(self, note: &DecryptedNotebookNote) {
        let idx = self.search_index.with(|i| i.clone());
        let expected_epoch = idx.current_epoch();
        let op_seq = idx.next_op_seq();
        let note_id = note.id;
        let skip = note.is_trashed() || note.is_locked_hidden();
        let payload = (!skip).then(|| note.payload.clone());
        let folder_name = (!skip)
            .then(|| {
                note.folder_id
                    .and_then(|fid| self.find_folder_untracked(fid))
                    .map(|f| f.payload.name)
            })
            .flatten();
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let updated = nsh_core::prelude::blocking(move || {
                if let Some(p) = payload {
                    idx.upsert_with_folder_sequenced(
                        expected_epoch,
                        op_seq,
                        note_id,
                        &p,
                        folder_name.as_deref(),
                    )
                } else {
                    idx.remove_sequenced(expected_epoch, op_seq, note_id)
                }
            })
            .await
            .unwrap_or(false);
            #[cfg(target_arch = "wasm32")]
            let updated = {
                nsh_core::prelude::next_frame().await;
                if let Some(p) = payload {
                    idx.upsert_with_folder_sequenced(
                        expected_epoch,
                        op_seq,
                        note_id,
                        &p,
                        folder_name.as_deref(),
                    )
                } else {
                    idx.remove_sequenced(expected_epoch, op_seq, note_id)
                }
            };
            if !updated {
                return;
            }
            self.search_index_rev
                .set(self.search_index_rev.get_untracked().wrapping_add(1));
            let active_q = self.search_query.get_untracked();
            if !active_q.trim().is_empty() {
                self.set_search_query(active_q);
            }
        });
    }

    pub fn remove_note_from_index_async(self, note_id: Uuid) {
        let idx = self.search_index.with(|i| i.clone());
        let expected_epoch = idx.current_epoch();
        let op_seq = idx.next_op_seq();
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let removed = nsh_core::prelude::blocking(move || {
                idx.remove_sequenced(expected_epoch, op_seq, note_id)
            })
            .await
            .unwrap_or(false);
            #[cfg(target_arch = "wasm32")]
            let removed = {
                nsh_core::prelude::next_frame().await;
                idx.remove_sequenced(expected_epoch, op_seq, note_id)
            };
            if !removed {
                return;
            }
            self.search_index_rev
                .set(self.search_index_rev.get_untracked().wrapping_add(1));
            let active_q = self.search_query.get_untracked();
            if !active_q.trim().is_empty() {
                self.set_search_query(active_q);
            }
        });
    }

    pub fn index_decrypted_note(self, note: &DecryptedNotebookNote) {
        self.index_decrypted_note_async(note);
    }

    pub fn reindex_all(self) {
        let items: Vec<(Uuid, NotePlaintextPayload, Option<String>)> = {
            let fnames: HashMap<Uuid, String> = self
                .folders
                .with_untracked(|fs| fs.iter().map(|f| (f.id, f.payload.name.clone())).collect());
            self.notes.with_untracked(|notes| {
                notes
                    .iter()
                    .filter(|n| !n.is_trashed() && !n.is_locked_hidden())
                    .map(|n| {
                        let fname = n.folder_id.and_then(|fid| fnames.get(&fid).cloned());
                        (n.id, n.payload.clone(), fname)
                    })
                    .collect()
            })
        };
        let idx = self.search_index.with(|i| i.clone());
        let expected_epoch = idx.bump_epoch();
        let rebuild_seq = idx.next_op_seq();
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            let updated = nsh_core::prelude::blocking(move || {
                idx.replace_all_checked_sequenced(expected_epoch, rebuild_seq, &items)
            })
            .await
            .unwrap_or(false);
            #[cfg(target_arch = "wasm32")]
            let updated = {
                nsh_core::prelude::next_frame().await;
                if !idx.begin_replace_checked_sequenced(expected_epoch, rebuild_seq) {
                    false
                } else {
                    let perf = web_sys::window().and_then(|w| w.performance());
                    let mut slice_start = perf.as_ref().map_or(0.0, |p| p.now());
                    let mut ok = true;
                    for (note_id, payload, folder_name) in &items {
                        if !idx.append_index_entry_checked_sequenced(
                            expected_epoch,
                            rebuild_seq,
                            *note_id,
                            payload,
                            folder_name.as_deref(),
                        ) {
                            ok = false;
                            break;
                        }
                        if perf.as_ref().is_some_and(|p| p.now() - slice_start >= 3.5) {
                            nsh_core::prelude::next_frame().await;
                            if idx.current_epoch() != expected_epoch {
                                ok = false;
                                break;
                            }
                            slice_start = perf.as_ref().map_or(0.0, |p| p.now());
                        }
                    }
                    ok && idx.finish_replace_checked(expected_epoch)
                }
            };
            if !updated {
                return;
            }
            self.search_index_rev
                .set(self.search_index_rev.get_untracked().wrapping_add(1));
            let active_q = self.search_query.get_untracked();
            if !active_q.trim().is_empty() {
                self.set_search_query(active_q);
            }
        });
    }
}

#[allow(clippy::too_many_arguments)]
pub fn new_image_item_placeholder(
    blob_id: Uuid,
    thumb_blob_id: Option<Uuid>,
    nonce_b64: String,
    thumb_nonce_b64: Option<String>,
    dek_b64: String,
    caption: String,
    width: u32,
    height: u32,
    size_bytes: u64,
    local_preview_b64: Option<String>,
) -> NoteImageItem {
    NoteImageItem {
        id: format!("im_{}", Uuid::new_v4().simple()),
        blob_id,
        thumb_blob_id,
        nonce_b64,
        thumb_nonce_b64,
        dek_b64,
        caption,
        width,
        height,
        size_bytes,
        mime: "image/png".to_string(),
        local_preview_b64,
        owner_note_id: None,
    }
}
