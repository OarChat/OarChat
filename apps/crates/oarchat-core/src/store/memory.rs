use crate::traits::{CoreError, CoreResult, LocalDraftRecord, LocalStore, OutboxEntry};
use oarchat_protocol::{ChannelDto, MessageDto};
use std::collections::HashMap;
use std::sync::{RwLock, RwLockReadGuard, RwLockWriteGuard};
use uuid::Uuid;

#[derive(Default)]
struct State {
    channels: HashMap<Uuid, ChannelDto>,
    channel_order: HashMap<Uuid, usize>,
    next_channel_order: usize,
    messages: HashMap<Uuid, MessageDto>,
    deleted_message_tombstones: std::collections::HashSet<Uuid>,
    outbox: HashMap<Uuid, OutboxEntry>,
    drafts: HashMap<Uuid, LocalDraftRecord>,
    prefs: HashMap<String, String>,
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
            let mut removed = vec![message_id];
            for m in s.messages.values() {
                if m.parent_id == Some(message_id) {
                    removed.push(m.id);
                }
            }
            for id in removed {
                s.messages.remove(&id);
                s.deleted_message_tombstones.insert(id);
            }
            Ok(())
        };
        fn list_deleted_message_ids(&self) -> CoreResult<Vec<Uuid>> => {
            Ok(self.r()?.deleted_message_tombstones.iter().copied().collect())
        };
        fn is_message_deleted(&self, message_id: Uuid) -> CoreResult<bool> => {
            Ok(self.r()?.deleted_message_tombstones.contains(&message_id))
        };
        fn has_any_user_data(&self) -> CoreResult<bool> => {
            let s = self.r()?;
            Ok(!s.messages.is_empty() || !s.drafts.is_empty() || !s.outbox.is_empty() || !s.channels.is_empty())
        };
        fn enqueue_outbox(&self, e: &OutboxEntry) -> CoreResult<()> => { self.w()?.outbox.insert(e.client_msg_id, e.clone()); Ok(()) };
        fn remove_outbox(&self, id: Uuid) -> CoreResult<()> => { self.w()?.outbox.remove(&id); Ok(()) };
        fn save_draft(&self, d: &LocalDraftRecord) -> CoreResult<()> => { self.w()?.drafts.insert(d.channel_id, d.clone()); Ok(()) };
        fn load_draft(&self, id: Uuid) -> CoreResult<Option<LocalDraftRecord>> => Ok(self.r()?.drafts.get(&id).cloned());
        fn delete_draft(&self, id: Uuid) -> CoreResult<()> => { self.w()?.drafts.remove(&id); Ok(()) };
        fn set_preference(&self, k: &str, v: &str) -> CoreResult<()> => { self.w()?.prefs.insert(k.into(), v.into()); Ok(()) };
        fn get_preference(&self, k: &str) -> CoreResult<Option<String>> => Ok(self.r()?.prefs.get(k).cloned());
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

    fn search_local_messages(&self, q: &str, lim: usize) -> CoreResult<Vec<MessageDto>> {
        let q = q.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(Vec::new());
        }
        let s = self.r()?;
        let hit = |m: &&MessageDto| {
            m.body
                .get("text")
                .and_then(|v| v.as_str())
                .is_some_and(|t| t.to_ascii_lowercase().contains(&q))
        };
        let mut out: Vec<_> = s.messages.values().filter(hit).cloned().collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.created_at));
        out.truncate(lim);
        Ok(out)
    }

    fn clear_message_cache(&self) -> CoreResult<()> {
        self.w()?.messages.clear();
        Ok(())
    }

    fn clear_all(&self) -> CoreResult<()> {
        let mut st = self.w()?;
        let mig = st.prefs.get(crate::LEGACY_MIGRATION_PREF_KEY).cloned();
        *st = State::default();
        if let Some(v) = mig {
            st.prefs.insert(crate::LEGACY_MIGRATION_PREF_KEY.into(), v);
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
        let mig = st.prefs.get(crate::LEGACY_MIGRATION_PREF_KEY).cloned();
        *st = State::default();
        if let Some(v) = mig {
            st.prefs.insert(crate::LEGACY_MIGRATION_PREF_KEY.into(), v);
        }
        st.prefs.insert(adopted_pref_key.into(), "1".into());
        st.prefs.insert(owner_pref_key.into(), owner_value.into());
        Ok(())
    }
}
