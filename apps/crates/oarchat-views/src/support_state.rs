//! Reactive client state for OarChat Live Support (shared across desktop & mobile).

use nsh_core::prelude::*;
use oarchat_protocol::support::{
    SupportAttachmentDto, SupportConfigDto, SupportMessageDto, SupportRoutingMode,
    SupportSessionDto, SupportWidgetPosition,
};
use std::collections::{HashMap, HashSet, VecDeque};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupportQueueFilter {
    Unassigned,
    Mine,
    #[default]
    Open,
    Resolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SupportComposerMode {
    #[default]
    Public,
    Internal,
}

#[derive(Clone, Copy)]
pub struct SupportClientState {
    pub config: Signal<Option<SupportConfigDto>>,
    pub loading_config: Signal<bool>,
    pub saving_config: Signal<bool>,
    pub toggling_duty: Signal<bool>,
    pub sessions: Signal<Vec<SupportSessionDto>>,
    pub loading_sessions: Signal<bool>,
    pub sessions_error: Signal<Option<String>>,
    pub sessions_fetch_seq: Signal<u64>,
    pub active_session_id: Signal<Option<Uuid>>,
    pub messages_by_session: Signal<HashMap<Uuid, Vec<SupportMessageDto>>>,
    pub loading_messages: Signal<bool>,
    pub messages_error: Signal<Option<String>>,
    pub messages_fetch_seq: Signal<u64>,
    pub sending_message: Signal<bool>,
    pub queue_filter: Signal<SupportQueueFilter>,
    pub queue_search: Signal<String>,
    pub composer_mode: Signal<SupportComposerMode>,
    pub composer_draft: Signal<String>,
    pub canned_open: Signal<bool>,
    pub emoji_picker_open: Signal<bool>,
    pub formatting_bar_open: Signal<bool>,
    pub adding_tag: Signal<bool>,
    pub tag_draft: Signal<String>,
    pub mention_picker_open: Signal<bool>,
    pub mention_query: Signal<String>,
    pub pending_mention_ids: Signal<Vec<Uuid>>,
    pub pending_attachments: Signal<Vec<SupportAttachmentDto>>,
    pub uploading_attachments: Signal<usize>,
    /// Bounded cache of authenticated image attachment preview URIs (data URI on native,
    /// `blob:` URL on web — never embedding JWTs in image URLs).
    pub attachment_image_uris: Signal<HashMap<Uuid, SharedString>>,
    /// Insertion/access order for bounded LRU/FIFO eviction of `attachment_image_uris`.
    pub attachment_image_uri_order: Signal<VecDeque<Uuid>>,
    /// Non-reactive in-flight deduplication set for authenticated image attachment loads so
    /// `ensure_support_attachment_image_uri` never writes reactive signals during render.
    pub in_flight_attachment_images: Stored<HashSet<Uuid>>,
    /// Active support attachment currently displayed in `ActiveOverlay::ImageLightbox`
    /// (`(cached_uri, dto)`), enabling full-size data-URI display and authenticated Save/Share.
    pub lightbox_attachment: Signal<Option<(SharedString, SupportAttachmentDto)>>,
    /// Tracks the last unknown `channel_id` probed via `fetch_support_sessions` for Push Relay
    /// deep links so we never loop-refetch on non-support UUIDs.
    pub probed_push_session_id: Signal<Option<Uuid>>,
    /// Docked desktop Inspector visibility (`>= 1180pt`, default true).
    pub inspector_open: Signal<bool>,
    /// Medium-width desktop Inspector drawer visibility (`600..1179pt`, default false so it
    /// never blocks the chat column when opening Live Support on narrow desktop/tablet windows).
    pub narrow_inspector_drawer_open: Signal<bool>,
    pub desktop_assignee_menu_open: Signal<bool>,
    pub mobile_chat_open: Signal<bool>,
    pub mobile_inspector_sheet_open: Signal<bool>,
    pub mobile_assignee_sheet_open: Signal<bool>,
    // Settings UI transient state
    pub hmac_secret_revealed: Signal<bool>,
    pub rotate_hmac_confirm_open: Signal<bool>,
    pub preview_tab_chat: Signal<bool>,
    // Editable settings form signals (hydrated from SupportConfigDto)
    pub form_brand_name: Signal<String>,
    pub form_greeting: Signal<String>,
    pub form_response_hint: Signal<String>,
    pub form_domains: Signal<String>,
    pub form_custom_css: Signal<String>,
    pub form_style_preset: Signal<String>,
    pub form_position: Signal<SupportWidgetPosition>,
    pub form_require_prechat: Signal<bool>,
    pub form_custom_launcher: Signal<bool>,
    pub form_routing_mode: Signal<SupportRoutingMode>,
}

impl SupportClientState {
    pub fn new() -> Self {
        Self {
            config: signal(None),
            loading_config: signal(false),
            saving_config: signal(false),
            toggling_duty: signal(false),
            sessions: signal(Vec::new()),
            loading_sessions: signal(false),
            sessions_error: signal(None),
            sessions_fetch_seq: signal(0),
            active_session_id: signal(None),
            messages_by_session: signal(HashMap::new()),
            loading_messages: signal(false),
            messages_error: signal(None),
            messages_fetch_seq: signal(0),
            sending_message: signal(false),
            queue_filter: signal(SupportQueueFilter::Open),
            queue_search: signal(String::new()),
            composer_mode: signal(SupportComposerMode::Public),
            composer_draft: signal(String::new()),
            canned_open: signal(false),
            emoji_picker_open: signal(false),
            formatting_bar_open: signal(false),
            adding_tag: signal(false),
            tag_draft: signal(String::new()),
            mention_picker_open: signal(false),
            mention_query: signal(String::new()),
            pending_mention_ids: signal(Vec::new()),
            pending_attachments: signal(Vec::new()),
            uploading_attachments: signal(0),
            attachment_image_uris: signal(HashMap::new()),
            attachment_image_uri_order: signal(VecDeque::new()),
            in_flight_attachment_images: stored(HashSet::new()),
            lightbox_attachment: signal(None),
            probed_push_session_id: signal(None),
            inspector_open: signal(true),
            narrow_inspector_drawer_open: signal(false),
            desktop_assignee_menu_open: signal(false),
            mobile_chat_open: signal(false),
            mobile_inspector_sheet_open: signal(false),
            mobile_assignee_sheet_open: signal(false),
            hmac_secret_revealed: signal(false),
            rotate_hmac_confirm_open: signal(false),
            preview_tab_chat: signal(false),
            form_brand_name: signal(String::new()),
            form_greeting: signal(String::new()),
            form_response_hint: signal(String::new()),
            form_domains: signal(String::new()),
            form_custom_css: signal(String::new()),
            form_style_preset: signal("oarchat".to_string()),
            form_position: signal(SupportWidgetPosition::Right),
            form_require_prechat: signal(true),
            form_custom_launcher: signal(false),
            form_routing_mode: signal(SupportRoutingMode::Single),
        }
    }

    pub fn is_uploading_attachment(self) -> bool {
        self.uploading_attachments.get() > 0
    }

    pub fn is_uploading_attachment_untracked(self) -> bool {
        self.uploading_attachments.get_untracked() > 0
    }

    /// Returns true if any Support workbench popover, bottom sheet, or narrow inspector drawer
    /// that is actually mounted for the current `(vp_width, is_compact)` layout is open.
    pub fn has_mounted_workbench_popover(self, vp_width: f32, is_compact: bool) -> bool {
        if self.active_session_id.with(Option::is_none)
            || (is_compact && !self.mobile_chat_open.get())
        {
            return false;
        }
        self.mention_picker_open.get()
            || self.canned_open.get()
            || (!is_compact && self.emoji_picker_open.get())
            || (is_compact
                && (self.mobile_assignee_sheet_open.get()
                    || self.mobile_inspector_sheet_open.get()))
            || (!is_compact
                && (self.desktop_assignee_menu_open.get()
                    || (vp_width < 1180.0 && self.narrow_inspector_drawer_open.get())))
    }

    pub fn has_mounted_workbench_popover_untracked(self, vp_width: f32, is_compact: bool) -> bool {
        if self.active_session_id.with_untracked(Option::is_none)
            || (is_compact && !self.mobile_chat_open.get_untracked())
        {
            return false;
        }
        self.mention_picker_open.get_untracked()
            || self.canned_open.get_untracked()
            || (!is_compact && self.emoji_picker_open.get_untracked())
            || (is_compact
                && (self.mobile_assignee_sheet_open.get_untracked()
                    || self.mobile_inspector_sheet_open.get_untracked()))
            || (!is_compact
                && (self.desktop_assignee_menu_open.get_untracked()
                    || (vp_width < 1180.0 && self.narrow_inspector_drawer_open.get_untracked())))
    }

    /// Returns true if any Support workbench popover or sheet is open.
    pub fn has_workbench_popover(self) -> bool {
        self.mobile_assignee_sheet_open.get()
            || self.mobile_inspector_sheet_open.get()
            || self.desktop_assignee_menu_open.get()
            || self.narrow_inspector_drawer_open.get()
            || self.mention_picker_open.get()
            || self.canned_open.get()
            || self.emoji_picker_open.get()
    }

    pub fn has_workbench_popover_untracked(self) -> bool {
        self.mobile_assignee_sheet_open.get_untracked()
            || self.mobile_inspector_sheet_open.get_untracked()
            || self.desktop_assignee_menu_open.get_untracked()
            || self.narrow_inspector_drawer_open.get_untracked()
            || self.mention_picker_open.get_untracked()
            || self.canned_open.get_untracked()
            || self.emoji_picker_open.get_untracked()
    }

    /// Returns true if any Support popover, bottom sheet, or confirmation dialog is open.
    pub fn has_open_popover_or_modal(self) -> bool {
        self.rotate_hmac_confirm_open.get() || self.has_workbench_popover()
    }

    pub fn has_open_popover_or_modal_untracked(self) -> bool {
        self.rotate_hmac_confirm_open.get_untracked() || self.has_workbench_popover_untracked()
    }

    /// Closes exactly one top-most mounted workbench popover/sheet/drawer for the current layout.
    pub fn dismiss_top_mounted_workbench_popover(self, vp_width: f32, is_compact: bool) -> bool {
        if self.active_session_id.with_untracked(Option::is_none)
            || (is_compact && !self.mobile_chat_open.get_untracked())
        {
            return false;
        }
        if is_compact {
            if self.mobile_assignee_sheet_open.get_untracked() {
                self.mobile_assignee_sheet_open.set(false);
                return true;
            }
            if self.mobile_inspector_sheet_open.get_untracked() {
                self.mobile_inspector_sheet_open.set(false);
                return true;
            }
        } else {
            if self.desktop_assignee_menu_open.get_untracked() {
                self.desktop_assignee_menu_open.set(false);
                return true;
            }
            if vp_width < 1180.0 && self.narrow_inspector_drawer_open.get_untracked() {
                self.narrow_inspector_drawer_open.set(false);
                return true;
            }
        }
        if !is_compact && self.emoji_picker_open.get_untracked() {
            self.emoji_picker_open.set(false);
            return true;
        }
        if self.mention_picker_open.get_untracked() {
            self.mention_picker_open.set(false);
            return true;
        }
        if self.canned_open.get_untracked() {
            self.canned_open.set(false);
            return true;
        }
        false
    }

    pub fn dismiss_top_workbench_popover(self) -> bool {
        if self.mobile_assignee_sheet_open.get_untracked() {
            self.mobile_assignee_sheet_open.set(false);
            return true;
        }
        if self.mobile_inspector_sheet_open.get_untracked() {
            self.mobile_inspector_sheet_open.set(false);
            return true;
        }
        if self.desktop_assignee_menu_open.get_untracked() {
            self.desktop_assignee_menu_open.set(false);
            return true;
        }
        if self.narrow_inspector_drawer_open.get_untracked() {
            self.narrow_inspector_drawer_open.set(false);
            return true;
        }
        if self.emoji_picker_open.get_untracked() {
            self.emoji_picker_open.set(false);
            return true;
        }
        if self.mention_picker_open.get_untracked() {
            self.mention_picker_open.set(false);
            return true;
        }
        if self.canned_open.get_untracked() {
            self.canned_open.set(false);
            return true;
        }
        false
    }

    /// Closes exactly one top-most Support overlay/popover layer per `Escape` / Back press.
    pub fn dismiss_top_popover_or_modal(self) -> bool {
        if self.rotate_hmac_confirm_open.get_untracked() {
            self.rotate_hmac_confirm_open.set(false);
            return true;
        }
        self.dismiss_top_workbench_popover()
    }

    pub fn dismiss_all_popovers(self) {
        batch(|| {
            self.rotate_hmac_confirm_open.set(false);
            self.mobile_assignee_sheet_open.set(false);
            self.mobile_inspector_sheet_open.set(false);
            self.desktop_assignee_menu_open.set(false);
            self.narrow_inspector_drawer_open.set(false);
            self.mention_picker_open.set(false);
            self.canned_open.set(false);
            self.emoji_picker_open.set(false);
        });
    }

    /// Steps back from mobile Support Chat level-3 screen to Queue level-2 screen.
    pub fn step_back_mobile(self) -> bool {
        if self.dismiss_top_mounted_workbench_popover(0.0, true) {
            return true;
        }
        if self.mobile_chat_open.get_untracked() {
            self.dismiss_all_popovers();
            self.mobile_chat_open.set(false);
            return true;
        }
        false
    }

    /// Computes whether editable settings form signals currently differ from the last hydrated
    /// server config (never stuck dirty after reverting an edit back to server values).
    pub fn has_unsaved_form_edits(self) -> bool {
        self.config.with(|opt| {
            let Some(cur) = opt.as_ref() else {
                return false;
            };
            self.form_brand_name.get() != cur.brand_name
                || self.form_greeting.get() != cur.greeting
                || self.form_response_hint.get() != cur.response_hint
                || self.form_domains.get() != cur.allowed_domains.join(", ")
                || self.form_custom_css.get() != cur.custom_css
                || self.form_style_preset.get() != cur.style_preset
                || self.form_position.get() != cur.position
                || self.form_require_prechat.get() != cur.require_prechat
                || self.form_custom_launcher.get() != cur.custom_launcher
                || self.form_routing_mode.get() != cur.routing_mode
        })
    }

    pub fn has_unsaved_form_edits_untracked(self) -> bool {
        self.config.with_untracked(|opt| {
            let Some(cur) = opt.as_ref() else {
                return false;
            };
            self.form_brand_name.get_untracked() != cur.brand_name
                || self.form_greeting.get_untracked() != cur.greeting
                || self.form_response_hint.get_untracked() != cur.response_hint
                || self.form_domains.get_untracked() != cur.allowed_domains.join(", ")
                || self.form_custom_css.get_untracked() != cur.custom_css
                || self.form_style_preset.get_untracked() != cur.style_preset
                || self.form_position.get_untracked() != cur.position
                || self.form_require_prechat.get_untracked() != cur.require_prechat
                || self.form_custom_launcher.get_untracked() != cur.custom_launcher
                || self.form_routing_mode.get_untracked() != cur.routing_mode
        })
    }

    /// Updates `self.config` from the server. Preserves unsaved edits in `form_*` signals
    /// unless `force_sync_form` is true (e.g. after explicit form Save or initial hydration).
    pub fn apply_config(self, cfg: SupportConfigDto, force_sync_form: bool) {
        let is_initial = self.config.with_untracked(Option::is_none);
        let dirty = self.has_unsaved_form_edits_untracked();
        let should_sync_form = force_sync_form || is_initial || !dirty;
        let force_internal_only = !cfg.is_agent && !cfg.can_manage && cfg.has_mentioned_sessions;
        let brand = cfg.brand_name.clone();
        let greeting = cfg.greeting.clone();
        let hint = cfg.response_hint.clone();
        let domains = cfg.allowed_domains.join(", ");
        let css = cfg.custom_css.clone();
        let preset = cfg.style_preset.clone();
        let pos = cfg.position;
        let prechat = cfg.require_prechat;
        let custom_launcher = cfg.custom_launcher;
        let routing = cfg.routing_mode;
        batch(|| {
            self.config.set(Some(cfg));
            if force_internal_only {
                self.composer_mode.set(SupportComposerMode::Internal);
            }
            if should_sync_form {
                self.form_brand_name.set(brand);
                self.form_greeting.set(greeting);
                self.form_response_hint.set(hint);
                self.form_domains.set(domains);
                self.form_custom_css.set(css);
                self.form_style_preset.set(preset);
                self.form_position.set(pos);
                self.form_require_prechat.set(prechat);
                self.form_custom_launcher.set(custom_launcher);
                self.form_routing_mode.set(routing);
            }
        });
    }

    pub fn hydrate_config(self, cfg: SupportConfigDto) {
        self.apply_config(cfg, false);
    }

    pub fn reset_for_workspace_switch(self) {
        #[cfg(target_arch = "wasm32")]
        self.attachment_image_uris.with_untracked(|m| {
            for u in m.values() {
                if u.starts_with("blob:") {
                    let _ = web_sys::Url::revoke_object_url(u);
                }
            }
        });
        batch(|| {
            self.config.set(None);
            self.loading_config.set(false);
            self.saving_config.set(false);
            self.toggling_duty.set(false);
            self.sessions.set(Vec::new());
            self.loading_sessions.set(false);
            self.sessions_error.set(None);
            self.sessions_fetch_seq
                .set(self.sessions_fetch_seq.get_untracked().wrapping_add(1));
            self.active_session_id.set(None);
            self.messages_by_session.set(HashMap::new());
            self.loading_messages.set(false);
            self.messages_error.set(None);
            self.messages_fetch_seq
                .set(self.messages_fetch_seq.get_untracked().wrapping_add(1));
            self.sending_message.set(false);
            self.queue_filter.set(SupportQueueFilter::Open);
            self.queue_search.set(String::new());
            self.composer_mode.set(SupportComposerMode::Public);
            self.composer_draft.set(String::new());
            self.canned_open.set(false);
            self.emoji_picker_open.set(false);
            self.formatting_bar_open.set(false);
            self.adding_tag.set(false);
            self.tag_draft.set(String::new());
            self.mention_picker_open.set(false);
            self.mention_query.set(String::new());
            self.pending_mention_ids.set(Vec::new());
            self.pending_attachments.set(Vec::new());
            self.uploading_attachments.set(0);
            self.attachment_image_uris.set(HashMap::new());
            self.attachment_image_uri_order.set(VecDeque::new());
            self.in_flight_attachment_images.with(|s| s.clear());
            self.lightbox_attachment.set(None);
            self.probed_push_session_id.set(None);
            self.narrow_inspector_drawer_open.set(false);
            self.desktop_assignee_menu_open.set(false);
            self.mobile_chat_open.set(false);
            self.mobile_inspector_sheet_open.set(false);
            self.mobile_assignee_sheet_open.set(false);
            self.hmac_secret_revealed.set(false);
            self.rotate_hmac_confirm_open.set(false);
            self.preview_tab_chat.set(false);
            self.form_brand_name.set(String::new());
            self.form_greeting.set(String::new());
            self.form_response_hint.set(String::new());
            self.form_domains.set(String::new());
            self.form_custom_css.set(String::new());
            self.form_style_preset.set("oarchat".to_string());
            self.form_position.set(SupportWidgetPosition::Right);
            self.form_require_prechat.set(true);
            self.form_custom_launcher.set(false);
            self.form_routing_mode.set(SupportRoutingMode::Single);
        });
    }

    pub fn is_entry_visible(self) -> bool {
        self.config.with(|c| {
            c.as_ref()
                .is_some_and(|x| x.enabled && (x.is_agent || x.has_mentioned_sessions))
        })
    }

    pub fn is_entry_visible_untracked(self) -> bool {
        self.config.with_untracked(|c| {
            c.as_ref()
                .is_some_and(|x| x.enabled && (x.is_agent || x.has_mentioned_sessions))
        })
    }

    pub fn can_reply_publicly(self) -> bool {
        self.config
            .with(|c| c.as_ref().is_some_and(|x| x.is_agent || x.can_manage))
    }

    pub fn can_reply_publicly_untracked(self) -> bool {
        self.config
            .with_untracked(|c| c.as_ref().is_some_and(|x| x.is_agent || x.can_manage))
    }

    pub fn total_unread(self) -> u32 {
        self.config.with(|c| {
            c.as_ref()
                .filter(|x| x.enabled && x.is_agent)
                .map_or(0, |x| x.open_unread_count.max(0) as u32)
        })
    }

    pub fn unassigned_count(self) -> u32 {
        self.config.with(|c| {
            c.as_ref()
                .filter(|x| x.enabled)
                .map_or(0, |x| x.unassigned_count.max(0) as u32)
        })
    }

    pub fn preset_css(preset: &str) -> &'static str {
        oarchat_protocol::support::support_widget_preset_css(preset)
    }
}

impl Default for SupportClientState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_protocol::support::{
        SupportAgentDto, SupportConfigDto, SupportRoutingMode, SupportWidgetPosition,
    };

    fn sample_config(enabled: bool, is_agent: bool, has_mentioned: bool) -> SupportConfigDto {
        SupportConfigDto {
            workspace_id: Uuid::new_v4(),
            enabled,
            site_key: "sk_live_test_demo".to_string(),
            brand_name: "Acme Support".to_string(),
            greeting: "Hello from support".to_string(),
            response_hint: "Replies in ~2 min".to_string(),
            allowed_domains: vec!["acme.example".to_string(), "docs.acme.example".to_string()],
            custom_css: ".oc-widget-scope { --oarchat-radius: 14px; }".to_string(),
            style_preset: "oarchat".to_string(),
            position: SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            routing_mode: SupportRoutingMode::RoundRobin,
            primary_agent_id: None,
            has_hmac_secret: true,
            hmac_secret: Some("oc_sec_test_123456".to_string()),
            agents: vec![SupportAgentDto {
                user_id: Uuid::new_v4(),
                display_name: "Alice".to_string(),
                avatar_file_id: None,
                role: "admin".to_string(),
                title: Some("Support Lead".to_string()),
                duty_online: true,
                is_primary: true,
            }],
            can_manage: is_agent,
            is_agent,
            has_mentioned_sessions: has_mentioned,
            my_duty_online: is_agent,
            open_unread_count: 3,
            unassigned_count: 1,
        }
    }

    #[component]
    fn SupportStateInvariantsFixture() -> impl IntoElement {
        let state = SupportClientState::new();
        assert!(!state.is_entry_visible_untracked());
        assert_eq!(state.total_unread(), 0);
        assert!(
            !state.narrow_inspector_drawer_open.get_untracked(),
            "< 1180pt inspector drawer must start closed"
        );

        // Disabled workspace hides entry even for designated agents
        state.hydrate_config(sample_config(false, true, false));
        assert!(!state.is_entry_visible_untracked());
        assert_eq!(state.total_unread(), 0);

        // Enabled workspace hides entry for non-agent members without mentions
        state.hydrate_config(sample_config(true, false, false));
        assert!(!state.is_entry_visible_untracked());
        assert_eq!(state.total_unread(), 0);

        // Non-agent teammate `@mentioned` in an internal note unlocks internal-only collaboration
        state.hydrate_config(sample_config(true, false, true));
        assert!(state.is_entry_visible_untracked());
        assert_eq!(
            state.composer_mode.get_untracked(),
            SupportComposerMode::Internal
        );

        // Enabled workspace + designated agent unlocks entry & unread badge
        state.hydrate_config(sample_config(true, true, false));
        assert!(state.is_entry_visible_untracked());
        assert_eq!(state.total_unread(), 3);
        assert_eq!(state.unassigned_count(), 1);
        assert_eq!(
            state.form_domains.get_untracked(),
            "acme.example, docs.acme.example"
        );

        // Unsaved edits are preserved across background WS config updates, AND reverting back
        // to server values clears unsaved state automatically (no sticky dirty flag).
        state.form_brand_name.set("Edited Draft".to_string());
        assert!(state.has_unsaved_form_edits_untracked());
        state.hydrate_config(sample_config(true, true, false));
        assert_eq!(state.form_brand_name.get_untracked(), "Edited Draft");
        state.form_brand_name.set("Acme Support".to_string());
        assert!(!state.has_unsaved_form_edits_untracked());

        // Mounted popover gating must return false when no session is active or mobile chat is closed.
        state.canned_open.set(true);
        state.mobile_inspector_sheet_open.set(true);
        assert!(
            !state.has_mounted_workbench_popover_untracked(390.0, true),
            "popovers must not trap back navigation when active_session_id is None"
        );
        state.active_session_id.set(Some(Uuid::new_v4()));
        assert!(
            !state.has_mounted_workbench_popover_untracked(390.0, true),
            "mobile popovers must not trap back navigation on compact queue when mobile_chat_open is false"
        );
        state.mobile_chat_open.set(true);
        assert!(state.has_mounted_workbench_popover_untracked(390.0, true));

        // Workspace switch resets ALL form fields, composer mode, queue filter, and popovers
        state.form_brand_name.set("Stale WS".to_string());
        state.queue_filter.set(SupportQueueFilter::Resolved);
        state.composer_mode.set(SupportComposerMode::Internal);
        state.rotate_hmac_confirm_open.set(true);
        state.preview_tab_chat.set(true);
        state.reset_for_workspace_switch();
        assert!(state.config.with_untracked(Option::is_none));
        assert!(state.form_brand_name.get_untracked().is_empty());
        assert_eq!(state.queue_filter.get_untracked(), SupportQueueFilter::Open);
        assert_eq!(
            state.composer_mode.get_untracked(),
            SupportComposerMode::Public
        );
        assert!(!state.rotate_hmac_confirm_open.get_untracked());
        assert!(!state.preview_tab_chat.get_untracked());

        view().child(text("support-state-ok"))
    }

    #[test]
    fn support_state_gating_hydration_and_workspace_reset_invariants() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportStateInvariantsFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start SupportStateInvariantsFixture");
        app.wait_for("text:support-state-ok")
            .expect("support state invariants passed");
    }
}
