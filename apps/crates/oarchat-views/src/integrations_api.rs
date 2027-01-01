//! Client-side live HTTP + offline/demo actions for all V1.0–V1.2 Integrations & Automation:
//! - Incoming Webhook test delivery
//! - Email-to-Channel inbox configuration & direct email reply
//! - Scheduled Messages & `/remind` recurring tasks
//! - Structured Card Action callbacks
//! - Workspace Bots & Custom Slash Commands CRUD + Slash Command dispatcher (`/status`, `/dnd`, `/me`, `/remind`, `/note`, `/<custom>`)

use crate::live_api::spawn_app;
use crate::live_api_ext::authed_request_typed;
use crate::local_cache::current_session_generation;
use crate::state::{ActiveOverlay, ChatMessageItem, ClientStore};
use chrono::{DateTime, Datelike, Duration, Local, NaiveDateTime, TimeZone, Utc, Weekday};
use oarchat_i18n::api_error_text::api_error_text;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_protocol::integrations::{
    CardActionRequest, CardActionResponse, CardResolvedStateDto, ChannelEmailInboxDto,
    CreateCustomSlashCommandRequest, CreateScheduledMessageRequest, CreateWorkspaceBotRequest,
    CreatedCustomSlashCommandDto, CreatedWorkspaceBotDto, CustomSlashCommandDto,
    InvokeSlashCommandRequest, InvokeSlashCommandResponse, ScheduledMessageDto,
    SendEmailReplyRequest, SendEmailReplyResponse, StructuredCardDto, TestWebhookResponse,
    UpdateChannelEmailInboxRequest, UpdateCustomSlashCommandRequest, UpdateScheduledMessageRequest,
    UpdateWorkspaceBotRequest, WorkspaceBotDto,
};
use oarchat_protocol::models::{MessageDto, SendMessageRequest};
use oarchat_theme::OpsToastTone;
use serde_json::{Value, json};
use uuid::Uuid;

fn show_api_err(store: ClientStore, code: &str, msg: &str) {
    let loc = store.locale.get_untracked();
    store.show_toast(
        api_error_text(loc, code, (!msg.trim().is_empty()).then_some(msg)),
        OpsToastTone::Error,
    );
}

fn active_ws(store: ClientStore) -> Uuid {
    store.active_workspace_id.get_untracked()
}

fn capture_ws_ctx(store: ClientStore) -> (u64, u64, Uuid) {
    (
        current_session_generation(),
        store.workspace_generation.with(|g| *g),
        active_ws(store),
    )
}

fn is_same_ws_ctx(store: ClientStore, sgen: u64, wgen: u64, ws_id: Uuid) -> bool {
    current_session_generation() == sgen
        && store.workspace_generation.with(|g| *g) == wgen
        && (ws_id.is_nil() || store.active_workspace_id.get_untracked() == ws_id)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EmailInboxChannelSync {
    pub(crate) load_seq: u64,
    pub(crate) mutation_seq: u64,
    pub(crate) loads_inflight: usize,
    pub(crate) mutations_inflight: usize,
}

impl EmailInboxChannelSync {
    pub(crate) fn is_busy(&self) -> bool {
        self.loads_inflight > 0 || self.mutations_inflight > 0
    }
}

pub(crate) struct EmailInboxSyncStore {
    pub(crate) alive: std::rc::Rc<()>,
    pub(crate) channels: std::collections::HashMap<(u64, Uuid), EmailInboxChannelSync>,
}

impl EmailInboxSyncStore {
    pub(crate) fn new() -> Self {
        Self {
            alive: std::rc::Rc::new(()),
            channels: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn clear_channels(&mut self) {
        self.channels.clear();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum EmailInboxOpKind {
    Load,
    Mutation,
}

pub(crate) fn sync_email_inbox_busy_for_active(store: ClientStore) {
    let wgen = store.workspace_generation.with(|g| *g);
    let cid = store.active_channel_id.get_untracked();
    let busy = store.email_inbox_sync.with(|s| {
        s.channels
            .get(&(wgen, cid))
            .is_some_and(EmailInboxChannelSync::is_busy)
    });
    if store.email_inbox_busy.get_untracked() != busy {
        store.email_inbox_busy.set(busy);
    }
}

struct EmailInboxOpGuard {
    store: ClientStore,
    store_alive: std::rc::Weak<()>,
    key: (u64, Uuid),
    kind: EmailInboxOpKind,
    finished: bool,
}

impl EmailInboxOpGuard {
    fn finish(mut self) {
        self.release();
    }

    fn release(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        // During Runtime teardown `free_all()` drops `EmailInboxSyncStore` (and its `alive` Rc)
        // before detached `spawn_app` tasks drop; bail without touching any `Stored`/`Signal`.
        let Some(_alive) = self.store_alive.upgrade() else {
            return;
        };
        let current_wgen = self.store.workspace_generation.with(|g| *g);
        self.store.email_inbox_sync.with(|s| {
            if let Some(entry) = s.channels.get_mut(&self.key) {
                match self.kind {
                    EmailInboxOpKind::Load => {
                        entry.loads_inflight = entry.loads_inflight.saturating_sub(1);
                    }
                    EmailInboxOpKind::Mutation => {
                        entry.mutations_inflight = entry.mutations_inflight.saturating_sub(1);
                    }
                }
                if !entry.is_busy() && self.key.0 != current_wgen {
                    s.channels.remove(&self.key);
                }
            }
        });
        sync_email_inbox_busy_for_active(self.store);
    }
}

impl Drop for EmailInboxOpGuard {
    fn drop(&mut self) {
        self.release();
    }
}

/// Attempts to start a `GET /email-inbox` load for `(wgen, channel_id)`.
/// Returns `None` if a load or mutation is already in flight for that exact `(wgen, channel_id)`
/// (coalescing duplicate concurrent `GET`s while never blocking unrelated channels or workspaces).
fn begin_email_inbox_load(
    store: ClientStore,
    wgen: u64,
    channel_id: Uuid,
) -> Option<(u64, u64, EmailInboxOpGuard)> {
    let key = (wgen, channel_id);
    let mut started = None;
    store.email_inbox_sync.with(|s| {
        let entry = s.channels.entry(key).or_default();
        if entry.mutations_inflight > 0 || entry.loads_inflight > 0 {
            return;
        }
        entry.load_seq = entry.load_seq.wrapping_add(1);
        entry.loads_inflight = entry.loads_inflight.saturating_add(1);
        started = Some((
            entry.load_seq,
            entry.mutation_seq,
            std::rc::Rc::downgrade(&s.alive),
        ));
    });
    sync_email_inbox_busy_for_active(store);
    started.map(|(load_seq, mut_seq_before, store_alive)| {
        (
            load_seq,
            mut_seq_before,
            EmailInboxOpGuard {
                store,
                store_alive,
                key,
                kind: EmailInboxOpKind::Load,
                finished: false,
            },
        )
    })
}

fn begin_email_inbox_mutation(
    store: ClientStore,
    wgen: u64,
    channel_id: Uuid,
) -> (u64, EmailInboxOpGuard) {
    let key = (wgen, channel_id);
    let (mut_seq, store_alive) = store.email_inbox_sync.with(|s| {
        let entry = s.channels.entry(key).or_default();
        // Advance this channel's load_seq too so any in-flight GET for this channel never overwrites us.
        entry.load_seq = entry.load_seq.wrapping_add(1);
        entry.mutation_seq = entry.mutation_seq.wrapping_add(1);
        entry.mutations_inflight = entry.mutations_inflight.saturating_add(1);
        (entry.mutation_seq, std::rc::Rc::downgrade(&s.alive))
    });
    sync_email_inbox_busy_for_active(store);
    (
        mut_seq,
        EmailInboxOpGuard {
            store,
            store_alive,
            key,
            kind: EmailInboxOpKind::Mutation,
            finished: false,
        },
    )
}

fn is_email_inbox_load_current(
    store: ClientStore,
    wgen: u64,
    channel_id: Uuid,
    load_seq: u64,
    mut_seq_before: u64,
) -> bool {
    store.email_inbox_sync.with(|s| {
        s.channels
            .get(&(wgen, channel_id))
            .is_some_and(|e| e.load_seq == load_seq && e.mutation_seq == mut_seq_before)
    })
}

fn is_email_inbox_mutation_current(
    store: ClientStore,
    wgen: u64,
    channel_id: Uuid,
    mut_seq: u64,
) -> bool {
    store.email_inbox_sync.with(|s| {
        s.channels
            .get(&(wgen, channel_id))
            .is_some_and(|e| e.mutation_seq == mut_seq)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScheduleCreateOrigin {
    General,
    MainComposerDraft,
    ScheduleComposerDialog,
}

/// Sends a test Slack-compatible status card via an existing channel webhook.
pub fn test_channel_webhook(store: ClientStore, webhook_id: Uuid) {
    if !store.is_live_connected() {
        let cid = store.active_channel_id.get_untracked();
        let name = store.channel_webhooks.with_untracked(|ws| {
            ws.iter()
                .find(|w| w.id == webhook_id)
                .map(|w| w.name.clone())
                .unwrap_or_else(|| "Webhook".to_string())
        });
        let msg_id = Uuid::new_v4();
        let now = Utc::now();
        let card = StructuredCardDto {
            template: oarchat_protocol::CARD_TEMPLATE_STATUS_ALERT.to_string(),
            tone: Some("success".to_string()),
            title: format!("Webhook · {name}"),
            subtitle: None,
            badge: Some("OK".to_string()),
            url: None,
            fields: Vec::new(),
            status_items: vec![
                oarchat_protocol::CardStatusItemDto {
                    label: "Webhook".to_string(),
                    value: name.clone(),
                    tone: "green".to_string(),
                },
                oarchat_protocol::CardStatusItemDto {
                    label: "Format".to_string(),
                    value: "Slack Incoming Webhook".to_string(),
                    tone: "green".to_string(),
                },
            ],
            kpis: Vec::new(),
            callback_url: None,
            actions: Vec::new(),
            resolved: None,
            footer: None,
        };
        store.structured_cards.update(|m| {
            m.insert(msg_id, card);
        });
        store.message_icon_emojis.update(|m| {
            m.insert(msg_id, "✅".to_string());
        });
        store.messages.update(|all| {
            let next_seq = all
                .iter()
                .filter(|m| m.channel_id == cid)
                .map(|m| m.seq)
                .max()
                .unwrap_or(0)
                + 1;
            all.push(ChatMessageItem {
                id: msg_id,
                client_key: Some(msg_id),
                seq: next_seq,
                channel_id: cid,
                parent_id: None,
                sender_id: None,
                sender_name: name,
                sender_title: None,
                sender_avatar_url: None,
                is_webhook: true,
                reply_to: None,
                body: store.tr("webhookTestSentToast"),
                created_at: now,
                date_group: oarchat_i18n::formatters::format_date_divider(
                    store.locale.get_untracked(),
                    now,
                    now,
                ),
                edited: false,
                edited_at: None,
                pinned: false,
                saved: false,
                pending_outbox: false,
                reply_count: 0,
                reactions: Vec::new(),
                attachments: Vec::new(),
            });
        });
        store.show_toast(store.tr("webhookTestSentToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    spawn_app(async move {
        match authed_request_typed::<TestWebhookResponse>(
            store,
            "POST",
            &format!("/v1/webhooks/{webhook_id}/test"),
            Some(json!({})),
        )
        .await
        {
            Ok(_) if is_same_ws_ctx(store, sgen, wgen, ws_id) => {
                store.show_toast(store.tr("webhookTestSentToast"), OpsToastTone::Success);
            }
            Err(err) if is_same_ws_ctx(store, sgen, wgen, ws_id) => {
                show_api_err(store, &err.code, &err.message);
            }
            _ => {}
        }
    });
}

// ── Email-to-Channel ─────────────────────────────────────────────────────────

pub fn load_channel_email_inbox(store: ClientStore, channel_id: Uuid) {
    if channel_id.is_nil() {
        return;
    }
    if !store.is_live_connected() {
        let dto = store
            .channel_email_inboxes
            .with_untracked(|m| m.get(&channel_id).cloned())
            .unwrap_or_else(|| ChannelEmailInboxDto {
                channel_id,
                enabled: false,
                address: format!(
                    "ch-{}@in.oarchat.mail",
                    &channel_id.simple().to_string()[..12]
                ),
                allow_outbound_reply: true,
                allowed_sender_domains: Vec::new(),
                last_received_at: None,
                created_at: Utc::now(),
            });
        if store.active_channel_id.get_untracked() == channel_id {
            store
                .email_inbox_domains_draft
                .set(dto.allowed_sender_domains.join(", "));
        }
        store.channel_email_inboxes.update(|m| {
            m.insert(channel_id, dto);
        });
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    // Never let a background GET supersede or race an in-flight PUT/POST rotation mutation
    // on this exact `(wgen, channel_id)` (e.g. ConfirmRotateEmailInbox remounting ChannelWebhooks),
    // while still allowing unrelated channels in the same workspace to load freely.
    let Some((load_seq, mut_seq_before, inflight_guard)) =
        begin_email_inbox_load(store, wgen, channel_id)
    else {
        return;
    };
    if store.active_channel_id.get_untracked() == channel_id {
        let cached_domains = store
            .channel_email_inboxes
            .with_untracked(|m| {
                m.get(&channel_id)
                    .map(|i| i.allowed_sender_domains.join(", "))
            })
            .unwrap_or_default();
        store.email_inbox_domains_draft.set(cached_domains);
    }
    spawn_app(async move {
        let guard = inflight_guard;
        let res = authed_request_typed::<ChannelEmailInboxDto>(
            store,
            "GET",
            &format!("/v1/channels/{channel_id}/email-inbox"),
            None,
        )
        .await;
        // Decrement per-(wgen, channel_id) counter & re-sync busy state BEFORE stale-seq/ctx checks.
        guard.finish();
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        if !is_email_inbox_load_current(store, wgen, channel_id, load_seq, mut_seq_before) {
            return;
        }
        match res {
            Ok(dto) => {
                if store.active_channel_id.get_untracked() == channel_id {
                    store
                        .email_inbox_domains_draft
                        .set(dto.allowed_sender_domains.join(", "));
                }
                store.channel_email_inboxes.update(|m| {
                    m.insert(channel_id, dto);
                });
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn save_channel_email_inbox(
    store: ClientStore,
    channel_id: Uuid,
    enabled: Option<bool>,
    allow_outbound_reply: Option<bool>,
    domains_csv: Option<String>,
) {
    let domains = domains_csv.map(|csv| {
        csv.split([',', ';', '\n'])
            .map(|s| s.trim().trim_start_matches('@').to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
    });
    if !store.is_live_connected() {
        store.channel_email_inboxes.update(|m| {
            let entry = m.entry(channel_id).or_insert_with(|| ChannelEmailInboxDto {
                channel_id,
                enabled: false,
                address: format!(
                    "ch-{}@in.oarchat.mail",
                    &channel_id.simple().to_string()[..12]
                ),
                allow_outbound_reply: true,
                allowed_sender_domains: Vec::new(),
                last_received_at: None,
                created_at: Utc::now(),
            });
            if let Some(e) = enabled {
                entry.enabled = e;
            }
            if let Some(r) = allow_outbound_reply {
                entry.allow_outbound_reply = r;
            }
            if let Some(ref d) = domains {
                entry.allowed_sender_domains = d.clone();
            }
        });
        if domains.is_some() {
            store.show_toast(store.tr("emailInboxSavedToast"), OpsToastTone::Success);
        }
        return;
    }
    let req = UpdateChannelEmailInboxRequest {
        enabled,
        allow_outbound_reply,
        allowed_sender_domains: domains.clone(),
    };
    let updated_domains = domains.is_some();
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    let (mut_seq, inflight_guard) = begin_email_inbox_mutation(store, wgen, channel_id);
    spawn_app(async move {
        let guard = inflight_guard;
        let res = authed_request_typed::<ChannelEmailInboxDto>(
            store,
            "PUT",
            &format!("/v1/channels/{channel_id}/email-inbox"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        guard.finish();
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        if !is_email_inbox_mutation_current(store, wgen, channel_id, mut_seq) {
            return;
        }
        match res {
            Ok(dto) => {
                if updated_domains && store.active_channel_id.get_untracked() == channel_id {
                    store
                        .email_inbox_domains_draft
                        .set(dto.allowed_sender_domains.join(", "));
                }
                store.channel_email_inboxes.update(|m| {
                    m.insert(channel_id, dto);
                });
                if updated_domains {
                    store.show_toast(store.tr("emailInboxSavedToast"), OpsToastTone::Success);
                }
            }
            Err(err) => {
                // Force reactive email-inbox switch UI to re-sync with authoritative server state.
                store.channel_email_inboxes.update(|_| {});
                show_api_err(store, &err.code, &err.message);
            }
        }
    });
}

pub fn rotate_channel_email_inbox(store: ClientStore, channel_id: Uuid) {
    if !store.is_live_connected() {
        let new_addr = format!(
            "ch-{}@in.oarchat.mail",
            &Uuid::new_v4().simple().to_string()[..12]
        );
        store.channel_email_inboxes.update(|m| {
            if let Some(entry) = m.get_mut(&channel_id) {
                entry.address = new_addr;
            }
        });
        store.show_toast(store.tr("emailInboxSavedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    let (mut_seq, inflight_guard) = begin_email_inbox_mutation(store, wgen, channel_id);
    spawn_app(async move {
        let guard = inflight_guard;
        let res = authed_request_typed::<ChannelEmailInboxDto>(
            store,
            "POST",
            &format!("/v1/channels/{channel_id}/email-inbox/rotate"),
            Some(json!({})),
        )
        .await;
        guard.finish();
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        if !is_email_inbox_mutation_current(store, wgen, channel_id, mut_seq) {
            return;
        }
        match res {
            Ok(dto) => {
                store.channel_email_inboxes.update(|m| {
                    m.insert(channel_id, dto);
                });
                store.show_toast(store.tr("emailInboxSavedToast"), OpsToastTone::Success);
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn send_email_reply(
    store: ClientStore,
    channel_id: Uuid,
    parent_message_id: Uuid,
    to_email: String,
    text: String,
) {
    let trimmed = text.trim().to_string();
    if trimmed.is_empty() || store.email_reply_busy.get_untracked() {
        return;
    }
    if !store.is_live_connected() {
        let now = Utc::now();
        let mid = Uuid::new_v4();
        let me = store.current_user_id.get_untracked();
        let me_name = store.current_user_name.get_untracked();
        store.messages.update(|all| {
            let next_seq = all
                .iter()
                .filter(|m| m.channel_id == channel_id)
                .map(|m| m.seq)
                .max()
                .unwrap_or(0)
                + 1;
            if let Some(p) = all.iter_mut().find(|m| m.id == parent_message_id) {
                p.reply_count = p.reply_count.saturating_add(1);
            }
            all.push(ChatMessageItem {
                id: mid,
                client_key: Some(mid),
                seq: next_seq,
                channel_id,
                parent_id: Some(parent_message_id),
                sender_id: me,
                sender_name: me_name,
                sender_title: None,
                sender_avatar_url: None,
                is_webhook: false,
                reply_to: None,
                body: format!("✉️ → {to_email}\n{trimmed}"),
                created_at: now,
                date_group: oarchat_i18n::formatters::format_date_divider(
                    store.locale.get_untracked(),
                    now,
                    now,
                ),
                edited: false,
                edited_at: None,
                pinned: false,
                saved: false,
                pending_outbox: false,
                reply_count: 0,
                reactions: Vec::new(),
                attachments: Vec::new(),
            });
        });
        store.email_reply_draft.set(String::new());
        store.email_reply_open_msg.set(None);
        store.show_toast(
            store.tr_args("emailCardReplySentToast", &[("email", &to_email)]),
            OpsToastTone::Success,
        );
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    store.email_reply_busy.set(true);
    let req = SendEmailReplyRequest {
        parent_message_id,
        text: trimmed,
    };
    spawn_app(async move {
        let res = authed_request_typed::<SendEmailReplyResponse>(
            store,
            "POST",
            &format!("/v1/channels/{channel_id}/email-reply"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.email_reply_busy.set(false);
        match res {
            Ok(resp) => {
                if store.email_reply_open_msg.get_untracked() == Some(parent_message_id) {
                    store.email_reply_draft.set(String::new());
                    store.email_reply_open_msg.set(None);
                }
                store.show_toast(
                    store.tr_args(
                        "emailCardReplySentToast",
                        &[("email", &resp.recipient_email)],
                    ),
                    OpsToastTone::Success,
                );
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

// ── Structured Card Actions ──────────────────────────────────────────────────

pub fn invoke_card_action(store: ClientStore, message_id: Uuid, action_id: String) {
    if store
        .card_action_inflight
        .with_untracked(|s| s.contains(&message_id))
    {
        return;
    }
    if !store.is_live_connected() {
        let actor_id = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let actor_name = store.current_user_name.get_untracked();
        store.structured_cards.update(|m| {
            if let Some(card) = m.get_mut(&message_id) {
                let lbl = card
                    .actions
                    .iter()
                    .find(|a| a.id == action_id)
                    .map(|a| a.label.clone())
                    .unwrap_or_else(|| action_id.clone());
                card.resolved = Some(CardResolvedStateDto {
                    action_id: action_id.clone(),
                    action_label: lbl,
                    actor_id,
                    actor_name: actor_name.clone(),
                    status_text: None,
                    resolved_at: Utc::now(),
                });
            }
        });
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    store.card_action_inflight.update(|s| {
        s.insert(message_id);
    });
    let req = CardActionRequest { action_id };
    spawn_app(async move {
        let res = authed_request_typed::<CardActionResponse>(
            store,
            "POST",
            &format!("/v1/messages/{message_id}/card-action"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.card_action_inflight.update(|s| {
            s.remove(&message_id);
        });
        match res {
            Ok(resp) => {
                if let Some(val) = resp.message.body.get("card")
                    && let Ok(card) = serde_json::from_value::<StructuredCardDto>(val.clone())
                {
                    store.structured_cards.update(|m| {
                        m.insert(resp.message.id, card.clone());
                        if !resp.message.client_msg_id.is_nil() {
                            m.insert(resp.message.client_msg_id, card);
                        }
                    });
                }
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

// ── Scheduled Messages & /remind ─────────────────────────────────────────────

pub fn load_scheduled_messages(store: ClientStore) {
    let ws_id = active_ws(store);
    if ws_id.is_nil() || !store.is_live_connected() {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.scheduled_messages_loading.set(true);
    spawn_app(async move {
        let res = authed_request_typed::<Vec<ScheduledMessageDto>>(
            store,
            "GET",
            &format!("/v1/workspaces/{ws_id}/scheduled-messages"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.scheduled_messages_loading.set(false);
        if let Ok(list) = res {
            store.scheduled_messages.set(list);
        }
    });
}

/// Detects the client's local IANA timezone (e.g. `America/New_York`, `Europe/Berlin`, `Asia/Shanghai`)
/// from OS metadata on Unix/macOS, falling back cleanly to the exact current `±HH:MM` UTC offset.
pub fn detect_client_timezone() -> String {
    #[cfg(not(target_arch = "wasm32"))]
    {
        if let Ok(tz) = std::env::var("TZ") {
            let trimmed = tz.trim().trim_start_matches(':');
            if !trimmed.is_empty()
                && trimmed.len() <= 64
                && !trimmed.chars().any(|c| c.is_whitespace() || c.is_control())
                && (trimmed.contains('/') || trimmed == "UTC")
            {
                return trimmed.to_string();
            }
        }
        #[cfg(unix)]
        if let Ok(target) = std::fs::read_link("/etc/localtime") {
            let s = target.to_string_lossy();
            if let Some((_, zone)) = s.rsplit_once("zoneinfo/") {
                let z = zone.trim_start_matches('/');
                if !z.is_empty() && z.len() <= 64 && !z.chars().any(char::is_whitespace) {
                    return z.to_string();
                }
            }
        }
    }
    let secs = Local::now().offset().local_minus_utc();
    let sign = if secs >= 0 { '+' } else { '-' };
    let abs = secs.unsigned_abs();
    let hh = abs / 3600;
    let mm = (abs % 3600) / 60;
    format!("{sign}{hh:02}:{mm:02}")
}

#[allow(clippy::too_many_arguments)]
pub fn create_scheduled_message(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    text: String,
    next_run_at: DateTime<Utc>,
    recurrence: String,
    ephemeral_for_self: bool,
    on_success_ephemeral: bool,
) {
    create_scheduled_message_with_origin(
        store,
        channel_id,
        parent_id,
        text,
        next_run_at,
        recurrence,
        ephemeral_for_self,
        on_success_ephemeral,
        ScheduleCreateOrigin::General,
    );
}

#[allow(clippy::too_many_arguments)]
pub fn create_scheduled_message_with_origin(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    text: String,
    next_run_at: DateTime<Utc>,
    recurrence: String,
    ephemeral_for_self: bool,
    on_success_ephemeral: bool,
    origin: ScheduleCreateOrigin,
) {
    let trimmed = text.trim().to_string();
    if channel_id.is_nil() || trimmed.is_empty() || store.schedule_draft_busy.get_untracked() {
        return;
    }
    let loc = store.locale.get_untracked();
    if next_run_at <= Utc::now() {
        store.show_toast(
            api_error_text(loc, "schedule_time_in_past", None),
            OpsToastTone::Warning,
        );
        return;
    }
    let time_label = format_local_short_datetime(loc, next_run_at);
    let me_id = store
        .current_user_id
        .get_untracked()
        .unwrap_or_else(Uuid::new_v4);
    let target_eph = ephemeral_for_self.then_some(me_id);
    if !store.is_live_connected() {
        let ch_name = store.channels.with_untracked(|cs| {
            cs.iter()
                .find(|c| c.id == channel_id)
                .map(|c| c.name.clone())
                .unwrap_or_else(|| "general".to_string())
        });
        let dto = ScheduledMessageDto {
            id: Uuid::new_v4(),
            workspace_id: active_ws(store),
            channel_id,
            channel_name: ch_name,
            parent_id,
            author_id: me_id,
            target_ephemeral_user_id: target_eph,
            text: trimmed.clone(),
            card: None,
            recurrence,
            timezone: detect_client_timezone(),
            next_run_at,
            last_run_at: None,
            status: "pending".to_string(),
            last_error: None,
            created_at: Utc::now(),
        };
        store.scheduled_messages.update(|list| {
            list.push(dto);
            list.sort_by_key(|item| item.next_run_at);
        });
        match origin {
            ScheduleCreateOrigin::MainComposerDraft => {
                if store.active_channel_id.get_untracked() == channel_id
                    && store.composer_draft.get_untracked().trim() == trimmed
                {
                    store.clear_main_composer_draft_after_submit(channel_id);
                }
            }
            ScheduleCreateOrigin::ScheduleComposerDialog => {
                store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
            }
            ScheduleCreateOrigin::General => {}
        }
        if on_success_ephemeral {
            store.push_local_ephemeral(
                channel_id,
                "/remind".to_string(),
                Some("⏰".to_string()),
                store.tr_args(
                    "slashEphemeralRemindScheduled",
                    &[("time", &time_label), ("text", &trimmed)],
                ),
                None,
            );
        } else {
            store.show_toast(
                store.tr_args("schedulesCreatedToast", &[("time", &time_label)]),
                OpsToastTone::Success,
            );
        }
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    store.schedule_draft_busy.set(true);
    let req = CreateScheduledMessageRequest {
        text: trimmed.clone(),
        parent_id,
        card: None,
        target_ephemeral_user_id: target_eph,
        recurrence,
        timezone: detect_client_timezone(),
        next_run_at,
    };
    spawn_app(async move {
        let res = authed_request_typed::<ScheduledMessageDto>(
            store,
            "POST",
            &format!("/v1/channels/{channel_id}/scheduled-messages"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.schedule_draft_busy.set(false);
        match res {
            Ok(dto) => {
                store.scheduled_messages.update(|list| {
                    list.push(dto);
                    list.sort_by_key(|item| item.next_run_at);
                });
                match origin {
                    ScheduleCreateOrigin::MainComposerDraft => {
                        if store.active_channel_id.get_untracked() == channel_id
                            && store.composer_draft.get_untracked().trim() == trimmed
                        {
                            store.clear_main_composer_draft_after_submit(channel_id);
                        }
                    }
                    ScheduleCreateOrigin::ScheduleComposerDialog => {
                        if matches!(
                            store.overlay.get_untracked(),
                            Some(ActiveOverlay::ScheduleComposer { channel_id: cid, .. })
                                if cid == channel_id
                        ) {
                            store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                        }
                    }
                    ScheduleCreateOrigin::General => {}
                }
                if on_success_ephemeral {
                    store.push_local_ephemeral(
                        channel_id,
                        "/remind".to_string(),
                        Some("⏰".to_string()),
                        store.tr_args(
                            "slashEphemeralRemindScheduled",
                            &[("time", &time_label), ("text", &trimmed)],
                        ),
                        None,
                    );
                } else {
                    store.show_toast(
                        store.tr_args("schedulesCreatedToast", &[("time", &time_label)]),
                        OpsToastTone::Success,
                    );
                }
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn toggle_pause_scheduled_message(store: ClientStore, schedule_id: Uuid, pause: bool) {
    let target_status = if pause { "paused" } else { "pending" }.to_string();
    if !store.is_live_connected() {
        store.scheduled_messages.update(|list| {
            if let Some(it) = list.iter_mut().find(|x| x.id == schedule_id) {
                it.status = target_status;
            }
        });
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    let req = UpdateScheduledMessageRequest {
        status: Some(target_status),
        ..Default::default()
    };
    spawn_app(async move {
        let res = authed_request_typed::<ScheduledMessageDto>(
            store,
            "PATCH",
            &format!("/v1/scheduled-messages/{schedule_id}"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(updated) => {
                store.scheduled_messages.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == schedule_id) {
                        *slot = updated;
                    }
                });
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn send_scheduled_message_now(store: ClientStore, schedule_id: Uuid) {
    if !store.is_live_connected() {
        let item = store
            .scheduled_messages
            .with_untracked(|list| list.iter().find(|x| x.id == schedule_id).cloned());
        if let Some(it) = item {
            if it.target_ephemeral_user_id.is_some() {
                store.push_local_ephemeral(
                    it.channel_id,
                    "Reminder".to_string(),
                    Some("⏰".to_string()),
                    it.text.clone(),
                    it.card.clone(),
                );
            } else {
                let now = Utc::now();
                let mid = Uuid::new_v4();
                store.messages.update(|all| {
                    let next_seq = all
                        .iter()
                        .filter(|m| m.channel_id == it.channel_id)
                        .map(|m| m.seq)
                        .max()
                        .unwrap_or(0)
                        + 1;
                    all.push(ChatMessageItem {
                        id: mid,
                        client_key: Some(mid),
                        seq: next_seq,
                        channel_id: it.channel_id,
                        parent_id: it.parent_id,
                        sender_id: store.current_user_id.get_untracked(),
                        sender_name: store.current_user_name.get_untracked(),
                        sender_title: None,
                        sender_avatar_url: None,
                        is_webhook: false,
                        reply_to: None,
                        body: it.text.clone(),
                        created_at: now,
                        date_group: oarchat_i18n::formatters::format_date_divider(
                            store.locale.get_untracked(),
                            now,
                            now,
                        ),
                        edited: false,
                        edited_at: None,
                        pinned: false,
                        saved: false,
                        pending_outbox: false,
                        reply_count: 0,
                        reactions: Vec::new(),
                        attachments: Vec::new(),
                    });
                });
            }
            if it.recurrence == "none" {
                store
                    .scheduled_messages
                    .update(|list| list.retain(|x| x.id != schedule_id));
            }
            store.show_toast(store.tr("schedulesSentNowToast"), OpsToastTone::Success);
        }
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<Value>(
            store,
            "POST",
            &format!("/v1/scheduled-messages/{schedule_id}/send-now"),
            Some(json!({})),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(_) => {
                store.show_toast(store.tr("schedulesSentNowToast"), OpsToastTone::Success);
                load_scheduled_messages(store);
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn delete_scheduled_message(store: ClientStore, schedule_id: Uuid) {
    if !store.is_live_connected() {
        store
            .scheduled_messages
            .update(|list| list.retain(|x| x.id != schedule_id));
        store.show_toast(store.tr("schedulesDeletedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<Value>(
            store,
            "DELETE",
            &format!("/v1/scheduled-messages/{schedule_id}"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(_) => {
                store
                    .scheduled_messages
                    .update(|list| list.retain(|x| x.id != schedule_id));
                store.show_toast(store.tr("schedulesDeletedToast"), OpsToastTone::Success);
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

// ── Workspace Bots ───────────────────────────────────────────────────────────

const RESERVED_BUILTIN_SLASH_COMMANDS: &[&str] = &[
    "meet", "status", "dnd", "me", "remind", "note", "issue", "help",
];

fn is_valid_slash_command_name(cmd: &str) -> bool {
    let len = cmd.len();
    if len == 0 || len > 32 {
        return false;
    }
    let mut chars = cmd.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '_' | '-'))
}

fn is_plausible_callback_url(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 1024 || trimmed.chars().any(char::is_control) {
        return false;
    }
    let Some((scheme, host, _port)) = crate::live_api_ext::parse_scheme_host_port(trimmed) else {
        return false;
    };
    let clean_host = host.trim_end_matches('.');
    if clean_host.is_empty() || clean_host.starts_with('.') {
        return false;
    }
    match scheme.as_str() {
        "https" => true,
        "http" => {
            clean_host == "localhost"
                || clean_host == "[::1]"
                || clean_host
                    .parse::<std::net::Ipv4Addr>()
                    .is_ok_and(|ip| ip.is_loopback())
        }
        _ => false,
    }
}

pub fn load_workspace_bots(store: ClientStore) {
    let ws_id = active_ws(store);
    if ws_id.is_nil() || !store.is_live_connected() {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.workspace_bots_loading.set(true);
    store.workspace_bots_error.set(None);
    spawn_app(async move {
        let res = authed_request_typed::<Vec<WorkspaceBotDto>>(
            store,
            "GET",
            &format!("/v1/workspaces/{ws_id}/bots"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.workspace_bots_loading.set(false);
        match res {
            Ok(list) => {
                for b in &list {
                    if let Some(fid) = b.avatar_file_id {
                        crate::live_api::resolve_avatar_media_url(store, fid);
                    }
                }
                store.workspace_bots_error.set(None);
                store.workspace_bots.set(list);
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.workspace_bots_error.set(Some(msg));
            }
        }
    });
}

pub fn create_workspace_bot(store: ClientStore) {
    if store.bot_form_busy.get_untracked()
        || store.bot_form_avatar_uploading.get_untracked()
        || store.is_one_time_secret_overlay_open_untracked()
    {
        return;
    }
    let ws_id = active_ws(store);
    let name = store.bot_form_name.get_untracked().trim().to_string();
    let name_len = name.chars().count();
    if name_len == 0 || name_len > 60 {
        store
            .bot_form_error
            .set(Some(store.tr("devErrBotNameRequired")));
        return;
    }
    store.bot_form_error.set(None);
    let avatar_file_id = store.bot_form_avatar_file_id.get_untracked();
    let emoji = if avatar_file_id.is_some() {
        None
    } else {
        let e = store.bot_form_emoji.get_untracked().trim().to_string();
        (!e.is_empty()).then_some(e)
    };
    let description = store.bot_form_desc.get_untracked().trim().to_string();
    let scopes = {
        let mut s = store.bot_form_scopes.get_untracked();
        if s.is_empty() {
            s.push(oarchat_protocol::BOT_SCOPE_MESSAGES_WRITE.to_string());
        }
        s
    };
    let channel_ids = store.bot_form_channel_ids.get_untracked();
    if !store.is_live_connected() {
        let id = Uuid::new_v4();
        let token = format!("oar_bot_live_{}", id.simple());
        let signing_secret = format!("oar_whsec_{}", Uuid::new_v4().simple());
        let dto = WorkspaceBotDto {
            id,
            workspace_id: ws_id,
            name: name.clone(),
            icon_emoji: emoji,
            avatar_file_id,
            description,
            token_prefix: token.chars().take(19).collect(),
            channel_ids,
            scopes,
            enabled: true,
            has_signing_secret: true,
            last_used_at: None,
            created_at: Utc::now(),
        };
        store.workspace_bots.update(|list| list.insert(0, dto));
        store.bot_emoji_picker_open.set(false);
        store.present_one_time_secret_overlay(ActiveOverlay::BotTokenOnce {
            name,
            token,
            signing_secret: Some(signing_secret),
        });
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.bot_form_busy.set(true);
    let req = CreateWorkspaceBotRequest {
        name,
        icon_emoji: emoji,
        avatar_file_id,
        description,
        channel_ids,
        scopes,
    };
    spawn_app(async move {
        let res = authed_request_typed::<CreatedWorkspaceBotDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/bots"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.bot_form_busy.set(false);
        match res {
            Ok(created) => {
                if let Some(fid) = created.bot.avatar_file_id {
                    crate::live_api::resolve_avatar_media_url(store, fid);
                }
                let bot_name = created.bot.name.clone();
                store
                    .workspace_bots
                    .update(|list| list.insert(0, created.bot));
                store.bot_emoji_picker_open.set(false);
                store.present_one_time_secret_overlay(ActiveOverlay::BotTokenOnce {
                    name: bot_name,
                    token: created.token,
                    signing_secret: created.signing_secret,
                });
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.bot_form_error.set(Some(msg.clone()));
                store.show_toast(msg, OpsToastTone::Error);
            }
        }
    });
}

pub fn update_workspace_bot(store: ClientStore, bot_id: Uuid) {
    if store.bot_form_busy.get_untracked() || store.bot_form_avatar_uploading.get_untracked() {
        return;
    }
    let ws_id = active_ws(store);
    let name = store.bot_form_name.get_untracked().trim().to_string();
    let name_len = name.chars().count();
    if name_len == 0 || name_len > 60 {
        store
            .bot_form_error
            .set(Some(store.tr("devErrBotNameRequired")));
        return;
    }
    store.bot_form_error.set(None);
    let avatar_file_id = store.bot_form_avatar_file_id.get_untracked();
    let emoji = if avatar_file_id.is_some() {
        String::new()
    } else {
        store.bot_form_emoji.get_untracked().trim().to_string()
    };
    let description = store.bot_form_desc.get_untracked().trim().to_string();
    let scopes = {
        let mut s = store.bot_form_scopes.get_untracked();
        if s.is_empty() {
            s.push(oarchat_protocol::BOT_SCOPE_MESSAGES_WRITE.to_string());
        }
        s
    };
    let channel_ids = store.bot_form_channel_ids.get_untracked();
    let enabled = store.bot_form_enabled.get_untracked();
    if !store.is_live_connected() {
        store.workspace_bots.update(|list| {
            if let Some(b) = list.iter_mut().find(|x| x.id == bot_id) {
                b.name = name;
                b.icon_emoji = (!emoji.is_empty()).then_some(emoji);
                b.avatar_file_id = avatar_file_id;
                b.description = description;
                b.scopes = scopes;
                b.channel_ids = channel_ids;
                b.enabled = enabled;
            }
        });
        store.bot_emoji_picker_open.set(false);
        store.overlay.set(None);
        store.show_toast(store.tr("devBotSavedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.bot_form_busy.set(true);
    let req = UpdateWorkspaceBotRequest {
        name: Some(name),
        icon_emoji: Some(emoji),
        avatar_file_id: Some(avatar_file_id),
        description: Some(description),
        channel_ids: Some(channel_ids),
        scopes: Some(scopes),
        enabled: Some(enabled),
    };
    spawn_app(async move {
        let res = authed_request_typed::<WorkspaceBotDto>(
            store,
            "PATCH",
            &format!("/v1/workspaces/{ws_id}/bots/{bot_id}"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.bot_form_busy.set(false);
        match res {
            Ok(updated) => {
                if let Some(fid) = updated.avatar_file_id {
                    crate::live_api::resolve_avatar_media_url(store, fid);
                }
                store.workspace_bots.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == bot_id) {
                        *slot = updated;
                    }
                });
                if matches!(
                    store.overlay.get_untracked(),
                    Some(ActiveOverlay::EditBot { bot_id: id }) if id == bot_id
                ) {
                    store.bot_emoji_picker_open.set(false);
                    store.overlay.set(None);
                }
                store.show_toast(store.tr("devBotSavedToast"), OpsToastTone::Success);
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.bot_form_error.set(Some(msg.clone()));
                store.show_toast(msg, OpsToastTone::Error);
            }
        }
    });
}

pub fn rotate_workspace_bot_token(store: ClientStore, bot_id: Uuid) {
    if store.is_one_time_secret_overlay_open_untracked() {
        return;
    }
    let ws_id = active_ws(store);
    if !store.is_live_connected() {
        let new_tok = format!("oar_bot_live_{}", Uuid::new_v4().simple());
        let new_sec = format!("oar_whsec_{}", Uuid::new_v4().simple());
        let pfx: String = new_tok.chars().take(19).collect();
        let mut name = "Bot".to_string();
        store.workspace_bots.update(|list| {
            if let Some(b) = list.iter_mut().find(|x| x.id == bot_id) {
                b.token_prefix = pfx;
                b.has_signing_secret = true;
                name = b.name.clone();
            }
        });
        store.present_one_time_secret_overlay(ActiveOverlay::BotTokenOnce {
            name,
            token: new_tok,
            signing_secret: Some(new_sec),
        });
        return;
    }
    if !store.bot_rotate_inflight.with(|s| s.insert(bot_id)) {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<CreatedWorkspaceBotDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/bots/{bot_id}/rotate-token"),
            Some(json!({})),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.bot_rotate_inflight.with(|s| {
            s.remove(&bot_id);
        });
        match res {
            Ok(rot) => {
                let name = rot.bot.name.clone();
                store.workspace_bots.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == bot_id) {
                        *slot = rot.bot;
                    }
                });
                store.present_one_time_secret_overlay(ActiveOverlay::BotTokenOnce {
                    name,
                    token: rot.token,
                    signing_secret: rot.signing_secret,
                });
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn revoke_workspace_bot(store: ClientStore, bot_id: Uuid) {
    let ws_id = active_ws(store);
    if !store.is_live_connected() {
        store
            .workspace_bots
            .update(|list| list.retain(|b| b.id != bot_id));
        store.show_toast(store.tr("devBotRevokedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<Value>(
            store,
            "DELETE",
            &format!("/v1/workspaces/{ws_id}/bots/{bot_id}"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(_) => {
                store
                    .workspace_bots
                    .update(|list| list.retain(|b| b.id != bot_id));
                store.show_toast(store.tr("devBotRevokedToast"), OpsToastTone::Success);
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

// ── Custom Slash Commands ────────────────────────────────────────────────────

pub fn load_custom_slash_commands(store: ClientStore) {
    let ws_id = active_ws(store);
    if ws_id.is_nil() || !store.is_live_connected() {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.custom_slash_commands_loading.set(true);
    store.custom_slash_commands_error.set(None);
    spawn_app(async move {
        let res = authed_request_typed::<Vec<CustomSlashCommandDto>>(
            store,
            "GET",
            &format!("/v1/workspaces/{ws_id}/slash-commands"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.custom_slash_commands_loading.set(false);
        match res {
            Ok(list) => {
                store.custom_slash_commands_error.set(None);
                store.custom_slash_commands.set(list);
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.custom_slash_commands_error.set(Some(msg));
            }
        }
    });
}

pub fn create_custom_slash_command(store: ClientStore) {
    if store.slash_form_busy.get_untracked() {
        return;
    }
    let ws_id = active_ws(store);
    let command = store
        .slash_form_cmd
        .get_untracked()
        .trim()
        .trim_start_matches('/')
        .to_ascii_lowercase();
    if !is_valid_slash_command_name(&command) {
        store
            .slash_form_error
            .set(Some(store.tr("devErrSlashCmdRequired")));
        return;
    }
    if RESERVED_BUILTIN_SLASH_COMMANDS.contains(&command.as_str()) {
        store.slash_form_error.set(Some(
            store.tr_args("devErrSlashCmdReserved", &[("command", &command)]),
        ));
        return;
    }
    let callback_url = store.slash_form_url.get_untracked().trim().to_string();
    if !is_plausible_callback_url(&callback_url) {
        store
            .slash_form_error
            .set(Some(store.tr("devErrSlashUrlRequired")));
        return;
    }
    store.slash_form_error.set(None);
    let description = store.slash_form_desc.get_untracked().trim().to_string();
    let usage_hint = store.slash_form_hint.get_untracked().trim().to_string();
    let default_ephemeral = store.slash_form_ephemeral.get_untracked();

    if !store.is_live_connected() {
        let id = Uuid::new_v4();
        let secret = format!("oar_whsec_{}", id.simple());
        let dto = CustomSlashCommandDto {
            id,
            workspace_id: ws_id,
            command: command.clone(),
            description,
            usage_hint,
            callback_url,
            default_ephemeral,
            enabled: true,
            has_signing_secret: true,
            last_latency_ms: None,
            last_status_code: None,
            created_at: Utc::now(),
        };
        store.custom_slash_commands.update(|list| {
            list.push(dto);
            list.sort_by(|a, b| a.command.cmp(&b.command));
        });
        store.present_one_time_secret_overlay(ActiveOverlay::SlashSecretOnce { command, secret });
        return;
    }
    if store.is_one_time_secret_overlay_open_untracked() {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.slash_form_busy.set(true);
    let req = CreateCustomSlashCommandRequest {
        command,
        description,
        usage_hint,
        callback_url,
        default_ephemeral,
    };
    spawn_app(async move {
        let res = authed_request_typed::<CreatedCustomSlashCommandDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/slash-commands"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.slash_form_busy.set(false);
        match res {
            Ok(created) => {
                let cmd = created.command.command.clone();
                store.custom_slash_commands.update(|list| {
                    list.push(created.command);
                    list.sort_by(|a, b| a.command.cmp(&b.command));
                });
                store.present_one_time_secret_overlay(ActiveOverlay::SlashSecretOnce {
                    command: cmd,
                    secret: created.signing_secret,
                });
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.slash_form_error.set(Some(msg.clone()));
                store.show_toast(msg, OpsToastTone::Error);
            }
        }
    });
}

pub fn update_custom_slash_command(store: ClientStore, command_id: Uuid) {
    if store.slash_form_busy.get_untracked() {
        return;
    }
    let ws_id = active_ws(store);
    let url = store.slash_form_url.get_untracked().trim().to_string();
    if !is_plausible_callback_url(&url) {
        store
            .slash_form_error
            .set(Some(store.tr("devErrSlashUrlRequired")));
        return;
    }
    store.slash_form_error.set(None);
    let desc = store.slash_form_desc.get_untracked().trim().to_string();
    let hint = store.slash_form_hint.get_untracked().trim().to_string();
    let default_ephemeral = store.slash_form_ephemeral.get_untracked();
    let enabled = store.slash_form_enabled.get_untracked();
    if !store.is_live_connected() {
        store.custom_slash_commands.update(|list| {
            if let Some(c) = list.iter_mut().find(|x| x.id == command_id) {
                c.description = desc;
                c.usage_hint = hint;
                c.callback_url = url;
                c.default_ephemeral = default_ephemeral;
                c.enabled = enabled;
            }
        });
        store.overlay.set(None);
        store.show_toast(store.tr("devSlashSavedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    store.slash_form_busy.set(true);
    let req = UpdateCustomSlashCommandRequest {
        description: Some(desc),
        usage_hint: Some(hint),
        callback_url: Some(url),
        default_ephemeral: Some(default_ephemeral),
        enabled: Some(enabled),
    };
    spawn_app(async move {
        let res = authed_request_typed::<CustomSlashCommandDto>(
            store,
            "PATCH",
            &format!("/v1/workspaces/{ws_id}/slash-commands/{command_id}"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.slash_form_busy.set(false);
        match res {
            Ok(updated) => {
                store.custom_slash_commands.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == command_id) {
                        *slot = updated;
                    }
                });
                if matches!(
                    store.overlay.get_untracked(),
                    Some(ActiveOverlay::EditSlashCommand { command_id: id }) if id == command_id
                ) {
                    store.overlay.set(None);
                }
                store.show_toast(store.tr("devSlashSavedToast"), OpsToastTone::Success);
            }
            Err(err) => {
                let msg = err.localized(store.locale.get_untracked());
                store.slash_form_error.set(Some(msg.clone()));
                store.show_toast(msg, OpsToastTone::Error);
            }
        }
    });
}

pub fn rotate_slash_command_secret(store: ClientStore, command_id: Uuid) {
    if store.is_one_time_secret_overlay_open_untracked() {
        return;
    }
    let ws_id = active_ws(store);
    if !store.is_live_connected() {
        let secret = format!("oar_whsec_{}", Uuid::new_v4().simple());
        let cmd = store.custom_slash_commands.with_untracked(|list| {
            list.iter()
                .find(|x| x.id == command_id)
                .map(|x| x.command.clone())
                .unwrap_or_else(|| "cmd".to_string())
        });
        store.present_one_time_secret_overlay(ActiveOverlay::SlashSecretOnce {
            command: cmd,
            secret,
        });
        return;
    }
    if !store.slash_rotate_inflight.with(|s| s.insert(command_id)) {
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<CreatedCustomSlashCommandDto>(
            store,
            "POST",
            &format!("/v1/workspaces/{ws_id}/slash-commands/{command_id}/rotate-secret"),
            Some(json!({})),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        store.slash_rotate_inflight.with(|s| {
            s.remove(&command_id);
        });
        match res {
            Ok(rot) => {
                let cmd_name = rot.command.command.clone();
                store.custom_slash_commands.update(|list| {
                    if let Some(slot) = list.iter_mut().find(|x| x.id == command_id) {
                        *slot = rot.command;
                    }
                });
                store.present_one_time_secret_overlay(ActiveOverlay::SlashSecretOnce {
                    command: cmd_name,
                    secret: rot.signing_secret,
                });
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

pub fn delete_custom_slash_command(store: ClientStore, command_id: Uuid) {
    let ws_id = active_ws(store);
    if !store.is_live_connected() {
        store
            .custom_slash_commands
            .update(|list| list.retain(|c| c.id != command_id));
        store.show_toast(store.tr("devSlashDeletedToast"), OpsToastTone::Success);
        return;
    }
    let (sgen, wgen, _) = capture_ws_ctx(store);
    spawn_app(async move {
        let res = authed_request_typed::<Value>(
            store,
            "DELETE",
            &format!("/v1/workspaces/{ws_id}/slash-commands/{command_id}"),
            None,
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        match res {
            Ok(_) => {
                store
                    .custom_slash_commands
                    .update(|list| list.retain(|c| c.id != command_id));
                store.show_toast(store.tr("devSlashDeletedToast"), OpsToastTone::Success);
            }
            Err(err) => show_api_err(store, &err.code, &err.message),
        }
    });
}

// ── Built-in & Custom Slash Command Dispatcher ───────────────────────────────

/// Intercepts built-in (`/status`, `/dnd`, `/me`, `/remind`, `/note`) and registered custom
/// `/command` inputs from the composer. Returns `true` if handled (composer should clear draft).
pub fn try_execute_composer_slash_command(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    raw_text: &str,
) -> bool {
    let trimmed = raw_text.trim();
    if !trimmed.starts_with('/') {
        return false;
    }
    let mut parts = trimmed[1..].splitn(2, char::is_whitespace);
    let cmd = parts.next().unwrap_or("").trim().to_ascii_lowercase();
    let args = parts.next().unwrap_or("").trim();
    if cmd.is_empty() {
        return false;
    }

    match cmd.as_str() {
        "status" => {
            if args.is_empty()
                || args.eq_ignore_ascii_case("clear")
                || args.eq_ignore_ascii_case("off")
            {
                crate::live_api_ext::save_custom_status(store, String::new(), String::new(), None);
                store.push_local_ephemeral(
                    channel_id,
                    "/status".to_string(),
                    Some("✨".to_string()),
                    store.tr("slashEphemeralStatusCleared"),
                    None,
                );
            } else {
                crate::live_api_ext::save_custom_status(
                    store,
                    "💬".to_string(),
                    args.to_string(),
                    None,
                );
                store.push_local_ephemeral(
                    channel_id,
                    "/status".to_string(),
                    Some("💬".to_string()),
                    store.tr_args("slashEphemeralStatusSet", &[("status", args)]),
                    None,
                );
            }
            true
        }
        "dnd" => {
            if args.eq_ignore_ascii_case("off") || args == "0" || args.eq_ignore_ascii_case("clear")
            {
                store.set_focus_until(None, true);
                store.push_local_ephemeral(
                    channel_id,
                    "/dnd".to_string(),
                    Some("🔔".to_string()),
                    store.tr("slashEphemeralDndOff"),
                    None,
                );
            } else {
                let mins = parse_duration_minutes(args).unwrap_or(60).clamp(5, 24 * 60);
                store.set_focus_duration_mins(mins);
                let mins_s = mins.to_string();
                store.push_local_ephemeral(
                    channel_id,
                    "/dnd".to_string(),
                    Some("🌙".to_string()),
                    store.tr_args("slashEphemeralDndOn", &[("minutes", &mins_s)]),
                    None,
                );
            }
            true
        }
        "me" => {
            if args.is_empty() {
                return false;
            }
            let me_name = store.current_user_name.get_untracked();
            let action_line = format!("_{me_name} {args}_");
            send_plain_or_internal_message(store, channel_id, parent_id, action_line, false);
            true
        }
        "note" => {
            if args.is_empty() {
                store.push_local_ephemeral(
                    channel_id,
                    "/note".to_string(),
                    Some("🔒".to_string()),
                    store.tr("slashEphemeralNoteUsage"),
                    None,
                );
                return true;
            }
            send_plain_or_internal_message(store, channel_id, parent_id, args.to_string(), true);
            true
        }
        "issue" => {
            crate::issues_api::create_issue_from_slash_command(store, channel_id, args);
            true
        }
        "remind" => {
            match parse_remind_args(args) {
                Some((when_utc, recurrence, msg)) => {
                    create_scheduled_message(
                        store, channel_id, parent_id, msg, when_utc, recurrence, true, true,
                    );
                }
                None => {
                    store.push_local_ephemeral(
                        channel_id,
                        "/remind".to_string(),
                        Some("⏰".to_string()),
                        store.tr("slashEphemeralRemindUsage"),
                        None,
                    );
                }
            }
            true
        }
        _ => {
            let custom = store.custom_slash_commands.with_untracked(|list| {
                list.iter()
                    .find(|c| c.enabled && c.command.eq_ignore_ascii_case(&cmd))
                    .cloned()
            });
            let Some(custom) = custom else {
                return false;
            };
            invoke_custom_slash_command(store, channel_id, parent_id, custom, args.to_string());
            true
        }
    }
}

fn send_plain_or_internal_message(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    text: String,
    internal_only: bool,
) {
    let client_id = Uuid::new_v4();
    if !store.is_live_connected() {
        let now = Utc::now();
        if internal_only {
            store.internal_only_msg_ids.update(|s| {
                s.insert(client_id);
            });
        }
        store.messages.update(|all| {
            let next_seq = all
                .iter()
                .filter(|m| m.channel_id == channel_id)
                .map(|m| m.seq)
                .max()
                .unwrap_or(0)
                + 1;
            all.push(ChatMessageItem {
                id: client_id,
                client_key: Some(client_id),
                seq: next_seq,
                channel_id,
                parent_id,
                sender_id: store.current_user_id.get_untracked(),
                sender_name: store.current_user_name.get_untracked(),
                sender_title: None,
                sender_avatar_url: None,
                is_webhook: false,
                reply_to: None,
                body: text,
                created_at: now,
                date_group: oarchat_i18n::formatters::format_date_divider(
                    store.locale.get_untracked(),
                    now,
                    now,
                ),
                edited: false,
                edited_at: None,
                pinned: false,
                saved: false,
                pending_outbox: false,
                reply_count: 0,
                reactions: Vec::new(),
                attachments: Vec::new(),
            });
        });
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    let path = match parent_id {
        Some(pid) => format!("/v1/messages/{pid}/replies"),
        None => format!("/v1/channels/{channel_id}/messages"),
    };
    let req = SendMessageRequest {
        text,
        attachments: None,
        blocks: None,
        mention_user_ids: Vec::new(),
        mention_all: false,
        reply_to_message_id: None,
        client_msg_id: Some(client_id),
        meeting: None,
        notebook_card: None,
        card: None,
        internal_only,
    };
    spawn_app(async move {
        let res = authed_request_typed::<MessageDto>(
            store,
            "POST",
            &path,
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        if let Err(err) = res {
            show_api_err(store, &err.code, &err.message);
        }
    });
}

fn invoke_custom_slash_command(
    store: ClientStore,
    channel_id: Uuid,
    parent_id: Option<Uuid>,
    cmd: CustomSlashCommandDto,
    args: String,
) {
    if !store.is_live_connected() {
        store.push_local_ephemeral(
            channel_id,
            format!("/{}", cmd.command),
            Some("⚡".to_string()),
            store.tr_args("slashEphemeralCustomPending", &[("command", &cmd.command)]),
            None,
        );
        return;
    }
    let (sgen, wgen, ws_id) = capture_ws_ctx(store);
    let req = InvokeSlashCommandRequest {
        command: cmd.command.clone(),
        args,
        parent_id,
    };
    spawn_app(async move {
        let res = authed_request_typed::<InvokeSlashCommandResponse>(
            store,
            "POST",
            &format!("/v1/channels/{channel_id}/slash-commands/invoke"),
            serde_json::to_value(&req).ok(),
        )
        .await;
        if !is_same_ws_ctx(store, sgen, wgen, ws_id) {
            return;
        }
        if let Err(err) = res {
            show_api_err(store, &err.code, &err.message);
        }
    });
}

/// Parses shorthand durations like `10m`, `2h`, `1d`, `30` (minutes).
pub fn parse_duration_minutes(raw: &str) -> Option<i64> {
    let s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(m) = s.strip_suffix('m') {
        m.parse::<i64>().ok().filter(|&v| v > 0)
    } else if let Some(h) = s.strip_suffix('h') {
        h.parse::<i64>()
            .ok()
            .filter(|&v| v > 0)
            .and_then(|v| v.checked_mul(60))
    } else if let Some(d) = s.strip_suffix('d') {
        d.parse::<i64>()
            .ok()
            .filter(|&v| v > 0)
            .and_then(|v| v.checked_mul(1440))
    } else {
        s.parse::<i64>().ok().filter(|&v| v > 0)
    }
}

/// Parses `/remind <10m|2h|09:00|weekdays 09:00|daily 09:00> <message>`, tolerating
/// arbitrary consecutive whitespace between tokens and skipping Sat/Sun for `weekdays`.
pub fn parse_remind_args(raw: &str) -> Option<(DateTime<Utc>, String, String)> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let first_end = trimmed.find(char::is_whitespace)?;
    let first = trimmed[..first_end].to_ascii_lowercase();
    let after_first = trimmed[first_end..].trim_start();
    if after_first.is_empty() {
        return None;
    }
    if matches!(first.as_str(), "daily" | "weekdays" | "weekly") {
        let second_end = after_first.find(char::is_whitespace)?;
        let time_tok = &after_first[..second_end];
        let msg = after_first[second_end..].trim();
        if msg.is_empty() {
            return None;
        }
        let when = parse_local_hhmm_next_opt(time_tok, first == "weekdays")?;
        return Some((when, first, msg.to_string()));
    }
    if let Some(mins) = parse_duration_minutes(&first) {
        return Some((
            Utc::now() + Duration::minutes(mins.clamp(1, 365 * 24 * 60)),
            "none".to_string(),
            after_first.to_string(),
        ));
    }
    if let Some(when) = parse_local_hhmm_next(&first) {
        return Some((when, "none".to_string(), after_first.to_string()));
    }
    None
}

fn parse_local_hhmm_next_opt(hhmm: &str, weekdays_only: bool) -> Option<DateTime<Utc>> {
    let (h_s, m_s) = hhmm.trim().split_once(':')?;
    let h: u32 = h_s.parse().ok()?;
    let m: u32 = m_s.parse().ok()?;
    if h >= 24 || m >= 60 {
        return None;
    }
    let now_local = Local::now();
    let mut date = now_local.date_naive();
    let candidate_naive = date.and_hms_opt(h, m, 0)?;
    let mut local_dt = Local.from_local_datetime(&candidate_naive).earliest()?;
    if local_dt <= now_local {
        date += Duration::days(1);
        let next_naive = date.and_hms_opt(h, m, 0)?;
        local_dt = Local.from_local_datetime(&next_naive).earliest()?;
    }
    if weekdays_only {
        while matches!(date.weekday(), Weekday::Sat | Weekday::Sun) {
            date += Duration::days(1);
        }
        let wd_naive = date.and_hms_opt(h, m, 0)?;
        local_dt = Local.from_local_datetime(&wd_naive).earliest()?;
    }
    Some(local_dt.with_timezone(&Utc))
}

/// Parses `HH:MM` in local timezone into the next upcoming `DateTime<Utc>`.
pub fn parse_local_hhmm_next(hhmm: &str) -> Option<DateTime<Utc>> {
    parse_local_hhmm_next_opt(hhmm, false)
}

/// Parses `YYYY-MM-DD HH:MM` in local timezone (used by custom schedule modal).
pub fn parse_local_datetime_input(raw: &str) -> Option<DateTime<Utc>> {
    let s = raw.trim();
    let naive = NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%dT%H:%M"))
        .ok()?;
    let local_dt = Local.from_local_datetime(&naive).earliest()?;
    Some(local_dt.with_timezone(&Utc))
}

/// Computes preset schedule timestamps (0 = Tonight 21:00, 1 = Tomorrow 09:00, 2 = Weekdays 09:00).
pub fn preset_schedule_time(preset: u8) -> (DateTime<Utc>, &'static str) {
    let now_local = Local::now();
    match preset {
        0 => {
            let when =
                parse_local_hhmm_next("21:00").unwrap_or_else(|| Utc::now() + Duration::hours(2));
            (when, "none")
        }
        1 => {
            let tomorrow = now_local.date_naive() + Duration::days(1);
            let dt = tomorrow
                .and_hms_opt(9, 0, 0)
                .and_then(|n| Local.from_local_datetime(&n).earliest())
                .map(|l| l.with_timezone(&Utc))
                .unwrap_or_else(|| Utc::now() + Duration::hours(12));
            (dt, "none")
        }
        _ => {
            let when = parse_local_hhmm_next_opt("09:00", true)
                .unwrap_or_else(|| Utc::now() + Duration::hours(12));
            (when, "weekdays")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_duration_minutes_guards_overflow_and_parses_units() {
        assert_eq!(parse_duration_minutes("10m"), Some(10));
        assert_eq!(parse_duration_minutes("2h"), Some(120));
        assert_eq!(parse_duration_minutes("1d"), Some(1440));
        assert_eq!(parse_duration_minutes("999999999999999999d"), None);
        assert_eq!(parse_duration_minutes("999999999999999999h"), None);
        assert_eq!(parse_duration_minutes("0m"), None);
    }

    #[test]
    fn parse_remind_args_tolerates_multiple_spaces_and_weekdays_skips_weekend() {
        let (when, rec, msg) =
            parse_remind_args("weekdays   09:00   Standup   notes").expect("parsed");
        assert_eq!(rec, "weekdays");
        assert_eq!(msg, "Standup   notes");
        let wd = when.with_timezone(&Local).weekday();
        assert!(
            !matches!(wd, Weekday::Sat | Weekday::Sun),
            "weekdays remind must never schedule on Saturday or Sunday, got {wd:?}"
        );
        let (preset_when, preset_rec) = preset_schedule_time(2);
        assert_eq!(preset_rec, "weekdays");
        assert!(!matches!(
            preset_when.with_timezone(&Local).weekday(),
            Weekday::Sat | Weekday::Sun
        ));
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn email_inbox_sync_isolates_channels_workspaces_and_out_of_order_mutations() {
        use nsh_core::prelude::*;
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn SyncTestFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("desktop_light"));
            let ch_a = Uuid::from_u128(0xAA01);
            let ch_b = Uuid::from_u128(0xBB02);
            let wgen1 = store.workspace_generation.with(|g| *g);
            store.active_channel_id.set(ch_a);

            // 1. Overlapping out-of-order mutations on ch_a must clear email_inbox_busy when both finish.
            let (m1, g1) = begin_email_inbox_mutation(store, wgen1, ch_a);
            let (m2, g2) = begin_email_inbox_mutation(store, wgen1, ch_a);
            assert!(store.email_inbox_busy.get_untracked());
            // Same-channel GET is suppressed while ch_a has an in-flight mutation.
            assert!(begin_email_inbox_load(store, wgen1, ch_a).is_none());

            // 2. Unrelated ch_b GET is NOT blocked by ch_a's in-flight mutation.
            store.active_channel_id.set(ch_b);
            sync_email_inbox_busy_for_active(store);
            assert!(
                !store.email_inbox_busy.get_untracked(),
                "idle ch_b must not inherit ch_a's busy flag"
            );
            let (l_b, m_b, g_b) = begin_email_inbox_load(store, wgen1, ch_b)
                .expect("ch_a mutation must not block ch_b GET");
            assert!(store.email_inbox_busy.get_untracked());
            // Duplicate concurrent GET on the same `(wgen, channel_id)` is coalesced.
            assert!(
                begin_email_inbox_load(store, wgen1, ch_b).is_none(),
                "duplicate concurrent GET on same channel must be coalesced"
            );
            g_b.finish();
            assert!(!store.email_inbox_busy.get_untracked());
            assert!(is_email_inbox_load_current(store, wgen1, ch_b, l_b, m_b));

            // Back to ch_a: m2 finishes first (still busy due to m1), then stale m1 finishes and clears busy!
            store.active_channel_id.set(ch_a);
            sync_email_inbox_busy_for_active(store);
            assert!(store.email_inbox_busy.get_untracked());
            g2.finish();
            assert!(is_email_inbox_mutation_current(store, wgen1, ch_a, m2));
            assert!(store.email_inbox_busy.get_untracked());
            g1.finish();
            assert!(!is_email_inbox_mutation_current(store, wgen1, ch_a, m1));
            assert!(
                !store.email_inbox_busy.get_untracked(),
                "out-of-order stale mutation completion must still clear email_inbox_busy"
            );

            // 3. Workspace switch while WS1 mutation is still in flight must NOT wedge WS2 GET.
            let (_m_ws1, g_ws1) = begin_email_inbox_mutation(store, wgen1, ch_a);
            assert!(store.email_inbox_busy.get_untracked());
            let wgen2 = wgen1 + 1;
            store.workspace_generation.with(|g| *g = wgen2);
            store
                .email_inbox_sync
                .with(EmailInboxSyncStore::clear_channels);
            store.active_channel_id.set(ch_b);
            sync_email_inbox_busy_for_active(store);
            assert!(!store.email_inbox_busy.get_untracked());

            let (l_ws2, m_ws2, g_ws2) = begin_email_inbox_load(store, wgen2, ch_b)
                .expect("WS1 mutation must not block WS2 GET");
            assert!(store.email_inbox_busy.get_untracked());
            g_ws2.finish();
            assert!(
                !store.email_inbox_busy.get_untracked(),
                "WS2 GET finishing while WS1 mutation is still in flight must clear WS2 busy"
            );
            assert!(is_email_inbox_load_current(
                store, wgen2, ch_b, l_ws2, m_ws2
            ));

            // Late WS1 mutation completion must not re-wedge WS2.
            g_ws1.finish();
            assert!(!store.email_inbox_busy.get_untracked());

            // 4. An unreleased guard held by a detached task must not panic during Runtime::drop.
            let (_l_td, _m_td, unreleased_guard) =
                begin_email_inbox_load(store, wgen2, ch_a).expect("start teardown load");
            spawn_app(async move {
                let _held_across_teardown = unreleased_guard;
                std::future::pending::<()>().await;
            });

            view()
                .size_full()
                .child(text("email-inbox-sync-ok").test_id("email-inbox-sync-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<SyncTestFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start email inbox sync fixture");
        app.wait_for("id:email-inbox-sync-ok")
            .expect("email inbox sync assertions completed");
        // Explicitly drop Headless so Runtime::free_all() runs before detached executor tasks drop.
        drop(app);
    }

    #[test]
    fn callback_url_validation_accepts_loopback_and_https_rejects_spoofed() {
        assert!(is_plausible_callback_url(
            "https://ops.example.com/slash/deploy"
        ));
        assert!(is_plausible_callback_url(
            "https://example.com:8443/hook?x=1"
        ));
        assert!(is_plausible_callback_url("http://localhost:8080/callback"));
        assert!(is_plausible_callback_url("http://localhost/callback"));
        assert!(is_plausible_callback_url("http://127.0.0.1:3000/hook"));
        assert!(is_plausible_callback_url("http://127.0.0.1/hook"));
        assert!(is_plausible_callback_url("http://[::1]:8080/callback"));

        assert!(!is_plausible_callback_url(""));
        assert!(!is_plausible_callback_url("http://example.com/callback"));
        assert!(!is_plausible_callback_url(
            "http://localhost.evil.com/callback"
        ));
        assert!(!is_plausible_callback_url(
            "http://127.0.0.1.evil.com/callback"
        ));
        assert!(!is_plausible_callback_url("http://localhost:0/callback"));
        assert!(!is_plausible_callback_url(
            "http://localhost:99999/callback"
        ));
        assert!(!is_plausible_callback_url("https://:8080/callback"));
        assert!(!is_plausible_callback_url("javascript:alert(1)"));
    }
}
