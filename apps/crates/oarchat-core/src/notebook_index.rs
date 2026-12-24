use crate::notebook_model::NotePlaintextPayload;
use std::sync::atomic::{AtomicU64, Ordering};
use uuid::Uuid;

const WIPED_BIT: u64 = 1;

#[inline]
fn pack_state(epoch: u64, wiped: bool) -> u64 {
    (epoch << 1) | u64::from(wiped)
}

#[inline]
fn unpack_gen(state: u64) -> u64 {
    state >> 1
}

#[inline]
fn is_wiped_state(state: u64) -> bool {
    (state & WIPED_BIT) != 0
}

#[cfg(not(target_arch = "wasm32"))]
struct NativeIndexInner {
    conn: rusqlite::Connection,
    cleared_through_gen: u64,
}

#[cfg(target_arch = "wasm32")]
struct WasmIndexInner {
    entries: std::collections::HashMap<Uuid, String>,
    cleared_through_gen: u64,
}

/// Local 0ms full-text search index over unlocked notebook entries.
///
/// Security guarantee:
/// - On native targets, backed strictly by an in-memory SQLite `:memory:` FTS5
///   table (ZERO plaintext ever touches disk; dropped immediately on vault lock).
/// - On `wasm32`, backed by an in-memory normalized token store with identical API.
/// - Single atomic `(generation << 1) | wiped_bit` state word + locked
///   `cleared_through_gen` eliminates epoch/wiped TOCTOU races and same-epoch
///   clear/upsert collisions across UI lock/workspace-switch and background tasks.
pub struct NotebookSearchIndex {
    #[cfg(not(target_arch = "wasm32"))]
    inner: std::sync::Mutex<NativeIndexInner>,
    #[cfg(target_arch = "wasm32")]
    inner: std::sync::RwLock<WasmIndexInner>,
    state: AtomicU64,
}

impl Default for NotebookSearchIndex {
    fn default() -> Self {
        Self::new()
    }
}

impl NotebookSearchIndex {
    pub fn new() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let conn = rusqlite::Connection::open_in_memory().expect("open :memory: fts5 index");
            let _ = conn.execute_batch(
                "PRAGMA secure_delete = ON; CREATE VIRTUAL TABLE notes_fts USING fts5(note_id UNINDEXED, title, tags, body);",
            );
            Self {
                inner: std::sync::Mutex::new(NativeIndexInner {
                    conn,
                    cleared_through_gen: 1,
                }),
                state: AtomicU64::new(pack_state(1, false)),
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            Self {
                inner: std::sync::RwLock::new(WasmIndexInner {
                    entries: std::collections::HashMap::new(),
                    cleared_through_gen: 1,
                }),
                state: AtomicU64::new(pack_state(1, false)),
            }
        }
    }

    pub fn current_epoch(&self) -> u64 {
        unpack_gen(self.state.load(Ordering::Acquire))
    }

    pub fn bump_epoch(&self) -> u64 {
        let prev = self.state.fetch_add(1 << 1, Ordering::SeqCst);
        unpack_gen(prev).wrapping_add(1)
    }

    /// Instant O(1) lock-free invalidation safe on the UI thread: atomically
    /// advances the generation epoch and sets the `wiped` bit in a single word
    /// so `search()` immediately returns empty and any in-flight background
    /// indexer cannot flip `wiped` back to `false`.
    pub fn invalidate_for_clear(&self) -> u64 {
        loop {
            let cur = self.state.load(Ordering::Acquire);
            let next_gen = unpack_gen(cur).wrapping_add(1);
            let next = pack_state(next_gen, true);
            if self
                .state
                .compare_exchange_weak(cur, next, Ordering::SeqCst, Ordering::Acquire)
                .is_ok()
            {
                return next_gen;
            }
        }
    }

    /// Atomically clears the `wiped` bit ONLY if `state` is still on
    /// `expected_epoch`. Returns `true` if `expected_epoch` is still current.
    fn try_mark_ready_for_epoch(&self, expected_epoch: u64) -> bool {
        let ready = pack_state(expected_epoch, false);
        let wiped = pack_state(expected_epoch, true);
        match self
            .state
            .compare_exchange(wiped, ready, Ordering::SeqCst, Ordering::Acquire)
        {
            Ok(_) => true,
            Err(actual) => actual == ready,
        }
    }

    /// Performs the blocking SQLite `DELETE + VACUUM` off the UI thread ONLY
    /// if no newer epoch has superseded `expected_epoch` and storage has not
    /// already been cleared for `expected_epoch` by an earlier same-epoch write.
    pub fn clear_storage_for_epoch(&self, expected_epoch: u64) {
        if self.current_epoch() != expected_epoch {
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(mut guard) = self.inner.lock() {
                if self.current_epoch() != expected_epoch
                    || guard.cleared_through_gen >= expected_epoch
                {
                    return;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
                guard.cleared_through_gen = expected_epoch;
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                if self.current_epoch() != expected_epoch
                    || guard.cleared_through_gen >= expected_epoch
                {
                    return;
                }
                guard.entries.clear();
                guard.cleared_through_gen = expected_epoch;
            }
        }
    }

    pub fn upsert(&self, note_id: Uuid, payload: &NotePlaintextPayload) {
        self.upsert_with_folder(note_id, payload, None);
    }

    pub fn upsert_with_folder(
        &self,
        note_id: Uuid,
        payload: &NotePlaintextPayload,
        folder_name: Option<&str>,
    ) {
        let ep = self.current_epoch();
        let _ = self.upsert_with_folder_checked(ep, note_id, payload, folder_name);
    }

    /// Epoch-guarded upsert: returns `false` without leaking plaintext if the
    /// vault was locked or switched since `expected_epoch` was captured.
    /// If `expected_epoch` was invalidated and its deferred clear has not yet
    /// run, clears stale pre-epoch rows first and advances `cleared_through_gen`
    /// so a delayed `clear_storage_for_epoch(expected_epoch)` will not wipe
    /// this newly indexed note.
    pub fn upsert_with_folder_checked(
        &self,
        expected_epoch: u64,
        note_id: Uuid,
        payload: &NotePlaintextPayload,
        folder_name: Option<&str>,
    ) -> bool {
        if self.current_epoch() != expected_epoch {
            return false;
        }
        let title_idx = index_text(&payload.title);
        let tags_joined = match folder_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(fname) if payload.tags.is_empty() => fname.to_string(),
            Some(fname) => format!("{} {fname}", payload.tags.join(" ")),
            None => payload.tags.join(" "),
        };
        let tags_idx = index_text(&tags_joined);
        let body_idx = index_text(&payload.searchable_body());

        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(mut guard) = self.inner.lock() {
                let cur = self.state.load(Ordering::Acquire);
                if unpack_gen(cur) != expected_epoch {
                    return false;
                }
                if is_wiped_state(cur) && guard.cleared_through_gen < expected_epoch {
                    let _ = guard.conn.execute_batch("DELETE FROM notes_fts;");
                    guard.cleared_through_gen = expected_epoch;
                }
                let id_str = note_id.to_string();
                let _ = guard
                    .conn
                    .execute("DELETE FROM notes_fts WHERE note_id = ?1", [&id_str]);
                let _ = guard.conn.execute(
                    "INSERT INTO notes_fts(note_id, title, tags, body) VALUES(?1, ?2, ?3, ?4)",
                    rusqlite::params![id_str, title_idx, tags_idx, body_idx],
                );
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
            }
            false
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                let cur = self.state.load(Ordering::Acquire);
                if unpack_gen(cur) != expected_epoch {
                    return false;
                }
                if is_wiped_state(cur) && guard.cleared_through_gen < expected_epoch {
                    guard.entries.clear();
                    guard.cleared_through_gen = expected_epoch;
                }
                guard.entries.insert(
                    note_id,
                    format!("{title_idx}\n{tags_idx}\n{body_idx}").to_lowercase(),
                );
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                guard.entries.clear();
            }
            false
        }
    }

    /// Epoch-guarded full rebuild (clears previous rows and indexes `items`).
    /// Aborts immediately if a concurrent lock/switch advances the epoch.
    pub fn replace_all_checked(
        &self,
        expected_epoch: u64,
        items: &[(Uuid, NotePlaintextPayload, Option<String>)],
    ) -> bool {
        if self.current_epoch() != expected_epoch {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(mut guard) = self.inner.lock() {
                if self.current_epoch() != expected_epoch {
                    return false;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts;");
                guard.cleared_through_gen = guard.cleared_through_gen.max(expected_epoch);
                for (note_id, payload, folder_name) in items {
                    if self.current_epoch() != expected_epoch {
                        let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
                        return false;
                    }
                    let title_idx = index_text(&payload.title);
                    let tags_joined =
                        match folder_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            Some(fname) if payload.tags.is_empty() => fname.to_string(),
                            Some(fname) => format!("{} {fname}", payload.tags.join(" ")),
                            None => payload.tags.join(" "),
                        };
                    let tags_idx = index_text(&tags_joined);
                    let body_idx = index_text(&payload.searchable_body());
                    let id_str = note_id.to_string();
                    let _ = guard.conn.execute(
                        "INSERT INTO notes_fts(note_id, title, tags, body) VALUES(?1, ?2, ?3, ?4)",
                        rusqlite::params![id_str, title_idx, tags_idx, body_idx],
                    );
                }
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
            }
            false
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                if self.current_epoch() != expected_epoch {
                    return false;
                }
                guard.entries.clear();
                guard.cleared_through_gen = guard.cleared_through_gen.max(expected_epoch);
                for (note_id, payload, folder_name) in items {
                    if self.current_epoch() != expected_epoch {
                        guard.entries.clear();
                        return false;
                    }
                    let title_idx = index_text(&payload.title);
                    let tags_joined =
                        match folder_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                            Some(fname) if payload.tags.is_empty() => fname.to_string(),
                            Some(fname) => format!("{} {fname}", payload.tags.join(" ")),
                            None => payload.tags.join(" "),
                        };
                    let tags_idx = index_text(&tags_joined);
                    let body_idx = index_text(&payload.searchable_body());
                    guard.entries.insert(
                        *note_id,
                        format!("{title_idx}\n{tags_idx}\n{body_idx}").to_lowercase(),
                    );
                }
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                guard.entries.clear();
            }
            false
        }
    }

    /// Starts an epoch-checked incremental index rebuild (used on WebAssembly so
    /// full-text indexing yields cooperatively within the 4ms frame budget).
    pub fn begin_replace_checked(&self, expected_epoch: u64) -> bool {
        if self.current_epoch() != expected_epoch {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(mut guard) = self.inner.lock() {
                if self.current_epoch() != expected_epoch {
                    return false;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts;");
                guard.cleared_through_gen = guard.cleared_through_gen.max(expected_epoch);
                return self.current_epoch() == expected_epoch;
            }
            false
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                if self.current_epoch() != expected_epoch {
                    return false;
                }
                guard.entries.clear();
                guard.cleared_through_gen = guard.cleared_through_gen.max(expected_epoch);
                return self.current_epoch() == expected_epoch;
            }
            false
        }
    }

    /// Appends one note into an in-progress epoch-checked index rebuild.
    /// Automatically wipes partial state and returns `false` if the epoch moved.
    pub fn append_index_entry_checked(
        &self,
        expected_epoch: u64,
        note_id: Uuid,
        payload: &NotePlaintextPayload,
        folder_name: Option<&str>,
    ) -> bool {
        if self.current_epoch() != expected_epoch {
            return false;
        }
        let title_idx = index_text(&payload.title);
        let tags_joined = match folder_name.map(str::trim).filter(|s| !s.is_empty()) {
            Some(fname) if payload.tags.is_empty() => fname.to_string(),
            Some(fname) => format!("{} {fname}", payload.tags.join(" ")),
            None => payload.tags.join(" "),
        };
        let tags_idx = index_text(&tags_joined);
        let body_idx = index_text(&payload.searchable_body());
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(guard) = self.inner.lock() {
                if self.current_epoch() != expected_epoch {
                    let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
                    return false;
                }
                let id_str = note_id.to_string();
                let _ = guard.conn.execute(
                    "INSERT INTO notes_fts(note_id, title, tags, body) VALUES(?1, ?2, ?3, ?4)",
                    rusqlite::params![id_str, title_idx, tags_idx, body_idx],
                );
                if self.current_epoch() == expected_epoch {
                    return true;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
            }
            false
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                if self.current_epoch() != expected_epoch {
                    guard.entries.clear();
                    return false;
                }
                guard.entries.insert(
                    note_id,
                    format!("{title_idx}\n{tags_idx}\n{body_idx}").to_lowercase(),
                );
                if self.current_epoch() == expected_epoch {
                    return true;
                }
                guard.entries.clear();
            }
            false
        }
    }

    /// Finalizes an epoch-checked incremental index rebuild, marking the index
    /// ready if `expected_epoch` is still current.
    pub fn finish_replace_checked(&self, expected_epoch: u64) -> bool {
        if self.current_epoch() != expected_epoch {
            return false;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(guard) = self.inner.lock() {
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                let _ = guard.conn.execute_batch("DELETE FROM notes_fts; VACUUM;");
            }
            false
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                if self.try_mark_ready_for_epoch(expected_epoch) {
                    return true;
                }
                guard.entries.clear();
            }
            false
        }
    }

    pub fn remove(&self, note_id: Uuid) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            if let Ok(guard) = self.inner.lock() {
                let _ = guard.conn.execute(
                    "DELETE FROM notes_fts WHERE note_id = ?1",
                    [note_id.to_string()],
                );
            }
        }
        #[cfg(target_arch = "wasm32")]
        {
            if let Ok(mut guard) = self.inner.write() {
                guard.entries.remove(&note_id);
            }
        }
    }

    /// Immediately wipes all decrypted plaintext tokens from RAM (called on
    /// manual lock, auto-lock timeout, or account logout).
    pub fn clear(&self) {
        let ep = self.invalidate_for_clear();
        self.clear_storage_for_epoch(ep);
    }

    /// Returns matching note UUIDs ordered by relevance (BM25 on native FTS5).
    pub fn search(&self, query: &str, limit: usize) -> Vec<Uuid> {
        if is_wiped_state(self.state.load(Ordering::Acquire)) {
            return Vec::new();
        }
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let fts_q = build_fts_query(trimmed);
            if fts_q.is_empty() {
                return Vec::new();
            }
            let Ok(guard) = self.inner.lock() else {
                return Vec::new();
            };
            if is_wiped_state(self.state.load(Ordering::Acquire)) {
                return Vec::new();
            }
            // `notes_fts` has 4 columns: (note_id UNINDEXED, title, tags, body).
            // FTS5 bm25() weights bind by column index including UNINDEXED columns.
            let Ok(mut stmt) = guard.conn.prepare_cached(
                "SELECT note_id FROM notes_fts WHERE notes_fts MATCH ?1 ORDER BY bm25(notes_fts, 0.0, 4.0, 2.0, 1.0) LIMIT ?2",
            ) else {
                return Vec::new();
            };
            let rows = stmt
                .query_map(rusqlite::params![fts_q, limit as i64], |r| {
                    r.get::<_, String>(0)
                })
                .ok();
            let mut out = Vec::new();
            if let Some(iter) = rows {
                for id_str in iter.flatten() {
                    if let Ok(id) = Uuid::parse_str(&id_str) {
                        out.push(id);
                    }
                }
            }
            out
        }
        #[cfg(target_arch = "wasm32")]
        {
            let needle = index_text(trimmed).to_lowercase();
            let tokens: Vec<&str> = needle.split_whitespace().collect();
            if tokens.is_empty() {
                return Vec::new();
            }
            let Ok(guard) = self.inner.read() else {
                return Vec::new();
            };
            if is_wiped_state(self.state.load(Ordering::Acquire)) {
                return Vec::new();
            }
            guard
                .entries
                .iter()
                .filter(|(_, hay)| tokens.iter().all(|t| hay.contains(t)))
                .take(limit)
                .map(|(id, _)| *id)
                .collect()
        }
    }
}

fn is_cjk(c: char) -> bool {
    ('\u{4E00}'..='\u{9FFF}').contains(&c)
        || ('\u{3400}'..='\u{4DBF}').contains(&c)
        || ('\u{3040}'..='\u{30FF}').contains(&c)
        || ('\u{AC00}'..='\u{D7AF}').contains(&c)
}

/// Inserts spaces around CJK characters and splits on punctuation (`-`, `_`,
/// `#`, etc.) identically for indexing and querying so SQLite FTS5 unicode61
/// and WASM search match hyphenated/tagged tokens like `XChaCha20-Poly1305`
/// and `#design-system` consistently.
fn index_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 16);
    for ch in s.chars() {
        if is_cjk(ch) {
            out.push(' ');
            out.push(ch);
            out.push(' ');
        } else if ch.is_alphanumeric() {
            out.push(ch);
        } else {
            out.push(' ');
        }
    }
    out
}

#[cfg(not(target_arch = "wasm32"))]
fn build_fts_query(raw: &str) -> String {
    let expanded = index_text(raw);
    let mut terms = Vec::new();
    for tok in expanded.split_whitespace().take(64) {
        let clean: String = tok
            .chars()
            .filter(|c| c.is_alphanumeric() || is_cjk(*c))
            .collect();
        if !clean.is_empty() {
            terms.push(format!("\"{clean}\"*"));
        }
    }
    terms.join(" AND ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notebook_model::NoteBlock;

    #[test]
    fn in_memory_fts5_searches_cjk_and_english_and_wipes_on_lock() {
        let idx = NotebookSearchIndex::new();
        let id1 = Uuid::new_v4();
        let id2 = Uuid::new_v4();

        idx.upsert(
            id1,
            &NotePlaintextPayload {
                title: "Quiet Precision v5.0 体验走查纪要与端到端加密长句检索校验".into(),
                tags: vec!["#design-system".into(), "#设计规范".into()],
                blocks: vec![NoteBlock::Paragraph {
                    id: "p1".into(),
                    text: "笔记本支持端到端加密图片与 240Hz 流畅度 snake_case_token".into(),
                }],
            },
        );
        idx.upsert(
            id2,
            &NotePlaintextPayload {
                title: "生产环境密钥轮换预案".into(),
                tags: vec!["#安全".into()],
                blocks: vec![NoteBlock::Paragraph {
                    id: "p2".into(),
                    text: "XChaCha20-Poly1305 & Argon2id".into(),
                }],
            },
        );

        assert_eq!(idx.search("走查纪要", 10), vec![id1]);
        assert_eq!(idx.search("240Hz", 10), vec![id1]);
        assert_eq!(idx.search("Argon2id", 10), vec![id2]);
        // Hyphenated, tagged, underscored, and >12 CJK char queries MUST match!
        assert_eq!(idx.search("XChaCha20-Poly1305", 10), vec![id2]);
        assert_eq!(idx.search("#design-system", 10), vec![id1]);
        assert_eq!(idx.search("snake_case_token", 10), vec![id1]);
        assert_eq!(
            idx.search("体验走查纪要与端到端加密长句检索校验", 10),
            vec![id1]
        );

        idx.clear();
        assert!(idx.search("走查纪要", 10).is_empty());
        assert!(idx.search("Argon2id", 10).is_empty());
        assert!(idx.search("XChaCha20-Poly1305", 10).is_empty());

        // #9: Incremental epoch-checked index rebuild (used for <= 3.5ms Web slices)
        let ep = idx.bump_epoch();
        assert!(idx.begin_replace_checked(ep));
        let p = NotePlaintextPayload {
            title: "分片索引测试".into(),
            tags: vec!["#web".into()],
            blocks: vec![NoteBlock::Paragraph {
                id: "p3".into(),
                text: "Cooperative slicing".into(),
            }],
        };
        assert!(idx.append_index_entry_checked(ep, id1, &p, Some("研发")));
        assert!(idx.finish_replace_checked(ep));
        assert_eq!(idx.search("分片索引", 10), vec![id1]);
        assert_eq!(idx.search("研发", 10), vec![id1]);

        // Epoch bump mid-rebuild must cancel and wipe cleanly.
        let ep2 = idx.bump_epoch();
        assert!(idx.begin_replace_checked(ep2));
        idx.clear(); // bumps epoch + wipes
        assert!(!idx.append_index_entry_checked(ep2, id2, &p, None));
        assert!(!idx.finish_replace_checked(ep2));
        assert!(idx.search("分片索引", 10).is_empty());

        // Punctuation-only queries must never match all notes.
        idx.upsert(id1, &p);
        assert!(idx.search("#", 10).is_empty());
        assert!(idx.search("---", 10).is_empty());
        assert!(idx.search("...", 10).is_empty());

        // Same-epoch upsert arriving before deferred clear_storage_for_epoch
        // must clear stale rows first and survive the delayed clear call.
        let ws_ep = idx.invalidate_for_clear();
        let new_ws_id = Uuid::new_v4();
        let new_ws_note = NotePlaintextPayload {
            title: "WorkspaceBetaUniqueTitle".into(),
            tags: Vec::new(),
            blocks: vec![NoteBlock::Paragraph {
                id: "p_beta".into(),
                text: "Beta content".into(),
            }],
        };
        assert!(idx.upsert_with_folder_checked(ws_ep, new_ws_id, &new_ws_note, None));
        // Old workspace note was cleared before inserting new workspace note:
        assert!(idx.search("分片索引", 10).is_empty());
        // Delayed clear for the same epoch must NOT wipe the new workspace note:
        idx.clear_storage_for_epoch(ws_ep);
        assert_eq!(idx.search("WorkspaceBetaUniqueTitle", 10), vec![new_ws_id]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn fts5_bm25_ranks_title_above_tags_above_body() {
        let idx = NotebookSearchIndex::new();
        let body_id = Uuid::new_v4();
        let tags_id = Uuid::new_v4();
        let title_id = Uuid::new_v4();

        idx.upsert(
            body_id,
            &NotePlaintextPayload {
                title: "Ordinary heading alpha".into(),
                tags: vec!["#misc".into()],
                blocks: vec![NoteBlock::Paragraph {
                    id: "b1".into(),
                    text: "Contains ZephyrToken inside paragraph body".into(),
                }],
            },
        );
        idx.upsert(
            tags_id,
            &NotePlaintextPayload {
                title: "Ordinary heading beta".into(),
                tags: vec!["#ZephyrToken".into()],
                blocks: vec![NoteBlock::Paragraph {
                    id: "b2".into(),
                    text: "Regular body text without keyword".into(),
                }],
            },
        );
        idx.upsert(
            title_id,
            &NotePlaintextPayload {
                title: "ZephyrToken roadmap".into(),
                tags: vec!["#misc".into()],
                blocks: vec![NoteBlock::Paragraph {
                    id: "b3".into(),
                    text: "Regular body text without keyword".into(),
                }],
            },
        );

        let ranked = idx.search("ZephyrToken", 10);
        assert_eq!(
            ranked,
            vec![title_id, tags_id, body_id],
            "BM25 weights (0.0, 4.0, 2.0, 1.0) must rank title > tags > body"
        );
    }
}
