use crate::traits::{CoreError, CoreResult, LocalDraftRecord, LocalStore, OutboxEntry};
use oarchat_protocol::{
    ChannelDto, IssueDto, MessageDto, NotebookFolderDto, NotebookNoteDto, NotebookVaultDto,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use uuid::Uuid;

const MAX_DELETED_TOMBSTONES: usize = 2048;

#[derive(Default)]
struct State {
    channels: HashMap<Uuid, ChannelDto>,
    channel_order: HashMap<Uuid, usize>,
    next_channel_order: usize,
    messages: HashMap<Uuid, MessageDto>,
    deleted_message_tombstones: HashSet<Uuid>,
    deleted_message_order: VecDeque<Uuid>,
    outbox: HashMap<Uuid, OutboxEntry>,
    drafts: HashMap<Uuid, LocalDraftRecord>,
    prefs: HashMap<String, String>,
    notebook_vaults: HashMap<Uuid, NotebookVaultDto>,
    notebook_notes: HashMap<Uuid, NotebookNoteDto>,
    notebook_folders: HashMap<Uuid, NotebookFolderDto>,
    issues: HashMap<Uuid, IssueDto>,
}

impl State {
    fn record_tombstone(&mut self, id: Uuid) {
        if self.deleted_message_tombstones.insert(id) {
            self.deleted_message_order.push_back(id);
            while self.deleted_message_order.len() > MAX_DELETED_TOMBSTONES {
                if let Some(oldest) = self.deleted_message_order.pop_front() {
                    self.deleted_message_tombstones.remove(&oldest);
                }
            }
        }
    }
}

#[derive(Default)]
pub struct MemoryLocalStore {
    state: RwLock<State>,
}

impl MemoryLocalStore {
    fn r(&self) -> CoreResult<RwLockReadGuard<'_, State>> {
        self.state
            .read()
            .map_err(|_| CoreError::Storage("lock".into()))
    }
    fn w(&self) -> CoreResult<RwLockWriteGuard<'_, State>> {
        self.state
            .write()
            .map_err(|_| CoreError::Storage("lock".into()))
    }
}

macro_rules! mem_methods {
    ($(fn $n:ident(&$s:ident $(, $a:ident : $t:ty)*) -> $r:ty => $b:expr;)*) => { $(fn $n(&$s $(, $a : $t)*) -> $r { $b })* };
}

impl LocalStore for MemoryLocalStore {
    mem_methods! {
        fn upsert_channels(&self, chs: &[ChannelDto]) -> CoreResult<()> => {
            let mut s = self.w()?;
            if chs.len() == 1 {
                let c = &chs[0];
                if !s.channel_order.contains_key(&c.id) {
                    let ord = s.next_channel_order;
                    s.next_channel_order = ord.saturating_add(1);
                    s.channel_order.insert(c.id, ord);
                }
                s.channels.insert(c.id, c.clone());
            } else {
                for (idx, c) in chs.iter().enumerate() {
                    s.channel_order.insert(c.id, idx);
                    s.next_channel_order = s.next_channel_order.max(idx.saturating_add(1));
                    s.channels.insert(c.id, c.clone());
                }
            }
            Ok(())
        };
        fn upsert_messages(&self, ms: &[MessageDto]) -> CoreResult<()> => {
            let mut s = self.w()?;
            for m in ms {
                if s.deleted_message_tombstones.contains(&m.id)
                    || m.parent_id.is_some_and(|p| s.deleted_message_tombstones.contains(&p))
                {
                    continue;
                }
                s.messages.insert(m.id, m.clone());
            }
            Ok(())
        };
        fn delete_message(&self, message_id: Uuid) -> CoreResult<()> => {
            let mut s = self.w()?;
            let mut children: Vec<(i64, Uuid)> = s
                .messages
                .values()
                .filter(|m| m.parent_id == Some(message_id))
                .map(|m| (m.seq, m.id))
                .collect();
            children.sort_unstable();
            s.messages.remove(&message_id);
            s.record_tombstone(message_id);
            for (_, id) in children {
                s.messages.remove(&id);
                s.record_tombstone(id);
            }
            Ok(())
        };
        fn list_deleted_message_ids(&self) -> CoreResult<Vec<Uuid>> => {
            Ok(self.r()?.deleted_message_order.iter().copied().collect())
        };
        fn is_message_deleted(&self, message_id: Uuid) -> CoreResult<bool> => {
            Ok(self.r()?.deleted_message_tombstones.contains(&message_id))
        };
        fn has_any_user_data(&self) -> CoreResult<bool> => {
            let s = self.r()?;
            let user_mig_prefix = format!("{}.", crate::LEGACY_MIGRATION_PREF_KEY);
            Ok(!s.messages.is_empty()
                || !s.drafts.is_empty()
                || !s.outbox.is_empty()
                || !s.channels.is_empty()
                || !s.notebook_vaults.is_empty()
                || !s.notebook_notes.is_empty()
                || !s.notebook_folders.is_empty()
                || s.prefs.iter().any(|(k, v)| {
                    k != crate::LEGACY_MIGRATION_PREF_KEY
                        && !k.starts_with(&user_mig_prefix)
                        && k != crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY
                        && !v.is_empty()
                }))
        };
        fn enqueue_outbox(&self, e: &OutboxEntry) -> CoreResult<()> => { self.w()?.outbox.insert(e.client_msg_id, e.clone()); Ok(()) };
        fn remove_outbox(&self, id: Uuid) -> CoreResult<()> => { self.w()?.outbox.remove(&id); Ok(()) };
        fn save_draft(&self, d: &LocalDraftRecord) -> CoreResult<()> => { self.w()?.drafts.insert(d.channel_id, d.clone()); Ok(()) };
        fn load_draft(&self, id: Uuid) -> CoreResult<Option<LocalDraftRecord>> => Ok(self.r()?.drafts.get(&id).cloned());
        fn delete_draft(&self, id: Uuid) -> CoreResult<()> => { self.w()?.drafts.remove(&id); Ok(()) };
        fn set_preference(&self, k: &str, v: &str) -> CoreResult<()> => { self.w()?.prefs.insert(k.into(), v.into()); Ok(()) };
        fn get_preference(&self, k: &str) -> CoreResult<Option<String>> => Ok(self.r()?.prefs.get(k).cloned());
        fn save_notebook_vault(&self, uid: Uuid, v: &NotebookVaultDto) -> CoreResult<()> => {
            let mut s = self.w()?;
            // Security (S4-2): Never overwrite cached vault with a lower vault_version for the same key_fingerprint.
            if let Some(prev) = s.notebook_vaults.get(&uid)
                && prev.key_fingerprint == v.key_fingerprint
                && v.vault_version < prev.vault_version
            {
                return Ok(());
            }
            s.notebook_vaults.insert(uid, v.clone());
            Ok(())
        };
        fn load_notebook_vault(&self, uid: Uuid) -> CoreResult<Option<NotebookVaultDto>> => Ok(self.r()?.notebook_vaults.get(&uid).cloned());
        fn upsert_notebook_notes(&self, notes: &[NotebookNoteDto]) -> CoreResult<()> => {
            let mut s = self.w()?;
            for n in notes { s.notebook_notes.insert(n.id, n.clone()); }
            Ok(())
        };
        fn list_notebook_notes(&self, ws: Uuid) -> CoreResult<Vec<NotebookNoteDto>> => {
            let mut out: Vec<_> = self.r()?.notebook_notes.values().filter(|n| n.workspace_id == ws).cloned().collect();
            out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
            Ok(out)
        };
        fn delete_notebook_note(&self, id: Uuid) -> CoreResult<()> => { self.w()?.notebook_notes.remove(&id); Ok(()) };
        fn upsert_notebook_folders(&self, folders: &[NotebookFolderDto]) -> CoreResult<()> => {
            let mut s = self.w()?;
            for f in folders { s.notebook_folders.insert(f.id, f.clone()); }
            Ok(())
        };
        fn list_notebook_folders(&self, ws: Uuid) -> CoreResult<Vec<NotebookFolderDto>> => {
            let mut out: Vec<_> = self.r()?.notebook_folders.values().filter(|f| f.workspace_id == ws).cloned().collect();
            out.sort_by_key(|a| (a.sort_order, a.created_at));
            Ok(out)
        };
        fn delete_notebook_folder(&self, id: Uuid) -> CoreResult<()> => { self.w()?.notebook_folders.remove(&id); Ok(()) };
        fn purge_workspace_notebook_cache(&self, ws: Uuid) -> CoreResult<()> => {
            let mut s = self.w()?;
            s.notebook_notes.retain(|_, n| n.workspace_id != ws);
            s.notebook_folders.retain(|_, f| f.workspace_id != ws);
            Ok(())
        };
        fn clear_notebook_cache(&self) -> CoreResult<()> => {
            let mut s = self.w()?;
            s.notebook_vaults.clear();
            s.notebook_notes.clear();
            s.notebook_folders.clear();
            Ok(())
        };
        fn upsert_issues_cache(&self, issues: &[IssueDto]) -> CoreResult<()> => {
            let mut s = self.w()?;
            for iss in issues { s.issues.insert(iss.id, iss.clone()); }
            Ok(())
        };
        fn list_cached_issues(&self, ws: Uuid) -> CoreResult<Vec<IssueDto>> => {
            let mut out: Vec<_> = self.r()?.issues.values().filter(|i| i.workspace_id == ws).cloned().collect();
            out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
            Ok(out)
        };
        fn search_cached_issues(&self, ws: Uuid, query: &str, limit: usize) -> CoreResult<Vec<IssueDto>> => {
            let lc = query.trim().to_ascii_lowercase();
            let mut out: Vec<_> = self.r()?.issues.values()
                .filter(|i| i.workspace_id == ws && (lc.is_empty()
                    || i.key.to_ascii_lowercase().contains(&lc)
                    || i.title.to_ascii_lowercase().contains(&lc)
                    || i.description.to_ascii_lowercase().contains(&lc)
                    || i.labels.iter().any(|l| l.to_ascii_lowercase().contains(&lc))))
                .cloned()
                .collect();
            out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
            out.truncate(limit);
            Ok(out)
        };
        fn delete_cached_issue(&self, id: Uuid) -> CoreResult<()> => { self.w()?.issues.remove(&id); Ok(()) };
        fn clear_issues_cache(&self) -> CoreResult<()> => { self.w()?.issues.clear(); Ok(()) };
        fn list_outbox(&self) -> CoreResult<Vec<OutboxEntry>> => { let mut v: Vec<_> = self.r()?.outbox.values().cloned().collect(); v.sort_by_key(|o| o.created_at); Ok(v) };
    }

    fn purge_channel(&self, ch: Uuid) -> CoreResult<()> {
        let mut s = self.w()?;
        s.channels.remove(&ch);
        s.channel_order.remove(&ch);
        s.messages.retain(|_, m| m.channel_id != ch);
        s.outbox.retain(|_, e| e.channel_id != ch);
        s.drafts.remove(&ch);
        Ok(())
    }

    fn remove_channel_listing(&self, ch: Uuid) -> CoreResult<()> {
        let mut s = self.w()?;
        s.channels.remove(&ch);
        s.channel_order.remove(&ch);
        Ok(())
    }

    fn clear_channel_messages_up_to(&self, ch: Uuid, max_seq: i64) -> CoreResult<()> {
        let mut s = self.w()?;
        s.messages
            .retain(|_, m| m.channel_id != ch || m.seq > max_seq);
        Ok(())
    }

    fn sync_workspace_channels(&self, ws: Uuid, chs: &[ChannelDto]) -> CoreResult<Vec<Uuid>> {
        let mut s = self.w()?;
        let keep_ids: std::collections::HashSet<Uuid> = chs
            .iter()
            .filter(|c| c.workspace_id == ws)
            .map(|c| c.id)
            .collect();
        let removed: Vec<Uuid> = s
            .channels
            .values()
            .filter(|c| c.workspace_id == ws && !keep_ids.contains(&c.id))
            .map(|c| c.id)
            .collect();
        if !removed.is_empty() {
            let removed_set: std::collections::HashSet<Uuid> = removed.iter().copied().collect();
            for id in &removed {
                s.channels.remove(id);
                s.channel_order.remove(id);
                s.drafts.remove(id);
            }
            s.messages
                .retain(|_, m| !removed_set.contains(&m.channel_id));
            s.outbox.retain(|_, e| !removed_set.contains(&e.channel_id));
        }
        for (idx, c) in chs.iter().filter(|c| c.workspace_id == ws).enumerate() {
            s.channel_order.insert(c.id, idx);
            s.next_channel_order = s.next_channel_order.max(idx.saturating_add(1));
            s.channels.insert(c.id, c.clone());
        }
        Ok(removed)
    }

    fn list_channels(&self, ws: Uuid) -> CoreResult<Vec<ChannelDto>> {
        let s = self.r()?;
        let mut out: Vec<_> = s
            .channels
            .values()
            .filter(|c| c.workspace_id == ws)
            .cloned()
            .collect();
        out.sort_by(|a, b| {
            let oa = s.channel_order.get(&a.id).copied().unwrap_or(usize::MAX);
            let ob = s.channel_order.get(&b.id).copied().unwrap_or(usize::MAX);
            oa.cmp(&ob).then_with(|| a.name.cmp(&b.name))
        });
        Ok(out)
    }

    fn list_channel_messages(&self, ch: Uuid, lim: usize) -> CoreResult<Vec<MessageDto>> {
        let mut out: Vec<_> = self
            .r()?
            .messages
            .values()
            .filter(|m| m.channel_id == ch && m.parent_id.is_none())
            .cloned()
            .collect();
        out.sort_by_key(|m| m.seq);
        if out.len() > lim {
            out = out.split_off(out.len() - lim);
        }
        Ok(out)
    }

    fn list_all_channel_messages(&self, ch: Uuid) -> CoreResult<Vec<MessageDto>> {
        let mut out: Vec<_> = self
            .r()?
            .messages
            .values()
            .filter(|m| m.channel_id == ch)
            .cloned()
            .collect();
        out.sort_by_key(|m| m.seq);
        Ok(out)
    }

    fn list_thread_replies(&self, parent_id: Uuid, lim: usize) -> CoreResult<Vec<MessageDto>> {
        let mut out: Vec<_> = self
            .r()?
            .messages
            .values()
            .filter(|m| m.parent_id == Some(parent_id))
            .cloned()
            .collect();
        out.sort_by_key(|m| m.seq);
        if out.len() > lim {
            out = out.split_off(out.len() - lim);
        }
        Ok(out)
    }

    fn search_local_messages(
        &self,
        workspace_id: Option<Uuid>,
        q: &str,
        lim: usize,
    ) -> CoreResult<Vec<MessageDto>> {
        let q = q.trim().to_lowercase();
        if q.is_empty() || lim == 0 {
            return Ok(Vec::new());
        }
        let s = self.r()?;
        let hit = |m: &&MessageDto| {
            if let Some(ws) = workspace_id
                && !s
                    .channels
                    .get(&m.channel_id)
                    .is_some_and(|c| c.workspace_id == ws)
            {
                return false;
            }
            m.body
                .get("search_text")
                .and_then(|v| v.as_str())
                .or_else(|| m.body.get("text").and_then(|v| v.as_str()))
                .is_some_and(|t| t.to_lowercase().contains(&q))
        };
        let mut out: Vec<_> = s.messages.values().filter(hit).cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse((a.created_at, a.seq)));
        out.truncate(lim);
        Ok(out)
    }

    fn clear_message_cache(&self) -> CoreResult<()> {
        self.w()?.messages.clear();
        Ok(())
    }

    fn clear_all(&self) -> CoreResult<()> {
        let mut st = self.w()?;
        let user_mig_prefix = format!("{}.", crate::LEGACY_MIGRATION_PREF_KEY);
        let preserved_migs: Vec<(String, String)> = st
            .prefs
            .iter()
            .filter(|(k, _)| {
                k.as_str() == crate::LEGACY_MIGRATION_PREF_KEY || k.starts_with(&user_mig_prefix)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        *st = State::default();
        for (k, v) in preserved_migs {
            st.prefs.insert(k, v);
        }
        Ok(())
    }

    fn reset_for_owner(
        &self,
        owner_pref_key: &str,
        owner_value: &str,
        adopted_pref_key: &str,
    ) -> CoreResult<()> {
        let mut st = self.w()?;
        let user_mig_prefix = format!("{}.", crate::LEGACY_MIGRATION_PREF_KEY);
        let preserved_migs: Vec<(String, String)> = st
            .prefs
            .iter()
            .filter(|(k, _)| {
                k.as_str() == crate::LEGACY_MIGRATION_PREF_KEY || k.starts_with(&user_mig_prefix)
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        *st = State::default();
        for (k, v) in preserved_migs {
            st.prefs.insert(k, v);
        }
        st.prefs.insert(adopted_pref_key.into(), "1".into());
        st.prefs.insert(owner_pref_key.into(), owner_value.into());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, Utc};

    fn mk_msg(
        ch: Uuid,
        parent: Option<Uuid>,
        seq: i64,
        created_at: chrono::DateTime<Utc>,
        body: serde_json::Value,
    ) -> MessageDto {
        MessageDto {
            id: Uuid::new_v4(),
            channel_id: ch,
            parent_id: parent,
            sender_id: Uuid::new_v4(),
            sender_name: "Alice".into(),
            webhook: false,
            seq,
            body,
            client_msg_id: Uuid::new_v4(),
            created_at,
            edited_at: None,
            reactions: Vec::new(),
            mentions: Vec::new(),
            reply_count: 0,
            rank: None,
            pinned: false,
            saved: false,
        }
    }

    #[test]
    fn memory_store_searches_search_text_and_orders_created_at_desc_seq_desc() {
        let store = MemoryLocalStore::default();
        let (ch_old, ch_new) = (Uuid::new_v4(), Uuid::new_v4());
        let t0 = Utc::now() - Duration::hours(2);
        let t1 = Utc::now();

        let m_search_text = mk_msg(
            ch_old,
            None,
            500,
            t0,
            serde_json::json!({"text": "raw_hidden", "search_text": "Alpha Indexed Keyword"}),
        );
        let m_fallback_null = mk_msg(
            ch_new,
            None,
            1,
            t1,
            serde_json::json!({"text": "alpha fallback text", "search_text": null}),
        );
        let m_tie_high = mk_msg(
            ch_new,
            None,
            9,
            t1,
            serde_json::json!({"text": "alpha higher seq same ts"}),
        );
        store
            .upsert_messages(&[
                m_search_text.clone(),
                m_fallback_null.clone(),
                m_tie_high.clone(),
            ])
            .unwrap();

        assert!(
            store
                .search_local_messages(None, "alpha", 0)
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .search_local_messages(None, "raw_hidden", 10)
                .unwrap()
                .is_empty(),
            "when search_text is present, search should index search_text (matching sqlite)"
        );
        let hits = store.search_local_messages(None, "ALPHA", 10).unwrap();
        let ids: Vec<Uuid> = hits.into_iter().map(|m| m.id).collect();
        assert_eq!(
            ids,
            vec![m_tie_high.id, m_fallback_null.id, m_search_text.id]
        );
    }

    #[test]
    fn memory_store_tombstones_are_deterministic_ordered_and_bounded_to_2048() {
        let store = MemoryLocalStore::default();
        let ch = Uuid::new_v4();
        let now = Utc::now();

        // Deleting a parent with replies records parent then replies in deterministic (seq, id) order.
        let parent = mk_msg(ch, None, 1, now, serde_json::json!({"text": "p"}));
        let r2 = mk_msg(
            ch,
            Some(parent.id),
            3,
            now,
            serde_json::json!({"text": "r2"}),
        );
        let r1 = mk_msg(
            ch,
            Some(parent.id),
            2,
            now,
            serde_json::json!({"text": "r1"}),
        );
        store
            .upsert_messages(&[parent.clone(), r2.clone(), r1.clone()])
            .unwrap();
        store.delete_message(parent.id).unwrap();
        // Re-deleting an already tombstoned ID preserves its position without duplication.
        store.delete_message(parent.id).unwrap();
        assert_eq!(
            store.list_deleted_message_ids().unwrap(),
            vec![parent.id, r1.id, r2.id]
        );
        assert!(store.is_message_deleted(parent.id).unwrap());
        assert!(store.is_message_deleted(r1.id).unwrap());

        // clear_message_cache preserves tombstones.
        store.clear_message_cache().unwrap();
        assert_eq!(store.list_deleted_message_ids().unwrap().len(), 3);

        // Bounding to 2048 evicts oldest entries first while preserving oldest -> newest order.
        let mut extra = Vec::with_capacity(2100);
        for _ in 0..2100 {
            let id = Uuid::new_v4();
            extra.push(id);
            store.delete_message(id).unwrap();
        }
        let listed = store.list_deleted_message_ids().unwrap();
        assert_eq!(listed.len(), MAX_DELETED_TOMBSTONES);
        assert!(!store.is_message_deleted(parent.id).unwrap());
        assert!(!store.is_message_deleted(extra[0]).unwrap());
        assert!(!store.is_message_deleted(extra[51]).unwrap());
        assert!(store.is_message_deleted(extra[52]).unwrap());
        assert_eq!(listed, extra[52..].to_vec());

        // clear_all resets tombstones.
        store.clear_all().unwrap();
        assert!(store.list_deleted_message_ids().unwrap().is_empty());
    }

    #[test]
    fn memory_store_has_any_user_data_counts_non_migration_preferences() {
        let store = MemoryLocalStore::default();
        assert!(!store.has_any_user_data().unwrap());
        store
            .set_preference(crate::LEGACY_MIGRATION_PREF_KEY, "1")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());
        // Internal keychain unsynced marker (both "1" and cleared "") is not user data.
        store
            .set_preference(crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY, "1")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());
        store
            .set_preference(crate::KEYCHAIN_UNSYNCED_REFRESH_PREF_KEY, "")
            .unwrap();
        assert!(!store.has_any_user_data().unwrap());
        // Empty-value preference is not user data.
        store.set_preference("oarchat.empty_pref", "").unwrap();
        assert!(!store.has_any_user_data().unwrap());
        store
            .set_preference("oarchat.link_previews.v1", "{}")
            .unwrap();
        assert!(store.has_any_user_data().unwrap());
        store.clear_all().unwrap();
        assert!(!store.has_any_user_data().unwrap());
    }

    #[test]
    fn s4_7_memory_store_search_local_messages_filters_by_workspace_id() {
        let store = MemoryLocalStore::default();
        let (ws_a, ws_b) = (Uuid::new_v4(), Uuid::new_v4());
        let (ch_a, ch_b) = (Uuid::new_v4(), Uuid::new_v4());
        let mk_ch = |ws: Uuid, id: Uuid| ChannelDto {
            id,
            workspace_id: ws,
            name: "general".into(),
            topic: String::new(),
            kind: "public".into(),
            created_by: None,
            can_manage: true,
            is_default: false,
            last_seq: 1,
            last_read_seq: 0,
            unread_count: 0,
            unread_mention_count: 0,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        };
        store
            .upsert_channels(&[mk_ch(ws_a, ch_a), mk_ch(ws_b, ch_b)])
            .unwrap();
        let now = Utc::now();
        let m_a = mk_msg(
            ch_a,
            None,
            1,
            now,
            serde_json::json!({"text": "ws_scope_hit"}),
        );
        let m_b = mk_msg(
            ch_b,
            None,
            2,
            now,
            serde_json::json!({"text": "ws_scope_hit"}),
        );
        store.upsert_messages(&[m_a.clone(), m_b.clone()]).unwrap();

        let hits_a = store
            .search_local_messages(Some(ws_a), "ws_scope_hit", 10)
            .unwrap();
        assert_eq!(hits_a.len(), 1);
        assert_eq!(hits_a[0].id, m_a.id);

        let hits_b = store
            .search_local_messages(Some(ws_b), "ws_scope_hit", 10)
            .unwrap();
        assert_eq!(hits_b.len(), 1);
        assert_eq!(hits_b[0].id, m_b.id);
    }
}
