use crate::endpoint_router::EndpointRouter;
use crate::notify::NotificationPolicy;
use crate::traits::{CoreResult, LocalStore, OutboxEntry};
use chrono::Utc;
use oarchat_protocol::{ChannelDto, MessageDto, UserDto, WorkspaceDto, WsServerEvent};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SessionPersistenceMode {
    OsSecureStorage,
    WebSameOriginCookie,
    MemoryOnlyFailClosed,
}

#[derive(Debug, Clone, Default)]
pub struct EngineSnapshot {
    pub current_user: Option<UserDto>,
    pub workspaces: Vec<WorkspaceDto>,
    pub active_workspace_id: Option<Uuid>,
    pub channels: Vec<ChannelDto>,
    pub active_channel_id: Option<Uuid>,
    pub active_messages: Vec<MessageDto>,
    pub outbox_count: usize,
    pub total_unread: i64,
    pub total_mentions: i64,
}

pub struct AppEngine<S: LocalStore> {
    store: S,
    pub router: EndpointRouter,
    pub notify_policy: NotificationPolicy,
    pub persistence_mode: SessionPersistenceMode,
    snapshot: EngineSnapshot,
    channel_watermarks: HashMap<Uuid, i64>,
}

macro_rules! eng_fns {
    ($($vis:vis fn $n:ident($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => { $($vis fn $n($($a)*) $(-> $r)? { $b })* };
}

impl<S: LocalStore> AppEngine<S> {
    eng_fns! {
        pub fn new(store: S, router: EndpointRouter, persistence_mode: SessionPersistenceMode) -> Self => Self {
            store, router, notify_policy: NotificationPolicy::default(), persistence_mode, snapshot: EngineSnapshot::default(), channel_watermarks: HashMap::new(),
        };
        pub fn snapshot(&self) -> &EngineSnapshot => &self.snapshot;
        pub fn store(&self) -> &S => &self.store;
        pub fn select_channel(&mut self, ch: Uuid) -> CoreResult<()> => {
            self.snapshot.active_channel_id = Some(ch);
            self.snapshot.active_messages = self.store.list_channel_messages(ch, 100)?;
            Ok(())
        };
        pub fn hydrate_channels(&mut self, ws: Uuid, channels: Vec<ChannelDto>) -> CoreResult<()> => {
            self.snapshot.active_workspace_id = Some(ws);
            let removed = self.store.sync_workspace_channels(ws, &channels)?;
            for cid in removed {
                self.channel_watermarks.remove(&cid);
                if self.snapshot.active_channel_id == Some(cid) {
                    self.snapshot.active_channel_id = None;
                    self.snapshot.active_messages.clear();
                }
            }
            for ch in &channels { let w = self.channel_watermarks.entry(ch.id).or_insert(ch.last_seq); *w = (*w).max(ch.last_seq); }
            self.snapshot.channels = channels;
            self.snapshot.outbox_count = self.store.count_outbox()?;
            self.recompute_badges();
            Ok(())
        };
        pub fn enqueue_offline_message(&mut self, channel_id: Uuid, parent_id: Option<Uuid>, text: String) -> CoreResult<OutboxEntry> => {
            let e = OutboxEntry { client_msg_id: Uuid::new_v4(), user_id: None, channel_id, parent_id, text, attachments: Vec::new(), mention_user_ids: Vec::new(), reply_to_message_id: None, created_at: Utc::now(), attempts: 0 };
            self.store.enqueue_outbox(&e)?;
            self.snapshot.outbox_count = self.store.count_outbox()?;
            Ok(e)
        };
        fn bump_seq(&mut self, id: Uuid, seq: i64) -> CoreResult<()> => {
            let w = self.channel_watermarks.entry(id).or_insert(seq);
            *w = (*w).max(seq);
            if let Some(ch) = self.snapshot.channels.iter_mut().find(|c| c.id == id) && seq > ch.last_seq {
                ch.last_seq = seq;
                self.store.upsert_channels(std::slice::from_ref(ch))?;
            }
            Ok(())
        };
        pub fn logout_and_wipe(&mut self) -> CoreResult<()> => {
            self.store.clear_all()?;
            (self.snapshot, self.channel_watermarks) = (EngineSnapshot::default(), HashMap::new());
            Ok(())
        };
        fn recompute_badges(&mut self) => {
            let chs = &self.snapshot.channels;
            self.snapshot.total_unread = chs.iter().map(|c| c.unread_count.max(0)).sum();
            self.snapshot.total_mentions = chs.iter().map(|c| c.unread_mention_count.max(0)).sum();
        };
    }

    pub fn apply_ws_event(&mut self, event: WsServerEvent) -> CoreResult<()> {
        match event {
            WsServerEvent::MessageCreated { message, .. } => {
                let m = *message;
                let (ch, seq, root) = (m.channel_id, m.seq, m.parent_id.is_none());
                self.store.upsert_messages(std::slice::from_ref(&m))?;
                self.bump_seq(ch, seq)?;
                if self.snapshot.active_channel_id == Some(ch) && root {
                    let v = &mut self.snapshot.active_messages;
                    match v.iter().position(|x| x.id == m.id) {
                        Some(p) => v[p] = m,
                        None => v.insert(v.partition_point(|x| x.seq <= m.seq), m),
                    }
                    if v.len() > 100 {
                        v.drain(..v.len() - 100);
                    }
                }
            }
            WsServerEvent::MessageAck {
                client_msg_id: cid,
                channel_id: ch,
                seq,
                ..
            } => {
                self.store.remove_outbox(cid)?;
                self.snapshot.outbox_count = self.store.count_outbox()?;
                self.bump_seq(ch, seq)?;
            }
            WsServerEvent::ChannelRead {
                channel_id: id,
                last_read_seq: rseq,
                ..
            } => {
                if let Some(ch) = self.snapshot.channels.iter_mut().find(|c| c.id == id) {
                    ch.last_read_seq = ch.last_read_seq.max(rseq);
                    if ch.last_read_seq >= ch.last_seq {
                        (ch.unread_count, ch.unread_mention_count) = (0, 0);
                    }
                    self.store.upsert_channels(std::slice::from_ref(ch))?;
                }
                self.recompute_badges();
            }
            WsServerEvent::ChannelRevoked { channel_id: id, .. } => {
                self.store.purge_channel(id)?;
                self.channel_watermarks.remove(&id);
                self.snapshot.channels.retain(|c| c.id != id);
                if self.snapshot.active_channel_id == Some(id) {
                    self.snapshot.active_channel_id = None;
                    self.snapshot.active_messages.clear();
                }
                self.snapshot.outbox_count = self.store.count_outbox()?;
                self.recompute_badges();
            }
            WsServerEvent::SessionRevoked {
                target_user_id,
                reason,
                ..
            } => {
                if let (Some(target), Some(me)) = (target_user_id, &self.snapshot.current_user)
                    && target != me.id
                {
                    return Ok(());
                }
                if !matches!(reason.as_str(), "session_expired" | "ip_blocked") {
                    self.logout_and_wipe()?;
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::endpoint_router::EndpointRouterConfig;
    use crate::store::MemoryLocalStore;

    fn sample_channel(ws: Uuid, id: Uuid, unread: i64, mentions: i64) -> ChannelDto {
        ChannelDto {
            id,
            workspace_id: ws,
            name: "general".into(),
            topic: "Quiet Precision".into(),
            kind: "public".into(),
            created_by: None,
            can_manage: true,
            is_default: true,
            last_seq: 10,
            last_read_seq: 8,
            unread_count: unread,
            unread_mention_count: mentions,
            pinned_count: 0,
            last_message_at: None,
            last_message_preview: None,
            participants: Vec::new(),
            cleared_before_seq: 0,
            is_group_dm: false,
        }
    }

    #[test]
    fn engine_handles_offline_outbox_ack_read_and_revocation_wipe() {
        let ws = Uuid::new_v4();
        let ch = Uuid::new_v4();
        let user = Uuid::new_v4();
        let mut engine = AppEngine::new(
            MemoryLocalStore::default(),
            EndpointRouter::new(EndpointRouterConfig::default(), None),
            SessionPersistenceMode::OsSecureStorage,
        );

        engine
            .hydrate_channels(ws, vec![sample_channel(ws, ch, 2, 1)])
            .unwrap();
        assert_eq!(engine.snapshot().total_unread, 2);
        assert_eq!(engine.snapshot().total_mentions, 1);

        let queued = engine
            .enqueue_offline_message(ch, None, "hello offline".into())
            .unwrap();
        assert_eq!(engine.snapshot().outbox_count, 1);

        engine
            .apply_ws_event(WsServerEvent::MessageAck {
                client_msg_id: queued.client_msg_id,
                message_id: Uuid::new_v4(),
                channel_id: ch,
                seq: 11,
                created_at: Utc::now(),
                parent_reply_count: None,
            })
            .unwrap();
        assert_eq!(engine.snapshot().outbox_count, 0);
        assert_eq!(engine.snapshot().channels[0].last_seq, 11);
        assert_eq!(engine.store().list_channels(ws).unwrap()[0].last_seq, 11);

        engine
            .apply_ws_event(WsServerEvent::ChannelRead {
                channel_id: ch,
                user_id: user,
                last_read_seq: 11,
            })
            .unwrap();
        assert_eq!(engine.snapshot().total_unread, 0);
        assert_eq!(engine.snapshot().total_mentions, 0);

        // Transient access-token expiry and network IP blocks must NOT wipe local user data.
        for non_destructive_reason in ["session_expired", "ip_blocked"] {
            engine
                .apply_ws_event(WsServerEvent::SessionRevoked {
                    target_user_id: Some(user),
                    min_token_version: None,
                    token_hash: None,
                    session_id: Some(Uuid::new_v4()),
                    reason: non_destructive_reason.into(),
                })
                .unwrap();
            assert_eq!(
                engine.snapshot().channels.len(),
                1,
                "reason `{non_destructive_reason}` must preserve cached channels"
            );
        }

        engine
            .apply_ws_event(WsServerEvent::SessionRevoked {
                target_user_id: Some(user),
                min_token_version: None,
                token_hash: None,
                session_id: Some(Uuid::new_v4()),
                reason: "revoked".into(),
            })
            .unwrap();
        assert!(engine.snapshot().channels.is_empty());
    }
}
