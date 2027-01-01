use crate::state::{
    ActiveOverlay, CachedMarkdownEntry, ChatMessageItem, ClientStore, FifoSet, MessageDensity,
    MessageQuoteItem, ReactionPickerAnchor, ThemePreference,
};
use crate::{icon_btn_press_wash, row_hover_wash};
use nsh_base::text_view::{
    Block, CodeBlock, Document, Inline as TvInline, PartStyle, TextViewStyles, text_view,
};
use nsh_core::{
    element::{ElementRef, Style, StyleRefinement},
    geometry::relative,
    prelude::*,
};
use oarchat_markdown::{
    CalloutKind, InlineNode, MarkdownBlock, SmartLinkKind, TableAlignment, TableData, parse_message,
};
use oarchat_theme::{
    BoxShadowSpec, LiquidGlassSpec, OpsToastTone, TideElevation, TideFontFamilies, TideMotion as M,
    TideRadius as R, TideTypography as T,
};
use oarchat_ui::{
    ContextMenuGroup, ContextMenuRow, ContextMenuSpec, K_VERTICAL_FEED_FADE_PT,
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, adaptive,
    enter_bar_up, enter_floating_pill, enter_hover_bar, enter_surface_fade, motion_reduced,
    oarchat_button, oarchat_context_menu_card, oarchat_tooltip, skeleton_pulse, spring_control,
    tide_avatar_shared, tide_icon, to_nsh_color, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
    vertical_feed_fade,
};
use std::{
    collections::HashSet,
    fmt::Write as _,
    rc::Rc,
    sync::{Arc, OnceLock},
};
use uuid::Uuid;

type ScheduledMsgKeys = (Uuid, bool, bool, FifoSet<(u64, u64)>);

#[derive(Clone, PartialEq)]
struct MessageRowSnap {
    stable_key: Uuid,
    channel_id: Uuid,
    sender_id: Option<Uuid>,
    sender_name: String,
    is_webhook: bool,
    reply_to: Option<MessageQuoteItem>,
    body: String,
    edited: bool,
    edited_at: Option<chrono::DateTime<chrono::Utc>>,
    editing_now: bool,
    attachments: Vec<crate::state::AttachmentItem>,
    created_at_minute: i64,
    time_str: String,
    date_label: Option<String>,
    unread_divider: bool,
    collapsed_sender: bool,
    layout: (bool, bool, i32, MessageDensity),
    locale: oarchat_i18n::Locale,
}

#[derive(Clone)]
struct MessageRowSnapRef(Arc<MessageRowSnap>);

impl PartialEq for MessageRowSnapRef {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

#[derive(Clone, PartialEq)]
struct RowLiveMeta {
    stable_key: Uuid,
    id: Uuid,
    edited_at: Option<chrono::DateTime<chrono::Utc>>,
    pinned: bool,
    saved: bool,
    pending_outbox: bool,
    can_quote: bool,
    reply_count: u32,
    sender_title: Option<String>,
    sender_avatar_url: Option<String>,
    reactions: Vec<crate::state::ReactionItem>,
}

#[derive(Clone, Copy)]
pub(crate) enum UnderEditedMode {
    None,
    Always,
    Reactive(Memo<bool>),
}

impl UnderEditedMode {
    #[inline]
    pub(crate) fn is_active(self) -> bool {
        match self {
            Self::None => false,
            Self::Always => true,
            Self::Reactive(m) => m.get(),
        }
    }
}

#[derive(Clone)]
struct RowLiveMetaRef(Arc<RowLiveMeta>);

impl PartialEq for RowLiveMetaRef {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0) || self.0 == other.0
    }
}

#[derive(Default)]
struct StreamHoverState {
    scrolling: bool,
    scroll_gen: u64,
    timer_running: bool,
    last_scroll_y: Option<f32>,
    consecutive_scrolls: u8,
    active_row: Option<(Uuid, Signal<bool>, Signal<bool>)>,
    pending_row: Option<(Uuid, Signal<bool>, Signal<bool>)>,
    bar_dwell_gen: u64,
    active_item: Option<(Uuid, Signal<bool>)>,
    pending_item: Option<(Uuid, Signal<bool>)>,
    active_card: Option<Signal<bool>>,
    pending_card: Option<Signal<bool>>,
    on_scroll_start: Option<Rc<dyn Fn()>>,
    on_settle: Option<Rc<dyn Fn()>>,
}

/// Scroll-gated O(1) hover controller for the desktop message stream.
///
/// While idle (`!scrolling`), hover enters activate synchronously in 0ms so
/// desktop pointer interactions and headless geometry tests see immediate hover
/// bars. During active scroll bursts, hover bar mount/unmount thrashing is
/// suppressed and (on `wasm32`) row pointer-events are transiently paused until
/// scroll settles, eliminating `mousePoint()` forced layout storms.
#[derive(Clone, Copy)]
pub(crate) struct StreamHoverGate {
    owner: nsh_core::prelude::Owner,
    state: Stored<StreamHoverState>,
    suppress_pointer: Signal<bool>,
}

impl StreamHoverGate {
    pub(crate) fn new(owner: nsh_core::prelude::Owner) -> Self {
        Self {
            owner,
            state: stored(StreamHoverState::default()),
            suppress_pointer: signal(false),
        }
    }

    pub(crate) fn set_on_settle(self, cb: Rc<dyn Fn()>) {
        let _ = self.state.try_with(|st| {
            st.on_settle = Some(cb);
        });
    }

    pub(crate) fn set_on_scroll_start(self, cb: Rc<dyn Fn()>) {
        let _ = self.state.try_with(|st| {
            st.on_scroll_start = Some(cb);
        });
    }

    #[inline]
    pub(crate) fn is_scrolling(self) -> bool {
        self.state.try_with(|st| st.scrolling).unwrap_or(false)
    }

    #[inline]
    #[cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]
    pub(crate) fn suppress_pointer_active(self) -> bool {
        self.suppress_pointer.get()
    }

    pub(crate) fn reset_for_channel(self) {
        let _ = self.state.try_with(|st| {
            st.scrolling = false;
            st.scroll_gen = st.scroll_gen.wrapping_add(1);
            st.bar_dwell_gen = st.bar_dwell_gen.wrapping_add(1);
            st.last_scroll_y = None;
            st.consecutive_scrolls = 0;
            if let Some((_, sig, bar_sig)) = st.active_row.take() {
                sig.try_set(false);
                bar_sig.try_set(false);
            }
            st.pending_row = None;
            if let Some((_, sig)) = st.active_item.take() {
                sig.try_set(false);
            }
            st.pending_item = None;
            if let Some(sig) = st.active_card.take() {
                sig.try_set(false);
            }
            st.pending_card = None;
        });
        if self.suppress_pointer.get_untracked() {
            self.suppress_pointer.try_set(false);
        }
    }

    pub(crate) fn on_scroll_offset(self, y: f32) {
        let (should_arm, scroll_cb) = self
            .state
            .try_with(|st| {
                let prev = st.last_scroll_y;
                st.last_scroll_y = Some(y);
                let Some(py) = prev else {
                    return (false, None);
                };
                if (y - py).abs() <= 0.5 {
                    return (false, None);
                }
                let entered_scroll = !st.scrolling;
                st.scrolling = true;
                st.scroll_gen = st.scroll_gen.wrapping_add(1);
                st.bar_dwell_gen = st.bar_dwell_gen.wrapping_add(1);
                st.consecutive_scrolls = st.consecutive_scrolls.saturating_add(1);
                if let Some((_, sig, bar_sig)) = st.active_row.take() {
                    sig.try_set(false);
                    bar_sig.try_set(false);
                }
                if let Some((_, sig)) = st.active_item.take() {
                    sig.try_set(false);
                }
                if let Some(sig) = st.active_card.take() {
                    sig.try_set(false);
                }
                #[cfg(target_arch = "wasm32")]
                if !self.suppress_pointer.get_untracked() {
                    self.suppress_pointer.try_set(true);
                }
                let cb = entered_scroll.then(|| st.on_scroll_start.clone()).flatten();
                if st.timer_running {
                    (false, cb)
                } else {
                    st.timer_running = true;
                    (true, cb)
                }
            })
            .unwrap_or((false, None));
        if let Some(cb) = scroll_cb {
            cb();
        }
        if should_arm {
            self.spawn_settle_loop();
        }
    }

    fn finish_settle_inner(self) {
        let on_settle = self
            .state
            .try_with(|st| {
                st.scrolling = false;
                st.consecutive_scrolls = 0;
                if let Some((id, sig, bar_sig)) = st.pending_row.take() {
                    let _ = sig.try_set(true);
                    let _ = bar_sig.try_set(true);
                    st.active_row = Some((id, sig, bar_sig));
                }
                if let Some((id, sig)) = st.pending_item.take() {
                    let _ = sig.try_set(true);
                    st.active_item = Some((id, sig));
                }
                if let Some(sig) = st.pending_card.take() {
                    let _ = sig.try_set(true);
                    st.active_card = Some(sig);
                }
                st.on_settle.clone()
            })
            .flatten();
        if self.suppress_pointer.get_untracked() {
            self.suppress_pointer.try_set(false);
        }
        if let Some(cb) = on_settle {
            cb();
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn on_scroll_end(self) {
        let was_active = self
            .state
            .try_with(|st| st.scrolling || st.consecutive_scrolls > 0)
            .unwrap_or(false);
        if was_active || self.suppress_pointer.get_untracked() {
            self.finish_settle_inner();
        }
    }

    fn spawn_settle_loop(self) {
        self.owner.run(|| {
            drop(nsh_core::prelude::spawn(async move {
                loop {
                    let Some(gen_before) = self.state.try_with(|st| st.scroll_gen) else {
                        return;
                    };
                    nsh_core::prelude::timer(std::time::Duration::from_millis(200)).await;
                    let settled = self.state.try_with(|st| {
                        if st.scroll_gen != gen_before {
                            false
                        } else {
                            st.timer_running = false;
                            true
                        }
                    });
                    match settled {
                        Some(true) => {
                            self.finish_settle_inner();
                            return;
                        }
                        Some(false) => continue,
                        None => return,
                    }
                }
            }));
        });
    }

    pub(crate) fn enter_row_with_bar(self, id: Uuid, sig: Signal<bool>, bar_sig: Signal<bool>) {
        #[allow(unused_variables)]
        let dwell_gen = self
            .state
            .try_with(|st| {
                if st.scrolling {
                    st.pending_row = Some((id, sig, bar_sig));
                    return None;
                }
                st.pending_row = None;
                st.bar_dwell_gen = st.bar_dwell_gen.wrapping_add(1);
                let my_gen = st.bar_dwell_gen;
                if let Some((prev_id, prev_sig, prev_bar)) = st.active_row.take()
                    && prev_id != id
                {
                    prev_sig.try_set(false);
                    prev_bar.try_set(false);
                }
                let _ = sig.try_set(true);
                #[cfg(not(target_arch = "wasm32"))]
                {
                    let _ = bar_sig.try_set(true);
                }
                st.active_row = Some((id, sig, bar_sig));
                Some(my_gen)
            })
            .flatten();
        #[cfg(target_arch = "wasm32")]
        if let Some(my_gen) = dwell_gen {
            self.owner.run(|| {
                drop(nsh_core::prelude::spawn(async move {
                    nsh_core::prelude::timer(std::time::Duration::from_millis(45)).await;
                    let should_show = self
                        .state
                        .try_with(|st| {
                            !st.scrolling
                                && st.bar_dwell_gen == my_gen
                                && st.active_row.as_ref().is_some_and(|(aid, _, _)| *aid == id)
                        })
                        .unwrap_or(false);
                    if should_show {
                        let _ = bar_sig.try_set(true);
                    }
                }));
            });
        }
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn enter_row(self, id: Uuid, sig: Signal<bool>) {
        self.enter_row_with_bar(id, sig, sig);
    }

    pub(crate) fn leave_row_with_bar(self, id: Uuid, sig: Signal<bool>, bar_sig: Signal<bool>) {
        let _ = self.state.try_with(|st| {
            if st
                .pending_row
                .as_ref()
                .is_some_and(|(pid, _, _)| *pid == id)
            {
                st.pending_row = None;
            }
            if st.active_row.as_ref().is_some_and(|(aid, _, _)| *aid == id) {
                st.active_row = None;
                st.bar_dwell_gen = st.bar_dwell_gen.wrapping_add(1);
            }
        });
        let _ = sig.try_set(false);
        let _ = bar_sig.try_set(false);
    }

    #[cfg(all(test, not(target_arch = "wasm32")))]
    pub(crate) fn leave_row(self, id: Uuid, sig: Signal<bool>) {
        self.leave_row_with_bar(id, sig, sig);
    }

    pub(crate) fn enter_item(self, id: Uuid, sig: Signal<bool>) {
        let _ = self.state.try_with(|st| {
            if st.scrolling {
                st.pending_item = Some((id, sig));
                return;
            }
            st.pending_item = None;
            if let Some((prev_id, prev_sig)) = st.active_item.take()
                && prev_id != id
            {
                prev_sig.try_set(false);
            }
            let _ = sig.try_set(true);
            st.active_item = Some((id, sig));
        });
    }

    pub(crate) fn leave_item(self, id: Uuid, sig: Signal<bool>) {
        let _ = self.state.try_with(|st| {
            if st.pending_item.as_ref().is_some_and(|(pid, _)| *pid == id) {
                st.pending_item = None;
            }
            if st.active_item.as_ref().is_some_and(|(aid, _)| *aid == id) {
                st.active_item = None;
            }
        });
        let _ = sig.try_set(false);
    }

    pub(crate) fn enter_card(self, sig: Signal<bool>) {
        let _ = self.state.try_with(|st| {
            if st.scrolling {
                st.pending_card = Some(sig);
                return;
            }
            st.pending_card = None;
            if let Some(prev_sig) = st.active_card.take() {
                prev_sig.try_set(false);
            }
            let _ = sig.try_set(true);
            st.active_card = Some(sig);
        });
    }

    pub(crate) fn leave_card(self, sig: Signal<bool>) {
        let _ = self.state.try_with(|st| {
            st.pending_card = None;
            st.active_card = None;
        });
        let _ = sig.try_set(false);
    }
}

#[inline]
pub(crate) fn body_may_contain_url(body: &str) -> bool {
    body.contains("://")
        || body
            .as_bytes()
            .windows(4)
            .any(|w| w.eq_ignore_ascii_case(b"www."))
}

fn extract_meeting_card_from_text(body: &str) -> Option<oarchat_protocol::models::MeetingCardDto> {
    let trimmed = body.trim();
    let detect_provider = |url: &str| -> &'static str {
        let lower = url.to_ascii_lowercase();
        if lower.contains("meet.google.com") {
            "google_meet"
        } else if lower.contains("zoom.us") {
            "zoom"
        } else if lower.contains("teams.microsoft.com") || lower.contains("teams.live.com") {
            "teams"
        } else if lower.contains("meet.jit.si") {
            "jitsi"
        } else {
            "custom"
        }
    };
    let extract_host = |url: &str| -> Option<String> {
        let after = url.strip_prefix("https://")?;
        let host = after.split('/').next()?.split('?').next()?.trim();
        (!host.is_empty()).then(|| host.to_string())
    };
    if let Some(rest) = trimmed.strip_prefix("/meet")
        && (rest.is_empty() || rest.starts_with(char::is_whitespace))
    {
        let rest = rest.trim();
        let mut parts = rest.splitn(2, char::is_whitespace);
        let first = parts.next().unwrap_or_default().trim();
        let tail = parts.next().unwrap_or_default().trim();
        if first.starts_with("https://") {
            let prov = detect_provider(first);
            let title = if tail.is_empty() {
                prov.replace('_', " ")
            } else {
                tail.to_string()
            };
            return Some(oarchat_protocol::models::MeetingCardDto {
                url: first.to_string(),
                title,
                provider: prov.to_string(),
                host_name: extract_host(first),
            });
        }
    }
    // Also detect server-normalized two-line meeting fallback text: "<title>\nhttps://..."
    let mut lines = trimmed.lines();
    let first_line = lines.next()?.trim();
    let second_line = lines.next()?.trim();
    if lines.next().is_none() && second_line.starts_with("https://") {
        let prov = detect_provider(second_line);
        if prov != "custom" {
            return Some(oarchat_protocol::models::MeetingCardDto {
                url: second_line.to_string(),
                title: first_line.to_string(),
                provider: prov.to_string(),
                host_name: extract_host(second_line),
            });
        }
    }
    None
}

fn render_meeting_card_view(
    store: ClientStore,
    stable_key: Uuid,
    card: &oarchat_protocol::models::MeetingCardDto,
    touch: bool,
) -> View {
    use crate::stream_cards::{
        ShareCardTone, extract_https_url_host, share_card_footer, share_card_footer_link,
        share_card_shell, share_card_status_pill,
    };

    if !card.url.starts_with("https://") {
        return view();
    }
    let prov_key = match card.provider.as_str() {
        "google_meet" => "meetingCardProviderGoogleMeet",
        "zoom" => "meetingCardProviderZoom",
        "teams" => "meetingCardProviderTeams",
        "jitsi" => "meetingCardProviderJitsi",
        _ => "meetingCardProviderCustom",
    };
    let host_raw = card
        .host_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let domain = extract_https_url_host(&card.url);
    let mut meta_parts = Vec::new();
    if let Some(host) = host_raw {
        meta_parts.push(store.tr_args("meetingCardHostedBy", &[("host", host)]));
    }
    if let Some(dom) = domain {
        meta_parts.push(dom);
    }
    let footer_meta = meta_parts.join(" · ");
    let url_open = card.url.clone();

    let header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(
            ui_row(7.0)
                .items_center()
                .flex_1()
                .min_w(px(0.0))
                .child(tide_icon(I::Video, 15.0, P::accent()))
                .child(
                    ui_txt(
                        card.title.clone(),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .line_height(px(20.0))
                    .truncate(),
                ),
        )
        .child(share_card_status_pill(
            store.tr(prov_key),
            ShareCardTone::Accent,
            None,
            false,
        ));

    let join_link = share_card_footer_link(
        &format!("meeting-card-join-{stable_key}"),
        store.tr("meetingCardJoinBtn"),
        ShareCardTone::Accent,
        touch,
        move || {
            store.open_safe_external_url(&url_open);
        },
    );

    let body = ui_col(9.0)
        .child(header)
        .child(share_card_footer(footer_meta, join_link));

    share_card_shell(
        &format!("meeting-card-{stable_key}"),
        ShareCardTone::Accent,
        if touch { 600.0 } else { 440.0 },
        body,
    )
}

pub(crate) fn render_meeting_card_el(
    store: ClientStore,
    stable_key: Uuid,
    body: &str,
    touch: bool,
) -> impl IntoElement {
    let text_card = extract_meeting_card_from_text(body);
    let has_text_card = text_card.is_some();
    when(
        move || {
            has_text_card
                || (store.has_any_meeting_cards_memo.get()
                    && store.meeting_cards.with(|m| m.contains_key(&stable_key)))
        },
        move || {
            let fallback = text_card.clone();
            dynamic(move || {
                let card = store
                    .meeting_cards
                    .with(|m| m.get(&stable_key).cloned())
                    .or_else(|| fallback.clone());
                match card {
                    Some(ref c) => render_meeting_card_view(store, stable_key, c, touch),
                    None => view(),
                }
            })
        },
    )
}

#[derive(Clone, Copy)]
struct InlineStyle {
    font_size: f32,
    line_height: f32,
    tracking_px: f32,
    tabular_nums: bool,
    bold: bool,
    italic: bool,
    strike: bool,
    muted: bool,
    selectable: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MentionKind {
    Emphasized,
    Member,
}

#[derive(Clone)]
struct BlockCounters {
    tasks: usize,
    spoilers: usize,
    details: usize,
    math: usize,
    code_cards: usize,
    allow_select: bool,
}

impl BlockCounters {
    fn new(allow_select: bool) -> Self {
        Self {
            tasks: 0,
            spoilers: 0,
            details: 0,
            math: 0,
            code_cards: 0,
            allow_select,
        }
    }
}

const MAX_RENDER_DEPTH: usize = 24;

fn flatten_inlines_plain_iter(nodes: &[InlineNode], out: &mut String) {
    let mut stack: Vec<&InlineNode> = Vec::with_capacity(nodes.len());
    for n in nodes.iter().rev() {
        stack.push(n);
    }
    while let Some(node) = stack.pop() {
        match node {
            InlineNode::Text(s) | InlineNode::Code(s) | InlineNode::Math(s) => out.push_str(s),
            InlineNode::Strong(v)
            | InlineNode::Emphasis(v)
            | InlineNode::Strikethrough(v)
            | InlineNode::Spoiler(v)
            | InlineNode::Link { label: v, .. } => {
                for child in v.iter().rev() {
                    stack.push(child);
                }
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => out.push('\n'),
        }
    }
}

fn flatten_blocks_plain_iter(blocks: &[MarkdownBlock]) -> String {
    let mut out = String::new();
    let mut stack: Vec<&MarkdownBlock> = Vec::with_capacity(blocks.len());
    for b in blocks.iter().rev() {
        stack.push(b);
    }
    while let Some(blk) = stack.pop() {
        match blk {
            MarkdownBlock::Paragraph(inl) | MarkdownBlock::Heading { inlines: inl, .. } => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                flatten_inlines_plain_iter(inl, &mut out);
            }
            MarkdownBlock::BlockQuote(inner) | MarkdownBlock::Callout { blocks: inner, .. } => {
                for b in inner.iter().rev() {
                    stack.push(b);
                }
            }
            MarkdownBlock::Details {
                summary,
                blocks: inner,
            } => {
                if !summary.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(summary);
                }
                for b in inner.iter().rev() {
                    stack.push(b);
                }
            }
            MarkdownBlock::List { items, .. } => {
                for item in items.iter().rev() {
                    for b in item.blocks.iter().rev() {
                        stack.push(b);
                    }
                }
            }
            MarkdownBlock::MathBlock(t) | MarkdownBlock::CodeCard { code: t, .. } => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(t);
            }
            MarkdownBlock::Table(td) => {
                for row in std::iter::once(&td.headers).chain(td.rows.iter()) {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    for (ci, cell) in row.iter().enumerate() {
                        if ci > 0 {
                            out.push_str(" | ");
                        }
                        flatten_inlines_plain_iter(cell, &mut out);
                    }
                }
            }
            MarkdownBlock::ThematicBreak => {}
        }
    }
    out
}

fn advance_inline_counters(inlines: &[InlineNode], ctrs: &mut BlockCounters, depth: usize) {
    if depth >= MAX_RENDER_DEPTH {
        return;
    }
    for node in inlines {
        match node {
            InlineNode::Strong(v) | InlineNode::Emphasis(v) | InlineNode::Strikethrough(v) => {
                advance_inline_counters(v, ctrs, depth + 1)
            }
            InlineNode::Spoiler(v) => {
                ctrs.spoilers += 1;
                advance_inline_counters(v, ctrs, depth + 1);
            }
            InlineNode::Link { label, .. } => advance_inline_counters(label, ctrs, depth + 1),
            _ => {}
        }
    }
}

fn advance_block_counters(blocks: &[MarkdownBlock], ctrs: &mut BlockCounters, depth: usize) {
    if depth >= MAX_RENDER_DEPTH {
        return;
    }
    for blk in blocks {
        match blk {
            MarkdownBlock::Paragraph(inl) | MarkdownBlock::Heading { inlines: inl, .. } => {
                advance_inline_counters(inl, ctrs, 0);
            }
            MarkdownBlock::BlockQuote(inner) | MarkdownBlock::Callout { blocks: inner, .. } => {
                advance_block_counters(inner, ctrs, depth + 1);
            }
            MarkdownBlock::Details { blocks: inner, .. } => {
                ctrs.details += 1;
                advance_block_counters(inner, ctrs, depth + 1);
            }
            MarkdownBlock::MathBlock(_) => ctrs.math += 1,
            MarkdownBlock::List { items, .. } => {
                for item in items {
                    if item.checked.is_some() {
                        ctrs.tasks += 1;
                    }
                    advance_block_counters(&item.blocks, ctrs, depth + 1);
                }
            }
            MarkdownBlock::Table(td) => {
                for cell in &td.headers {
                    advance_inline_counters(cell, ctrs, 0);
                }
                for row in &td.rows {
                    for cell in row {
                        advance_inline_counters(cell, ctrs, 0);
                    }
                }
            }
            MarkdownBlock::CodeCard { .. } => ctrs.code_cards += 1,
            MarkdownBlock::ThematicBreak => {}
        }
    }
}

#[derive(Clone)]
struct MentionContext {
    index: Arc<crate::state::MentionNameIndex>,
}

impl MentionContext {
    fn empty() -> Self {
        static EMPTY: OnceLock<Arc<crate::state::MentionNameIndex>> = OnceLock::new();
        Self {
            index: Arc::clone(
                EMPTY.get_or_init(|| Arc::new(crate::state::MentionNameIndex::default())),
            ),
        }
    }
    fn from_store(s: ClientStore) -> Self {
        Self {
            index: s.mention_names_memo.get(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InitialScrollTarget {
    ExplicitJump(Option<usize>),
    FirstUnread(usize),
    SavedAnchor(usize),
    Bottom,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ChatBottomFollowState {
    pub(crate) scope: Uuid,
    pub(crate) last_dist: f32,
    pub(crate) last_offset_y: f32,
    pub(crate) last_content_h: f32,
    pub(crate) last_viewport_h: f32,
    pub(crate) last_layout_h: f32,
    pub(crate) has_scroll_sample: bool,
    pub(crate) opened_non_bottom: bool,
    pub(crate) user_scrolled_up: bool,
    pub(crate) user_dragging: bool,
    pub(crate) stick_active: bool,
    pub(crate) entry_stick: bool,
    pub(crate) stick_gen: u64,
    pub(crate) stick_resnaps: u8,
    pub(crate) stick_max_resnaps: u8,
    pub(crate) stick_tail: Option<(usize, Uuid)>,
}

impl ChatBottomFollowState {
    pub(crate) fn new(scope: Uuid, opened_non_bottom: bool) -> Self {
        Self {
            scope,
            last_dist: 0.0,
            last_offset_y: 0.0,
            last_content_h: 0.0,
            last_viewport_h: 0.0,
            last_layout_h: 0.0,
            has_scroll_sample: false,
            opened_non_bottom,
            user_scrolled_up: false,
            user_dragging: false,
            stick_active: false,
            entry_stick: false,
            stick_gen: 0,
            stick_resnaps: 0,
            stick_max_resnaps: 4,
            stick_tail: None,
        }
    }

    pub(crate) fn reset_for_scope(&mut self, scope: Uuid, opened_non_bottom: bool) {
        self.scope = scope;
        self.last_dist = 0.0;
        self.last_offset_y = 0.0;
        self.last_content_h = 0.0;
        self.last_viewport_h = 0.0;
        self.has_scroll_sample = false;
        self.opened_non_bottom = opened_non_bottom;
        self.user_scrolled_up = false;
        self.user_dragging = false;
        self.cancel_stick();
    }

    pub(crate) fn mark_non_bottom(&mut self) {
        self.opened_non_bottom = true;
        self.cancel_stick();
    }

    pub(crate) fn cancel_stick(&mut self) {
        self.stick_active = false;
        self.entry_stick = false;
        self.stick_resnaps = 0;
        self.stick_tail = None;
        self.stick_gen = self.stick_gen.wrapping_add(1);
    }

    pub(crate) fn expire_stick(&mut self, stick_gen: u64) {
        if self.stick_gen == stick_gen {
            self.stick_active = false;
            self.entry_stick = false;
            self.stick_resnaps = 0;
            self.stick_tail = None;
        }
    }

    /// Arms a temporary channel-entry bottom-stick window so asynchronous row measurements
    /// (markdown parsing, image/link-preview cards, late server reconciliation, or mobile
    /// pinned-strip viewport shrinks) keep the stream locked cleanly at the newest message.
    /// Immediately yields to the user on drag start or intentional upward scroll.
    pub(crate) fn begin_initial_bottom_stick(
        &mut self,
        scope: Uuid,
        current_tail: Option<(usize, Uuid)>,
    ) -> u64 {
        if self.scope != scope {
            self.scope = scope;
            self.last_dist = 0.0;
            self.last_offset_y = 0.0;
            self.last_content_h = 0.0;
            self.last_viewport_h = 0.0;
            self.has_scroll_sample = false;
        }
        self.opened_non_bottom = false;
        self.user_scrolled_up = false;
        self.user_dragging = false;
        self.stick_active = true;
        self.entry_stick = true;
        self.stick_resnaps = 0;
        self.stick_max_resnaps = 16;
        self.stick_tail = current_tail;
        self.stick_gen = self.stick_gen.wrapping_add(1);
        self.stick_gen
    }

    pub(crate) fn begin_scroll_to_bottom(
        &mut self,
        scope: Uuid,
        prefer_animate: bool,
        reduce_motion: bool,
        current_tail: Option<(usize, Uuid)>,
    ) -> (bool, u64) {
        if self.scope != scope {
            self.scope = scope;
            self.last_dist = 0.0;
            self.last_offset_y = 0.0;
            self.last_content_h = 0.0;
            self.last_viewport_h = 0.0;
            self.has_scroll_sample = false;
        }
        let should_animate =
            (prefer_animate || self.last_dist > 80.0 || self.opened_non_bottom) && !reduce_motion;
        self.opened_non_bottom = false;
        self.user_scrolled_up = false;
        self.user_dragging = false;
        self.stick_active = true;
        self.entry_stick = false;
        self.stick_resnaps = 0;
        self.stick_max_resnaps = 4;
        self.stick_tail = current_tail;
        self.stick_gen = self.stick_gen.wrapping_add(1);
        (should_animate, self.stick_gen)
    }

    pub(crate) fn on_drag_start(&mut self) {
        self.user_dragging = true;
        self.cancel_stick();
    }

    /// Cancels bottom-stick immediately when the user wheels or pages upward,
    /// because discrete mouse wheels never fire `on_scroll_drag_start` and
    /// concurrent async row measurements during channel entry must never yank
    /// the stream back down against user intent.
    pub(crate) fn on_user_wheel_up(&mut self) {
        self.user_scrolled_up = true;
        self.cancel_stick();
    }

    /// Computes the clamped target scroll Y offset for a desktop `PageUp`
    /// (`direction < 0`) or `PageDown` (`direction > 0`) jump (~80% viewport),
    /// yielding bottom-stick immediately on upward page jumps.
    pub(crate) fn target_offset_for_page_scroll(
        &mut self,
        scope: Uuid,
        direction: i8,
    ) -> Option<f32> {
        if self.scope != scope || direction == 0 {
            return None;
        }
        let vp_h = if self.last_viewport_h > 1.0 {
            self.last_viewport_h
        } else {
            self.last_layout_h
        };
        if !vp_h.is_finite() || vp_h <= 1.0 {
            return None;
        }
        let max_y = (self.last_content_h - vp_h).max(0.0);
        if max_y <= 1.0 {
            return None;
        }
        let base_y = if self.has_scroll_sample {
            self.last_offset_y
        } else if self.opened_non_bottom {
            0.0
        } else {
            max_y
        };
        let step = (vp_h * 0.80).clamp(180.0, 720.0);
        let next = (base_y + direction.signum() as f32 * step).clamp(0.0, max_y);
        if (next - base_y).abs() <= 0.5 {
            return None;
        }
        if direction < 0 {
            self.on_user_wheel_up();
        }
        Some(next)
    }

    pub(crate) fn on_drag_end(&mut self) {
        self.user_dragging = false;
    }

    pub(crate) fn is_user_dragging(&self) -> bool {
        self.user_dragging
    }

    /// Updates scroll telemetry and returns `(dist_from_bottom, suppress_scrolled_up_ui)`.
    /// Cancels programmatic stick-to-bottom the instant the user scrolls upward away from
    /// the bottom, while ignoring composer-shrink viewport clamps at `dist <= 16pt`.
    pub(crate) fn on_scroll(&mut self, scope: Uuid, ev: &ScrollEvent) -> (f32, bool) {
        let (dist, suppress, _) = self.on_scroll_with_direction(scope, ev);
        (dist, suppress)
    }

    pub(crate) fn on_scroll_with_direction(
        &mut self,
        scope: Uuid,
        ev: &ScrollEvent,
    ) -> (f32, bool, bool) {
        let dist = (ev.content_size.height.0 - (ev.offset.y.0 + ev.size.height.0)).max(0.0);
        if self.scope != scope {
            self.scope = scope;
            self.has_scroll_sample = false;
            self.user_scrolled_up = false;
            self.cancel_stick();
        }
        let layout_changed = (ev.content_size.height.0 - self.last_content_h).abs() > 1.0
            || (ev.size.height.0 - self.last_viewport_h).abs() > 1.0;
        let moved_up = self.has_scroll_sample
            && ev.offset.y.0 + 4.0 < self.last_offset_y
            && dist > 16.0
            && !(self.entry_stick && !self.user_dragging && layout_changed);
        self.last_dist = dist;
        self.last_offset_y = ev.offset.y.0;
        self.last_content_h = ev.content_size.height.0;
        self.last_viewport_h = ev.size.height.0;
        self.has_scroll_sample = true;
        if moved_up {
            self.user_scrolled_up = true;
            self.cancel_stick();
        } else if dist <= 16.0 {
            self.opened_non_bottom = false;
            self.user_scrolled_up = false;
        }
        (dist, self.stick_active && !self.user_dragging, moved_up)
    }

    /// Returns `true` when the user has genuinely scrolled upward near the top edge of a
    /// scrollable history list and an older-page fetch should start seamlessly before hitting
    /// the ceiling — never firing on initial bottom mount, short unscrollable channels, or
    /// programmatic scroll-to-bottom snaps.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn should_auto_load_older(
        &self,
        scope: Uuid,
        offset_y: f32,
        content_h: f32,
        viewport_h: f32,
        dist: f32,
        suppress_up_ui: bool,
        moved_up: bool,
    ) -> bool {
        if self.scope != scope || suppress_up_ui || self.stick_active {
            return false;
        }
        if !viewport_h.is_finite() || viewport_h <= 0.0 || content_h <= viewport_h + 40.0 {
            return false;
        }
        if dist <= 48.0 {
            return false;
        }
        if !moved_up && !self.user_scrolled_up {
            return false;
        }
        let threshold = (viewport_h * 0.35).clamp(120.0, 280.0);
        offset_y <= threshold
    }

    pub(crate) fn can_auto_load_older_from_last_sample(&self, scope: Uuid) -> bool {
        if !self.has_scroll_sample {
            return false;
        }
        self.should_auto_load_older(
            scope,
            self.last_offset_y,
            self.last_content_h,
            self.last_viewport_h,
            self.last_dist,
            self.stick_active && !self.user_dragging,
            false,
        )
    }

    pub(crate) fn on_scroll_end(&mut self, scope: Uuid) -> bool {
        self.user_dragging = false;
        if self.stick_active
            && self.scope == scope
            && self.last_dist > 8.0
            && self.stick_resnaps < self.stick_max_resnaps
        {
            self.stick_resnaps += 1;
            return true;
        }
        false
    }

    pub(crate) fn on_items_changed(&mut self, scope: Uuid, tail: Option<(usize, Uuid)>) -> bool {
        if self.stick_active
            && self.scope == scope
            && !self.user_dragging
            && self.stick_tail != tail
            && self.stick_resnaps < self.stick_max_resnaps
        {
            self.stick_tail = tail;
            self.stick_resnaps += 1;
            return true;
        }
        false
    }

    /// Follows tail appends both during active stick windows and when resting flush at the
    /// bottom (e.g., slow-network server history reconciliation arriving after local cache
    /// hydration), while strictly respecting any upward scroll, drag, or non-bottom anchor.
    pub(crate) fn should_follow_tail_append(
        &mut self,
        scope: Uuid,
        tail: Option<(usize, Uuid)>,
        allow_resting_tail_follow: bool,
    ) -> bool {
        if self.on_items_changed(scope, tail) {
            return true;
        }
        if self.scope != scope
            || self.user_dragging
            || self.user_scrolled_up
            || self.opened_non_bottom
            || !allow_resting_tail_follow
        {
            self.stick_tail = tail;
            return false;
        }
        let appended_newer = match (self.stick_tail, tail) {
            (Some((old_n, old_k)), Some((new_n, new_k))) => new_n > old_n && new_k != old_k,
            _ => false,
        };
        self.stick_tail = tail;
        appended_newer && self.has_scroll_sample && self.last_dist <= 48.0
    }

    pub(crate) fn on_content_size_change(&mut self, scope: Uuid, new_height: f32) -> bool {
        let changed = if self.entry_stick {
            (new_height - self.last_content_h).abs() > 1.0
        } else {
            new_height > self.last_content_h + 1.0
        };
        self.last_content_h = new_height;
        if changed
            && self.stick_active
            && self.scope == scope
            && !self.user_dragging
            && self.stick_resnaps < self.stick_max_resnaps
        {
            self.stick_resnaps += 1;
            return true;
        }
        false
    }

    /// Re-pins the bottom when the list viewport shrinks (e.g. mobile `pinned_strip`,
    /// workspace lifecycle banner, or multi-line composer mounting above/below the feed)
    /// while sticking or resting at the bottom.
    pub(crate) fn on_viewport_resize(&mut self, scope: Uuid, new_height: f32) -> bool {
        let prev = self.last_layout_h;
        self.last_layout_h = new_height;
        if prev <= 0.5 || new_height <= 0.5 || (new_height - prev).abs() <= 1.0 {
            return false;
        }
        if self.scope != scope
            || self.user_dragging
            || self.user_scrolled_up
            || self.opened_non_bottom
        {
            return false;
        }
        if self.stick_active && self.entry_stick && self.stick_resnaps < self.stick_max_resnaps {
            self.stick_resnaps += 1;
            return true;
        }
        new_height < prev
            && (self.stick_active || (self.has_scroll_sample && self.last_dist <= 48.0))
    }

    pub(crate) fn should_follow_keyboard_open(&self, scope: Uuid, pill_shown: bool) -> bool {
        self.scope == scope
            && !self.user_dragging
            && !pill_shown
            && !self.opened_non_bottom
            && self.last_dist <= 180.0
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum ScrollToBottomScope {
    Channel,
    Thread,
}

fn floating_fab_shadows(is_dark: bool) -> Vec<BoxShadow> {
    TideElevation::floating_bar_shadows(is_dark)
        .iter()
        .copied()
        .map(|spec: BoxShadowSpec| BoxShadow {
            offset_x: px(spec.offset_x),
            offset_y: px(spec.offset_y),
            blur: px(spec.blur_radius),
            spread: px(spec.spread_radius),
            color: nsh_core::Color::from(to_nsh_color(spec.color)),
            inset: false,
        })
        .collect()
}

/// Quiet Precision v5.0 floating scroll-to-bottom control shared by the main channel
/// stream and thread drawer:
/// - **Mobile (touch)**: 38×38pt frosted ceramic orb inside a `>= 44×44pt` touch hit
///   target (`ArrowDown` icon aligned above the composer's `ArrowUp` send button), crowned
///   with a compact Tide Slate numeric counter badge when unread messages sit below.
/// - **Desktop**: 34×34pt frosted ceramic orb with native tooltip when caught up, expanding
///   into a crisp icon-led unread pill (`ArrowDown` + count) only when new messages arrive.
pub(crate) fn render_scroll_to_bottom_fab(
    store: ClientStore,
    test_id: &'static str,
    scope: ScrollToBottomScope,
    unread_sig: Signal<u32>,
    on_jump_btm: impl Fn() + 'static,
) -> View {
    let on_jump = Rc::new(on_jump_btm);
    let touch = store
        .viewport_flags_memo
        .get_untracked()
        .is_touch_or_compact;
    let is_dark = computed(move || match store.theme.get() {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => dark(),
    });
    let (lg_l, lg_d) = (
        LiquidGlassSpec::palette(false),
        LiquidGlassSpec::palette(true),
    );
    let glass_top = adaptive(lg_l.top_tint, lg_d.top_tint);
    let glass_bot = adaptive(lg_l.bottom_tint, lg_d.bottom_tint);
    let glass_border = adaptive(
        TideElevation::floating_bar_border_color(false),
        TideElevation::floating_bar_border_color(true),
    );
    let format_unread = move |n: u32| match scope {
        ScrollToBottomScope::Channel => {
            if n > 99 {
                store.tr("newMessagesPillOverflow")
            } else {
                store.tr_plural("newMessagesPill", n as i64, &[])
            }
        }
        ScrollToBottomScope::Thread => store.tr_plural("threadsNewReplies", n as i64, &[]),
    };
    let a11y_label = move || {
        let n = unread_sig.get();
        if n > 0 {
            format_unread(n)
        } else {
            store.tr("scrollToBottom")
        }
    };
    let (bottom_pt, right_pt) = match (touch, scope) {
        (true, _) => (10.0_f32, 12.0_f32),
        (false, ScrollToBottomScope::Channel) => (14.0_f32, 20.0_f32),
        (false, ScrollToBottomScope::Thread) => (12.0_f32, 14.0_f32),
    };
    let orb_tid = format!("{test_id}-orb");
    let badge_tid = format!("{test_id}-badge");

    let control = if touch {
        let inner = dynamic(move || {
            let shadows = floating_fab_shadows(is_dark.get());
            let orb = view()
                .test_id(&orb_tid)
                .size_full()
                .rounded(px(R::FULL))
                .backdrop_blur(px(16.0))
                .backdrop_material(BackdropMaterial::Thin)
                .bg_linear_to_b()
                .gradient_from(glass_top)
                .gradient_to(glass_bot)
                .border_1()
                .border_color(glass_border)
                .shadow(shadows)
                .items_center()
                .justify_center()
                .child(tide_icon(I::ArrowDown, 17.5, move || {
                    if unread_sig.get() > 0 {
                        P::accent()
                    } else {
                        P::ink2()
                    }
                }));
            let b_tid = badge_tid.clone();
            let badge = when(
                move || unread_sig.get() > 0,
                move || {
                    let count_txt = move || {
                        let n = unread_sig.get();
                        if n > 99 {
                            "99+".to_string()
                        } else {
                            n.to_string()
                        }
                    };
                    view()
                        .absolute()
                        .top(px(-7.0))
                        .left(px(-14.0))
                        .right(px(-14.0))
                        .flex_row()
                        .justify_center()
                        .pointer_events(PointerEvents::None)
                        .child(
                            view()
                                .test_id(&b_tid)
                                .min_w(px(19.0))
                                .h(px(19.0))
                                .px(px(5.5))
                                .rounded(px(R::FULL))
                                .bg(P::brand_surface())
                                .border(px(1.5))
                                .border_color(P::surface())
                                .items_center()
                                .justify_center()
                                .child(
                                    ui_txt(count_txt, 11.0, FontWeight::BOLD, P::on_brand())
                                        .line_height(px(12.0))
                                        .tabular_nums(),
                                ),
                        )
                },
            );
            view()
                .relative()
                .w(px(38.0))
                .h(px(38.0))
                .items_center()
                .justify_center()
                .child(orb)
                .child(badge)
        });
        let cb = Rc::clone(&on_jump);
        ui_pressable(test_id, move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            cb();
        })
        .label(a11y_label)
        .absolute()
        .bottom(px(bottom_pt))
        .right(px(right_pt))
        .z_index(8)
        .min_w(px(44.0))
        .min_h(px(44.0))
        .items_center()
        .justify_center()
        .active(|st| st.scale(0.92).opacity(1.0))
        .child(inner)
    } else {
        let has_unread = computed(move || unread_sig.get() > 0);
        let body = dynamic(move || {
            let shadows = floating_fab_shadows(is_dark.get());
            if has_unread.get() {
                let cb = Rc::clone(&on_jump);
                let lbl = move || format_unread(unread_sig.get().max(1));
                let (bg_c, hov_c, brd_c, fg_c) = match scope {
                    ScrollToBottomScope::Channel => (
                        P::brand_surface(),
                        P::brand_surface_deep(),
                        P::brand_surface(),
                        P::on_brand(),
                    ),
                    ScrollToBottomScope::Thread => (
                        P::accent_soft(),
                        P::accent_soft_hover(),
                        P::accent_border(),
                        P::accent(),
                    ),
                };
                ui_pressable(test_id, move || cb())
                    .key("scroll-fab-pill")
                    .label(a11y_label)
                    .h(px(32.0))
                    .pl(px(10.0))
                    .pr(px(12.0))
                    .rounded(px(R::FULL))
                    .bg(bg_c)
                    .border_1()
                    .border_color(brd_c)
                    .hover(move |st| st.bg(hov_c))
                    .active(|st| st.scale(0.96).opacity(1.0))
                    .shadow(shadows)
                    .flex_row()
                    .items_center()
                    .gap(px(5.5))
                    .child(tide_icon(I::ArrowDown, 13.5, fg_c))
                    .child(
                        ui_txt(lbl, T::CAPTION, FontWeight::SEMIBOLD, fg_c)
                            .line_height(px(16.0))
                            .tabular_nums(),
                    )
            } else {
                let cb = Rc::clone(&on_jump);
                ui_pressable(test_id, move || cb())
                    .key("scroll-fab-orb")
                    .label(move || store.tr("scrollToBottom"))
                    .w(px(34.0))
                    .h(px(34.0))
                    .rounded(px(R::FULL))
                    .backdrop_blur(px(14.0))
                    .backdrop_material(BackdropMaterial::Thin)
                    .bg_linear_to_b()
                    .gradient_from(glass_top)
                    .gradient_to(glass_bot)
                    .border_1()
                    .border_color(glass_border)
                    .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
                    .active(|st| st.scale(0.94).opacity(1.0))
                    .shadow(shadows)
                    .tooltip(oarchat_tooltip(move || {
                        SharedString::from(store.tr("scrollToBottom"))
                    }))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ArrowDown, 15.5, P::ink2()))
            }
        });
        view()
            .absolute()
            .bottom(px(bottom_pt))
            .right(px(right_pt))
            .z_index(8)
            .child(body)
    };
    enter_floating_pill(control, store.viewport.get_untracked().reduce_motion)
}

/// Quiet Precision v5.0 scroll-activated floating date capsule (Telegram / Slack
/// pattern): gently reveals the topmost visible day while actively scrolling
/// through multi-day history and auto-fades out once scrolling settles.
/// Completely unmounted at rest so static surfaces remain visually serene.
fn render_floating_date_pill(
    store: ClientStore,
    visible: Signal<bool>,
    label: Signal<Option<String>>,
) -> impl IntoElement {
    let is_dark = computed(move || match store.theme.get() {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::System => dark(),
    });
    let (lg_l, lg_d) = (
        LiquidGlassSpec::palette(false),
        LiquidGlassSpec::palette(true),
    );
    let glass_top = adaptive(lg_l.top_tint, lg_d.top_tint);
    let glass_bot = adaptive(lg_l.bottom_tint, lg_d.bottom_tint);
    let glass_border = adaptive(
        TideElevation::floating_bar_border_color(false),
        TideElevation::floating_bar_border_color(true),
    );
    when(
        move || visible.get() && label.with(|l| l.as_deref().is_some_and(|s| !s.is_empty())),
        move || {
            let rm = store.viewport.get_untracked().reduce_motion;
            let pill = dynamic(move || {
                let shadows = floating_fab_shadows(is_dark.get());
                view()
                    .test_id("message-stream-floating-date-pill")
                    .px(px(11.0))
                    .py(px(4.0))
                    .rounded(px(R::FULL))
                    .backdrop_blur(px(14.0))
                    .backdrop_material(BackdropMaterial::Thin)
                    .bg_linear_to_b()
                    .gradient_from(glass_top)
                    .gradient_to(glass_bot)
                    .border_1()
                    .border_color(glass_border)
                    .shadow(shadows)
                    .child(
                        ui_txt(
                            move || label.get().unwrap_or_default(),
                            T::MICRO,
                            FontWeight::MEDIUM,
                            P::ink2(),
                        )
                        .line_height(px(14.0))
                        .tabular_nums(),
                    )
            });
            view()
                .absolute()
                .top(px(10.0))
                .left_0()
                .right_0()
                .z_index(7)
                .flex_row()
                .justify_center()
                .pointer_events(PointerEvents::None)
                .child(enter_floating_pill(view().child(pill), rm))
        },
    )
}

pub(crate) fn schedule_stick_expiry(
    owner: nsh_core::prelude::Owner,
    state: Stored<ChatBottomFollowState>,
    stick_gen: u64,
    animated: bool,
) {
    let ms = if animated { 600 } else { 360 };
    owner.run(|| {
        drop(nsh_core::prelude::spawn(async move {
            nsh_core::prelude::timer(std::time::Duration::from_millis(ms)).await;
            let _ = state.try_with(|st| st.expire_stick(stick_gen));
        }));
    });
}

fn schedule_entry_stick_expiry(
    owner: nsh_core::prelude::Owner,
    state: Stored<ChatBottomFollowState>,
    stick_gen: u64,
) {
    owner.run(|| {
        drop(nsh_core::prelude::spawn(async move {
            nsh_core::prelude::timer(std::time::Duration::from_millis(850)).await;
            let _ = state.try_with(|st| st.expire_stick(stick_gen));
        }));
    });
}

macro_rules! ms_fns {
    ($($(#[$m:meta])* $vis:vis fn $n:ident($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => {
        $($(#[$m])* $vis fn $n($($a)*) $(-> $r)? { $b })*
    };
}

ms_fns! {
    fn build_cached_md(body: &str) -> CachedMarkdownEntry => CachedMarkdownEntry {
        content: Arc::new(parse_message(body)),
        preview_urls: Arc::new(crate::link_preview::extract_preview_urls(
            body,
            crate::link_preview::MAX_MESSAGE_LINK_PREVIEWS,
        )),
    };
    fn copy_with_toast(s: ClientStore, txt: String, ok_msg: String) => {
        s.copy_text_with_toast(txt, ok_msg);
    };
    fn flatten_cached_markdown_plain(
        parsed: &oarchat_markdown::ParsedMessageContent,
        raw: &str,
    ) -> String => {
        if parsed.jumbo_emoji.is_some() {
            return raw.trim().to_string();
        }
        enum Work<'a> {
            Block {
                block: &'a MarkdownBlock,
                sep: Option<&'static str>,
            },
            Str(&'a str),
            Static(&'static str),
        }
        let mut out = String::with_capacity(raw.len());
        let mut stack: Vec<Work<'_>> = Vec::with_capacity(parsed.blocks.len());
        for (idx, blk) in parsed.blocks.iter().enumerate().rev() {
            stack.push(Work::Block {
                block: blk,
                sep: (idx > 0).then_some("\n\n"),
            });
        }
        while let Some(work) = stack.pop() {
            match work {
                Work::Str(s) => out.push_str(s),
                Work::Static(s) => out.push_str(s),
                Work::Block { block, sep } => {
                    if let Some(sep) = sep
                        && !out.is_empty()
                        && !out.ends_with('\n')
                    {
                        out.push_str(sep);
                    }
                    match block {
                        MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. } => {
                            out.push_str(&oarchat_markdown::inline_nodes_to_plain_text(inlines));
                        }
                        MarkdownBlock::CodeCard { code, .. } => out.push_str(code),
                        MarkdownBlock::MathBlock(tex) => {
                            out.push_str(&oarchat_markdown::format_latex_display(tex));
                        }
                        MarkdownBlock::BlockQuote(inner) => {
                            for (idx, blk) in inner.iter().enumerate().rev() {
                                stack.push(Work::Block {
                                    block: blk,
                                    sep: (idx > 0).then_some("\n\n"),
                                });
                            }
                        }
                        MarkdownBlock::Callout { title, blocks, .. } => {
                            for (idx, blk) in blocks.iter().enumerate().rev() {
                                stack.push(Work::Block {
                                    block: blk,
                                    sep: (idx > 0).then_some("\n\n"),
                                });
                            }
                            if let Some(t) = title {
                                if !blocks.is_empty() {
                                    stack.push(Work::Static("\n"));
                                }
                                stack.push(Work::Str(t));
                            }
                        }
                        MarkdownBlock::Details { summary, blocks } => {
                            for (idx, blk) in blocks.iter().enumerate().rev() {
                                stack.push(Work::Block {
                                    block: blk,
                                    sep: (idx > 0).then_some("\n\n"),
                                });
                            }
                            if !summary.is_empty() {
                                if !blocks.is_empty() {
                                    stack.push(Work::Static("\n"));
                                }
                                stack.push(Work::Str(summary));
                            }
                        }
                        MarkdownBlock::List { items, .. } => {
                            for (i, item) in items.iter().enumerate().rev() {
                                for (bi, blk) in item.blocks.iter().enumerate().rev() {
                                    stack.push(Work::Block {
                                        block: blk,
                                        sep: (bi > 0).then_some("\n\n"),
                                    });
                                }
                                if let Some(checked) = item.checked {
                                    stack.push(Work::Static(if checked { "[x] " } else { "[ ] " }));
                                }
                                if i > 0 {
                                    stack.push(Work::Static("\n"));
                                }
                            }
                        }
                        MarkdownBlock::Table(td) => {
                            if !td.headers.is_empty() {
                                for (ci, c) in td.headers.iter().enumerate() {
                                    if ci > 0 {
                                        out.push('\t');
                                    }
                                    out.push_str(&oarchat_markdown::inline_nodes_to_plain_text(c));
                                }
                                if !td.rows.is_empty() {
                                    out.push('\n');
                                }
                            }
                            for (ri, r) in td.rows.iter().enumerate() {
                                if ri > 0 {
                                    out.push('\n');
                                }
                                for (ci, c) in r.iter().enumerate() {
                                    if ci > 0 {
                                        out.push('\t');
                                    }
                                    out.push_str(&oarchat_markdown::inline_nodes_to_plain_text(c));
                                }
                            }
                        }
                        MarkdownBlock::ThematicBreak => {}
                    }
                }
            }
        }
        out.trim_end().to_string()
    };
    pub(crate) fn copy_message_plain_text(store: ClientStore, raw_body: String, ok_msg: String) => {
        if raw_body.trim().is_empty() {
            copy_with_toast(store, raw_body, ok_msg);
            return;
        }
        let has_md_syntax = raw_body.as_bytes().iter().any(|b| {
            matches!(
                b,
                b'*' | b'_'
                    | b'~'
                    | b'`'
                    | b'['
                    | b'#'
                    | b'>'
                    | b'\\'
                    | b'|'
                    | b'<'
                    | b'-'
                    | b'+'
                    | b'$'
                    | b'.'
                    | b'='
                    | b'&'
            )
        });
        if !has_md_syntax {
            copy_with_toast(store, raw_body.trim_end().to_string(), ok_msg);
            return;
        }
        let key = ClientStore::markdown_content_key(&raw_body);
        if let Some(entry) = store.parsed_markdown_cache.get_untracked(&key) {
            let plain = flatten_cached_markdown_plain(&entry.content, &raw_body);
            let copied = if plain.trim().is_empty() {
                raw_body
            } else {
                plain
            };
            copy_with_toast(store, copied, ok_msg);
            return;
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            crate::live_api::spawn_app(async move {
                let bg_raw = raw_body.clone();
                let plain = nsh_core::prelude::blocking(move || {
                    oarchat_markdown::plain_text_from_markdown(&bg_raw)
                })
                .await
                .unwrap_or_default();
                let copied = if plain.trim().is_empty() {
                    raw_body
                } else {
                    plain
                };
                copy_with_toast(store, copied, ok_msg);
            });
        }
        #[cfg(target_arch = "wasm32")]
        {
            let plain = crate::mentions_view::strip_markdown_fast(&raw_body);
            let copied = if plain.trim().is_empty() {
                raw_body
            } else {
                plain
            };
            copy_with_toast(store, copied, ok_msg);
        }
    };
    fn open_safe_link(s: ClientStore, url: String) => {
        s.open_safe_external_url(&url);
    };
    fn open_emoji_for_msg_at(s: ClientStore, mid: Uuid, anchor: ReactionPickerAnchor) => {
        let touch_or_compact = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
        if touch_or_compact {
            batch(|| {
                s.composer_emoji_open.set(false);
                s.thread_emoji_open.set(false);
                s.emoji_picker_for_thread.set(false);
                s.emoji_picker_for_status.set(false);
                s.reaction_picker_anchor.set(ReactionPickerAnchor::None);
                s.emoji_target_message_id.set(Some(mid));
                s.emoji_search_query.set(String::new());
                s.emoji_category.set(0);
                s.overlay.set(Some(ActiveOverlay::EmojiPicker));
            });
            return;
        }
        let already_same = s.emoji_target_message_id.get_untracked() == Some(mid)
            && s.reaction_picker_anchor.get_untracked() == anchor;
        if already_same {
            s.dismiss_anchored_reaction_picker();
            return;
        }
        batch(|| {
            s.composer_emoji_open.set(false);
            s.thread_emoji_open.set(false);
            s.emoji_picker_for_thread.set(false);
            s.emoji_picker_for_status.set(false);
            s.hover_menu_open.set(false);
            s.context_menu_message_id.set(None);
            if s.overlay.get_untracked() == Some(ActiveOverlay::EmojiPicker) {
                s.overlay.set(None);
            }
            s.emoji_target_message_id.set(Some(mid));
            s.reaction_picker_anchor.set(anchor);
            s.emoji_search_query.set(String::new());
            s.emoji_category.set(0);
        });
    };
    pub(crate) fn schedule_markdown_parse(store: ClientStore, unparsed: Vec<((u64, u64), String)>) => {
        schedule_markdown_parse_ext(store, unparsed, false, None);
    };
    pub(crate) fn schedule_notebook_markdown_parse(
        store: ClientStore,
        note_id: Uuid,
        unparsed: Vec<((u64, u64), String)>,
    ) => {
        schedule_markdown_parse_ext(store, unparsed, false, Some(note_id));
    };
    pub(crate) fn schedule_markdown_parse_and_unfurl(
        store: ClientStore,
        unparsed: Vec<((u64, u64), String)>,
        unfurl_links: bool,
    ) => {
        schedule_markdown_parse_ext(store, unparsed, unfurl_links, None);
    };
    fn schedule_markdown_parse_ext(
        store: ClientStore,
        unparsed: Vec<((u64, u64), String)>,
        unfurl_links: bool,
        require_notebook_note_id: Option<Uuid>,
    ) => {
        if unparsed.is_empty() { return; }
        let sgen = store.session_generation.get_untracked();
        let evict_gen = store.notebook.current_md_evict_gen();
        let is_notebook_still_readable = move || {
            let Some(nid) = require_notebook_note_id else {
                return true;
            };
            store.session_generation.get_untracked() == sgen
                && store.notebook.current_md_evict_gen() == evict_gen
                && store.notebook.is_unlocked_untracked()
                && store.notebook.notes.with_untracked(|all| {
                    all.iter()
                        .find(|n| n.id == nid)
                        .is_some_and(|n| !n.is_locked_hidden())
                })
        };
        let record_batch_keys = move |batch: &[((u64, u64), crate::state::CachedMarkdownEntry)]| {
            if let Some(nid) = require_notebook_note_id {
                for (k, _) in batch {
                    store.notebook.record_notebook_md_cache_key(nid, *k);
                }
            }
        };
        crate::live_api::spawn_app(async move {
            #[cfg(not(target_arch = "wasm32"))]
            {
                let batch = blocking(move || unparsed.into_iter().map(|(k, b)| (k, build_cached_md(&b))).collect::<Vec<_>>())
                    .await.unwrap_or_default();
                if !is_notebook_still_readable() {
                    return;
                }
                let urls: Vec<String> = if unfurl_links {
                    batch.iter().flat_map(|(_, e)| e.preview_urls.iter().cloned()).collect()
                } else {
                    Vec::new()
                };
                record_batch_keys(&batch);
                store.insert_parsed_markdown_batch(batch);
                for u in urls {
                    crate::live_api_ext::unfurl_link(store, u);
                }
            }
            #[cfg(target_arch = "wasm32")]
            {
                let perf = web_sys::window().and_then(|w| w.performance());
                let mut t0 = perf.as_ref().map_or(0.0, |p| p.now());
                let mut out = Vec::with_capacity(8);
                for (k, b) in unparsed {
                    if !is_notebook_still_readable() {
                        return;
                    }
                    out.push((k, build_cached_md(&b)));
                    // Keep incremental parse slices <= 1.5ms so 240Hz (4.167ms)
                    // frames retain >= 2.6ms headroom for layout, composite, and paint.
                    if perf.as_ref().map_or(2.0, |p| p.now() - t0) >= 1.5 {
                        let urls: Vec<String> = if unfurl_links {
                            out.iter().flat_map(|(_, e)| e.preview_urls.iter().cloned()).collect()
                        } else {
                            Vec::new()
                        };
                        record_batch_keys(&out);
                        store.insert_parsed_markdown_batch(std::mem::take(&mut out));
                        for u in urls {
                            crate::live_api_ext::unfurl_link(store, u);
                        }
                        next_frame().await;
                        t0 = perf.as_ref().map_or(0.0, |p| p.now());
                    }
                }
                if !out.is_empty() {
                    if !is_notebook_still_readable() {
                        return;
                    }
                    let urls: Vec<String> = if unfurl_links {
                        out.iter().flat_map(|(_, e)| e.preview_urls.iter().cloned()).collect()
                    } else {
                        Vec::new()
                    };
                    record_batch_keys(&out);
                    store.insert_parsed_markdown_batch(out);
                    for u in urls {
                        crate::live_api_ext::unfurl_link(store, u);
                    }
                }
            }
        });
    };
    pub(crate) fn prewarm_markdown_draft(store: ClientStore, raw: &str) => {
        let trimmed = raw.trim();
        if trimmed.is_empty() || trimmed.len() > 16 * 1024 {
            return;
        }
        let body = oarchat_markdown::close_unclosed_code_block_if_needed(trimmed);
        let key = ClientStore::markdown_content_key(&body);
        if !store.parsed_markdown_cache.contains_key_untracked(&key) {
            schedule_markdown_parse(store, vec![(key, body)]);
        }
    };
    pub(crate) fn bind_debounced_draft_prewarm(store: ClientStore, draft: Signal<String>) => {
        let owner = nsh_core::prelude::Owner::current();
        let state: Stored<(u64, bool)> = stored((0, false));
        effect(move || {
            let non_empty_in_bounds = draft.with(|text| {
                let trimmed = text.trim();
                !trimmed.is_empty() && text.len() <= 16 * 1024
            });
            let should_spawn = state.with(|(seq, running)| {
                *seq = seq.wrapping_add(1);
                if non_empty_in_bounds && !*running {
                    *running = true;
                    true
                } else {
                    false
                }
            });
            if should_spawn {
                owner.run(|| {
                    drop(nsh_core::prelude::spawn(async move {
                        loop {
                            let Some(my_seq) = state.try_with(|(seq, _)| *seq) else {
                                return;
                            };
                            nsh_core::prelude::timer(std::time::Duration::from_millis(220)).await;
                            let settled = state.try_with(|(cur, running)| {
                                if *cur != my_seq {
                                    false
                                } else {
                                    *running = false;
                                    true
                                }
                            });
                            match settled {
                                Some(true) => {
                                    let text = draft.get_untracked();
                                    prewarm_markdown_draft(store, &text);
                                    return;
                                }
                                Some(false) => continue,
                                None => return,
                            }
                        }
                    }));
                });
            }
        });
    };
    pub(crate) fn entry_supports_inline_edited(
        entry: &CachedMarkdownEntry,
        body: &str,
        has_no_atts: bool,
    ) -> bool => {
        if body.trim().is_empty() {
            return false;
        }
        if has_no_atts
            && crate::link_preview::is_standalone_single_url_message(body, &entry.preview_urls)
        {
            return false;
        }
        entry.content.jumbo_emoji.is_none()
            && matches!(
                entry.content.blocks.last(),
                Some(MarkdownBlock::Paragraph(inlines)) if !inlines.is_empty()
            )
    };
    pub(crate) fn format_edited_tooltip(
        store: ClientStore,
        edited_at: Option<chrono::DateTime<chrono::Utc>>,
    ) -> String => {
        let loc = store.locale.get();
        match edited_at {
            Some(dt) => {
                let formatted = oarchat_i18n::formatters::format_search_timestamp(
                    loc,
                    dt,
                    chrono::Utc::now(),
                    false,
                );
                oarchat_i18n::t_args(loc, "editedAtTooltip", &[("time", &formatted)])
            }
            None => oarchat_i18n::t(loc, "edited").to_string(),
        }
    };
    pub(crate) fn render_edited_indicator(
        store: ClientStore,
        msg_id: Uuid,
        edited_at: Option<chrono::DateTime<chrono::Utc>>,
        text_scale: f32,
        touch: bool,
        inline_trailing: bool,
    ) -> View => {
        let font_sz = T::scaled(11.0, text_scale);
        let lh_sz = T::scaled_line_height(15.0, text_scale);
        let icon_sz = T::scaled(10.0, text_scale);
        let mut el = ui_row(3.0)
            .test_id(&format!("msg-edited-{msg_id}"))
            .flex_shrink_0()
            .select_none()
            .child(tide_icon(I::Edit, icon_sz, P::ink4()))
            .child(
                text(store.t("edited"))
                    .text_size(px(font_sz))
                    .line_height(px(lh_sz))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(P::ink3())
                    .select_none(),
            );
        if inline_trailing {
            el = el.pl(px(5.0));
        }
        if !touch {
            el = el
                .hover(|st| st.opacity(0.76))
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(format_edited_tooltip(store, edited_at))
                }));
        }
        el
    };
    pub(crate) fn render_compact_edited_tag(
        store: ClientStore,
        test_id: &str,
        edited_at: Option<chrono::DateTime<chrono::Utc>>,
        text_scale: f32,
        touch: bool,
    ) -> View => {
        let font_sz = T::scaled(10.5, text_scale);
        let lh_sz = T::scaled_line_height(14.0, text_scale);
        let icon_sz = T::scaled(9.5, text_scale);
        let mut el = ui_row(2.5)
            .test_id(test_id)
            .flex_shrink_0()
            .select_none()
            .child(tide_icon(I::Edit, icon_sz, P::ink4()))
            .child(
                text(store.t("edited"))
                    .text_size(px(font_sz))
                    .line_height(px(lh_sz))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(P::ink3())
                    .select_none(),
            );
        if !touch {
            el = el
                .hover(|st| st.opacity(0.76))
                .tooltip(oarchat_tooltip(move || {
                    SharedString::from(format_edited_tooltip(store, edited_at))
                }));
        }
        el
    };
    #[allow(clippy::too_many_arguments)]
    fn render_cached_markdown_entry_with_suffix(
        store: ClientStore, msg_id: Uuid, body: &str, entry: &CachedMarkdownEntry,
        body_size: f32, body_lh: f32, text_scale: f32, has_at: bool,
        can_toggle_tasks: bool, allow_select: bool, hover_gate: Option<StreamHoverGate>,
        trailing_suffix: Option<View>,
    ) -> View => {
        if let Some(ref j) = entry.content.jumbo_emoji {
            let pt = j.resolve_font_size(body_size, text_scale);
            let t = text(body.to_string()).text_size(px(pt)).line_height(px(pt * 1.25));
            view().w_full().py(px(2.0)).child(if allow_select { t } else { t.select_none() })
        } else {
            render_markdown_blocks_ext_with_gate_and_suffix(
                store, msg_id, &entry.content.blocks, body_size, body_lh, has_at,
                Some(body), can_toggle_tasks, allow_select, hover_gate, trailing_suffix,
            )
        }
    };
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_parsed_message_body_with_suffix(
        store: ClientStore, msg_id: Uuid, body: String, body_size: f32, body_lh: f32, text_scale: f32,
        can_toggle_tasks: bool, allow_select: bool, hover_gate: Option<StreamHoverGate>,
        has_no_atts: bool, trailing_suffix_fn: Option<Rc<dyn Fn() -> View>>,
    ) -> View => {
        let (key, has_at) = (ClientStore::markdown_content_key(&body), body.contains('@'));
        // Fast path: immutable `body` already parsed -> render directly with zero
        // `WatcherMap` signal registration, zero `computed`, zero `dynamic`, and zero extra wrapper div.
        if let Some(entry) = store.parsed_markdown_cache.get_untracked(&key) {
            let sfx = trailing_suffix_fn
                .as_ref()
                .filter(|_| entry_supports_inline_edited(&entry, &body, has_no_atts))
                .map(|f| f());
            return render_cached_markdown_entry_with_suffix(
                store, msg_id, &body, &entry, body_size, body_lh, text_scale, has_at,
                can_toggle_tasks, allow_select, hover_gate, sfx,
            );
        }
        schedule_markdown_parse(store, vec![(key, body.clone())]);
        let pm = computed(move || store.parsed_markdown_cache.watch(key));
        view().w_full().child(dynamic(move || match pm.get() {
            Some(entry) => {
                let sfx = trailing_suffix_fn
                    .as_ref()
                    .filter(|_| entry_supports_inline_edited(&entry, &body, has_no_atts))
                    .map(|f| f());
                render_cached_markdown_entry_with_suffix(
                    store, msg_id, &body, &entry, body_size, body_lh, text_scale, has_at,
                    can_toggle_tasks, allow_select, hover_gate, sfx,
                )
            }
            None => {
                let desktop_prose = !store.viewport_flags_memo.get_untracked().is_touch_or_compact;
                let wrap = if let Some(ref f) = trailing_suffix_fn {
                    let mut r = text("")
                        .text_size(px(body_size))
                        .line_height(px(body_lh))
                        .text_color(P::ink());
                    r = if allow_select { r.select_text() } else { r.select_none() };
                    let t = text(body.clone())
                        .text_size(px(body_size))
                        .line_height(px(body_lh))
                        .text_color(P::ink());
                    view().w_full().min_w(px(0.0)).child(r.child(t).child(f()))
                } else {
                    let t = text(body.clone()).text_size(px(body_size)).line_height(px(body_lh)).text_color(P::ink());
                    view().w_full().min_w(px(0.0)).child(if allow_select { t.select_text() } else { t.select_none() })
                };
                if desktop_prose { wrap.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX)) } else { wrap }
            }
        }))
    };
    pub(crate) fn render_sender_title_badge(sender_id: Option<Uuid>, raw_title: Option<&str>) -> View => {
        let Some(t) = raw_title.map(str::trim).filter(|s| !s.is_empty()) else { return view(); };
        let (to, tip) = (t.to_string(), t.to_string());
        let tid = sender_id.map_or_else(|| "sender-title-badge".into(), |id| format!("sender-title-{id}"));
        view().test_id(&tid).max_w(px(140.0)).px(px(5.5)).py(px(1.5)).rounded(px(4.0)).bg(P::subtle())
            .tooltip(oarchat_tooltip(move || SharedString::from(tip.clone())))
            .child(ui_txt(to, 11.0, FontWeight::MEDIUM, P::ink3()).truncate().line_height(px(13.0)))
    };
    pub(crate) fn render_sender_status_badge(sender_id: Option<Uuid>, emoji: &str, status_text: &str) -> View => {
        let (em, tx) = (emoji.trim(), status_text.trim());
        if em.is_empty() && tx.is_empty() { return view(); }
        let lbl = if !em.is_empty() && !tx.is_empty() { format!("{em} {tx}") } else if !em.is_empty() { em.into() } else { tx.into() };
        let tip = lbl.clone();
        let tid = sender_id.map_or_else(|| "sender-status-badge".into(), |id| format!("sender-status-{id}"));
        view().test_id(&tid).max_w(px(160.0)).px(px(5.5)).py(px(1.0)).rounded(px(5.0)).bg(P::subtle())
            .border_1().border_color(P::line()).tooltip(oarchat_tooltip(move || SharedString::from(tip.clone())))
            .child(ui_txt(lbl, 11.0, FontWeight::MEDIUM, P::ink2()).truncate().line_height(px(13.5)))
    };
    pub(crate) fn render_quoted_message_preview(store: ClientStore, channel_id: Uuid, quote: &MessageQuoteItem, compact: bool) -> View => {
        let qid = quote.message_id;
        let sender = if quote.sender_name.trim().is_empty() { store.tr("memberDefaultName") } else { quote.sender_name.trim().to_string() };
        let col_txt = crate::mentions_view::strip_markdown_fast(&quote.text);
        let prv = if !col_txt.is_empty() { col_txt }
            else if quote.attachment_count > 0 { store.tr_plural("attachmentCount", quote.attachment_count as i64, &[]) }
            else { store.tr("nshQuotedMessageFallback") };
        let (q_sid, q_sn, q_sn2) = (quote.sender_id, sender.clone(), sender.clone());
        let q_av = computed(move || {
            let uid = store
                .member_index_memo
                .with(|idx| idx.resolve(q_sid, &q_sn).map(|m| m.id));
            let raw = store.resolve_user_avatar_ref(q_sid, &q_sn, None);
            let on = uid.or(q_sid).map(|u| store.watch_user_online(u));
            (store.resolved_avatar_shared(raw.as_deref()), on)
        });
        let mut btn = ui_pressable(&format!("quoted-message-{qid}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.jump_to_message(channel_id, qid);
        })
        .min_w(px(0.0))
        .flex_shrink(1.0);
        btn = if compact { btn.max_w(relative(1.0)) } else { btn.max_w(px(540.0)) };
        let btn = btn
            .pl(px(9.0))
            .pr(px(11.0))
            .py(px(6.0))
            .rounded(px(8.0))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .hover(|s| s.bg(P::paper2()).border_color(P::line_strong()))
            .flex_row()
            .items_center()
            .child(
                view()
                    .w(px(2.5))
                    .h(px(16.0))
                    .mr(px(7.0))
                    .flex_shrink_0()
                    .rounded(px(R::FULL))
                    .bg(P::quote_accent_bar()),
            )
            .child(
                view()
                    .w(px(16.0))
                    .h(px(16.0))
                    .mr(px(5.5))
                    .flex_shrink_0()
                    .child(dynamic(move || {
                        let (av, on) = q_av.get();
                        tide_avatar_shared(&q_sn2, av.as_ref(), 16.0, false, on)
                    })),
            )
            .child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink_0()
                    .max_w(px([160.0, 110.0][compact as usize]))
                    .mr(px(6.0))
                    .overflow_hidden()
                    .child(
                        ui_txt(sender, 12.0, FontWeight::SEMIBOLD, P::ink2())
                            .truncate()
                            .line_height(px(15.0)),
                    ),
            )
            .child(
                view()
                    .min_w(px(0.0))
                    .flex_shrink(1.0)
                    .overflow_hidden()
                    .child(
                        text(prv)
                            .truncate()
                            .text_size(px(12.0))
                            .line_height(px(15.0))
                            .text_color(P::ink3()),
                    ),
            );
        view().w_full().min_w(px(0.0)).mt(px(3.0)).mb(px(2.0)).flex_row().child(btn)
    };
    fn unread_divider(s: ClientStore) -> View => {
        ui_row(10.0).test_id("unread-divider").w_full().my(px(8.0))
            .child(view().flex_1().h(px(1.0)).bg(P::red()))
            .child(ui_txt(s.t("nshUnreadDivider"), T::MICRO, FontWeight::SEMIBOLD, P::red()))
            .child(view().flex_1().h(px(1.0)).bg(P::red()))
    };
    pub(crate) fn date_divider(lbl: &str) -> View => {
        ui_row(12.0).w_full().my(px(10.0))
            .child(view().flex_1().h(px(1.0)).bg(P::line()))
            .child(text(lbl.to_string()).text_size(px(T::MICRO)).tabular_nums().text_color(P::ink3()))
            .child(view().flex_1().h(px(1.0)).bg(P::line()))
    };
    fn render_message_stream_skeleton(s: ClientStore) -> impl IntoElement => {
        when(move || s.active_channel_messages_memo.with(|v| v.is_empty()) && s.history_loading.get(), move || {
            let vp = s.viewport.get_untracked();
            let vf = s.viewport_flags_memo.get_untracked();
            let touch = vf.is_touch_or_compact;
            let compact = s.density.get_untracked() == MessageDensity::Compact && !vp.is_touch && vp.width >= 720.0;
            let av_sz = [32.0, 20.0][compact as usize];
            let specs: [(f32, f32, Option<f32>, bool); 5] = [
                (82.0, 0.78, Some(0.52), false),
                (66.0, 0.62, None, false),
                (94.0, 0.86, Some(0.42), true),
                (72.0, 0.54, Some(0.70), false),
                (88.0, 0.74, None, false),
            ];
            let mut col = ui_col(if compact { 12.0 } else { 18.0 })
                .test_id("message-stream-loading-skeleton")
                .absolute()
                .inset_0()
                .z_index(2)
                .bg(P::surface())
                .overflow_hidden()
                .justify_end()
                .px(px([18.0, 14.0][touch as usize]))
                .pt(px(16.0))
                .pb(px(14.0));
            for (name_w, line1, line2, has_card) in specs {
                let mut body = ui_col(7.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_row(8.0)
                            .child(view().w(px(name_w)).h(px(12.0)).rounded(px(4.0)).bg(P::well()))
                            .child(view().w(px(36.0)).h(px(10.0)).rounded(px(4.0)).bg(P::subtle())),
                    )
                    .child(view().w(relative(line1)).h(px(11.5)).rounded(px(4.5)).bg(P::subtle()));
                if let Some(l2) = line2 {
                    body = body.child(view().w(relative(l2)).h(px(11.5)).rounded(px(4.5)).bg(P::subtle()));
                }
                if has_card {
                    body = body.child(
                        view().w(relative(0.62)).max_w(px(320.0)).h(px(56.0)).mt(px(2.0))
                            .rounded(px(R::MD)).bg(P::subtle()).border_1().border_color(P::line()),
                    );
                }
                col = col.child(
                    view().w_full().flex_row().items_start().gap(px([11.0, 9.0][touch as usize]))
                        .child(view().flex_shrink_0().w(px(av_sz)).h(px(av_sz)).rounded(px(R::MD)).bg(P::well()))
                        .child(body),
                );
            }
            skeleton_pulse(col, vp.reduce_motion)
        })
    };
    fn render_empty_channel(s: ClientStore) -> impl IntoElement => {
        when(move || s.active_channel_messages_memo.with(|v| v.is_empty()) && !s.history_loading.get(), move || {
            dynamic(move || {
                let ch = s.active_channel_meta_memo.get();
                let nm = ch.as_ref().map_or_else(|| s.tr("authAmbientChannelName"), |c| c.name.clone());
                let topic = ch.as_ref().map(|c| c.topic.clone()).unwrap_or_default();
                let (priv_c, dm) = (ch.as_ref().is_some_and(|c| c.kind == "private"), ch.as_ref().is_some_and(|c| c.kind == "dm"));
                let badge = s.t(if dm { "nshWelcomeDm" } else if priv_c { "nshWelcomePrivate" } else { "publicChannelVisibility" });
                let ic_box = view().w(px(30.0)).h(px(30.0)).rounded(px(R::SM)).bg(P::subtle()).border_1().border_color(P::line())
                    .items_center().justify_center().child(tide_icon([I::Hash, I::Lock][priv_c as usize], 16.0, P::ink2()));
                let mut chips = ui_row(8.0).flex_wrap();
                if !topic.is_empty() && !dm {
                    chips = chips.child(view().px(px(8.0)).py(px(3.0)).rounded(px(R::XS)).bg(P::subtle())
                        .child(text(topic).text_size(px(T::CAPTION)).text_color(P::ink2())));
                }
                chips = chips.child(view().px(px(8.0)).py(px(3.0)).rounded(px(R::XS)).bg(P::green_soft())
                    .child(ui_txt(badge, T::CAPTION, FontWeight::MEDIUM, P::green())));
                let touch = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
                view()
                    .absolute()
                    .inset_0()
                    .z_index(2)
                    .bg(P::surface())
                    .overflow_hidden()
                    .flex_col()
                    .justify_end()
                    .px(px([24.0, 16.0][touch as usize]))
                    .pt(px(20.0))
                    .pb(px(24.0))
                    .child(ui_col(10.0).w_full().pb(px(18.0)).border_b_1().border_color(P::line())
                        .child(ui_row(10.0).child(ic_box).child(ui_txt(nm, 22.0, FontWeight::BOLD, P::ink())))
                        .child(chips))
            })
        })
    };
    fn render_list_history_header(s: ClientStore) -> impl IntoElement => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        enum HistoryHeaderMode {
            Hidden,
            Loading,
            Retry,
            LoadMore,
            Beginning,
        }
        let mode_memo = computed(move || {
            if !s.is_live_connected() {
                return HistoryHeaderMode::Hidden;
            }
            let (msg_len, seq0) = s
                .active_channel_messages_memo
                .with(|v| (v.len(), v.first().map_or(0, |m| m.seq)));
            if msg_len == 0 {
                return HistoryHeaderMode::Hidden;
            }
            let loading = s.history_loading.get();
            let has_more = s.has_more_history.get();
            let confirmed = s.history_more_confirmed.get();
            let load_err = s.history_load_error.get();
            if loading && seq0 > 1 {
                HistoryHeaderMode::Loading
            } else if load_err && has_more && seq0 > 1 {
                HistoryHeaderMode::Retry
            } else if has_more && confirmed && seq0 > 1 {
                HistoryHeaderMode::LoadMore
            } else if !has_more && confirmed && msg_len >= 12 {
                HistoryHeaderMode::Beginning
            } else {
                HistoryHeaderMode::Hidden
            }
        });
        let render_key = computed(move || {
            let vf = s.viewport_flags_memo.get();
            (mode_memo.get(), vf.is_touch_or_compact, s.locale.get())
        });
        dynamic(move || {
            let (mode, touch, _loc) = render_key.get();
            match mode {
                HistoryHeaderMode::Hidden => view().w_full().h(px(0.0)),
                HistoryHeaderMode::Loading => {
                    let vp = s.viewport.get_untracked();
                    let mk_row = |nw: f32, lw: f32| {
                        view().w_full().flex_row().items_start().gap(px(10.0))
                            .child(view().flex_shrink_0().w(px(26.0)).h(px(26.0)).rounded(px(R::SM)).bg(P::well()))
                            .child(
                                ui_col(5.0).flex_1().min_w(px(0.0))
                                    .child(view().w(px(nw)).h(px(10.0)).rounded(px(4.0)).bg(P::well()))
                                    .child(view().w(relative(lw)).h(px(10.0)).rounded(px(4.0)).bg(P::subtle())),
                            )
                    };
                    let lbl = ui_txt(s.tr("nshLoadingHistory"), T::CAPTION, FontWeight::MEDIUM, P::ink3())
                        .line_height(px(18.0));
                    let sk = ui_col(10.0)
                        .test_id("message-history-loading-skeleton")
                        .w_full()
                        .pt(px(6.0))
                        .pb(px(4.0))
                        .child(mk_row(74.0, 0.68))
                        .child(mk_row(60.0, 0.48));
                    ui_col(6.0)
                        .test_id("message-history-header")
                        .w_full()
                        .pt(px(8.0))
                        .pb(px(10.0))
                        .items_center()
                        .child(lbl)
                        .child(skeleton_pulse(sk, vp.reduce_motion))
                }
                HistoryHeaderMode::Retry | HistoryHeaderMode::LoadMore => {
                    let is_retry = mode == HistoryHeaderMode::Retry;
                    let on_trigger = move || {
                        if let Some(seq) = s
                            .active_channel_messages_memo
                            .with_untracked(|v| v.first().map(|m| m.seq).filter(|&q| q > 1))
                        {
                            crate::live_api::load_older_messages(
                                s,
                                s.active_channel_id.get_untracked(),
                                seq,
                            );
                        }
                    };
                    let label_key = if is_retry {
                        "nshLoadOlderMessagesRetry"
                    } else {
                        "nshLoadOlderMessages"
                    };
                    let txt_color = if is_retry { P::ink() } else { P::ink2() };
                    let border_col = if is_retry { P::line_strong() } else { P::line() };
                    let inner = ui_row(6.0)
                        .max_w(relative(1.0))
                        .min_h(px(if touch { 32.0 } else { 28.0 }))
                        .px(px(if touch { 14.0 } else { 12.0 }))
                        .py(px(4.0))
                        .rounded(px(R::FULL))
                        .bg(if touch { P::surface() } else { P::transparent() })
                        .border_1()
                        .border_color(border_col)
                        .items_center()
                        .justify_center()
                        .child(when(is_retry, move || {
                            tide_icon(I::RefreshCw, 12.0, P::ink2())
                        }))
                        .child(
                            ui_txt(s.tr(label_key), T::CAPTION, FontWeight::MEDIUM, txt_color)
                                .line_height(px(18.0))
                                .truncate(),
                        );
                    let btn = if touch {
                        ui_pressable("load-older-messages-btn", on_trigger)
                            .min_w(px(44.0))
                            .min_h(px(44.0))
                            .max_w(relative(1.0))
                            .items_center()
                            .justify_center()
                            .child(inner)
                    } else {
                        ui_pressable("load-older-messages-btn", on_trigger)
                            .max_w(relative(1.0))
                            .rounded(px(R::FULL))
                            .bg(P::surface())
                            .hover(|st| st.bg(P::subtle()))
                            .items_center()
                            .justify_center()
                            .child(inner)
                    };
                    view()
                        .test_id("message-history-header")
                        .w_full()
                        .pt(px(if touch { 4.0 } else { 8.0 }))
                        .pb(px(if touch { 4.0 } else { 10.0 }))
                        .items_center()
                        .justify_center()
                        .child(btn)
                }
                HistoryHeaderMode::Beginning => {
                    ui_row(10.0)
                        .test_id("message-history-beginning-divider")
                        .w_full()
                        .pt(px(10.0))
                        .pb(px(14.0))
                        .items_center()
                        .child(view().flex_1().h(px(1.0)).bg(P::line()))
                        .child(
                            ui_txt(s.tr("nshHistoryBeginning"), T::CAPTION, FontWeight::NORMAL, P::ink3())
                                .line_height(px(18.0)),
                        )
                        .child(view().flex_1().h(px(1.0)).bg(P::line()))
                }
            }
        })
    };
    fn is_grouped_with_prev(store: ClientStore, items: &[ChatMessageItem], idx: usize, fu: Option<Uuid>) -> bool => {
        if idx == 0 { return false; }
        let (prev, msg) = (&items[idx - 1], &items[idx]);
        let date_d = prev.date_group != msg.date_group;
        let unr_d = fu == Some(msg.id);
        let same_s = match (prev.sender_id, msg.sender_id) {
            (Some(a), Some(b)) => a == b && prev.sender_name == msg.sender_name,
            (None, None) if !store.is_live_connected_untracked() && store.current_user_id.get_untracked().is_none() => prev.sender_name == msg.sender_name,
            _ => false,
        };
        let internal_boundary = store.internal_only_msg_ids.with_untracked(|set| {
            set.contains(&msg.id)
                || set.contains(&msg.stable_key())
                || set.contains(&prev.id)
                || set.contains(&prev.stable_key())
        });
        !date_d
            && !unr_d
            && !internal_boundary
            && !msg.pinned
            && !msg.saved
            && !store.saved_ids.with_untracked(|s| s.contains(&msg.id))
            && msg.reply_to.is_none()
            && same_s
            && (msg.created_at - prev.created_at).num_minutes().abs() < 5
    };
    fn resolve_initial_scroll_target(
        store: ClientStore,
        cid: Uuid,
        items: &[ChatMessageItem],
    ) -> InitialScrollTarget => {
        if let Some(tid) = store
            .scroll_to_message_request
            .get_untracked()
            .or_else(|| store.jump_context_loading.get_untracked())
        {
            return InitialScrollTarget::ExplicitJump(items.iter().position(|m| m.id == tid));
        }
        if store.channel_has_newer_gap.get_untracked() == Some(cid)
            && let Some(hid) = store.highlighted_message_id.get_untracked()
        {
            return InitialScrollTarget::ExplicitJump(items.iter().position(|m| m.id == hid));
        }
        if let Some(uid) = store.first_unread_message_id.get_untracked()
            && let Some(idx) = items.iter().position(|m| m.id == uid)
        {
            return InitialScrollTarget::FirstUnread(idx);
        }
        if let Some(aid) = store.channel_scroll_anchors.with_untracked(|m| m.get(&cid).copied())
            && let Some(idx) = items.iter().position(|m| m.id == aid)
        {
            return InitialScrollTarget::SavedAnchor(idx);
        }
        InitialScrollTarget::Bottom
    };
    fn render_channel_virtual_list(
        store: ClientStore,
        cid: Uuid,
        shared_scroll_snap: Stored<Option<(Uuid, Uuid, f32)>>,
    ) -> View => {
        let list_ref = element_ref();
        let list_mounted = signal(false);
        let jump_settle_gen: Stored<u64> = stored(0);
        let entry_settle_gen: Stored<u64> = stored(0);
        let entry_index_target: Stored<Option<(u64, Uuid, f32, f32)>> = stored(None);
        let attempted_jump_fetch: Stored<Option<(Uuid, Uuid)>> = stored(None);
        let fresh_mount_jump: Stored<bool> = stored(
            store.scroll_to_message_request.get_untracked().is_some()
                || store.jump_context_loading.get_untracked().is_some(),
        );
        let positioned_open: Stored<Option<(Uuid, u64)>> = stored(None);
        let last_top_visible_msg: Stored<Option<(Uuid, Uuid)>> = stored(None);
        let floating_date_label: Signal<Option<String>> = signal(None);
        let floating_date_visible: Signal<bool> = signal(false);
        let floating_date_gen: Stored<u64> = stored(0);
        let floating_date_timer_running: Stored<bool> = stored(false);
        let top_row_has_inline_date: Stored<bool> = stored(true);
        let sched_keys: Stored<ScheduledMsgKeys> = stored((Uuid::nil(), false, false, FifoSet::new(1024)));

        // Resolve initial scroll target synchronously before frame 1 so both Desktop channel
        // switches and Mobile pushes mount a clean VirtualList directly at Bottom, FirstUnread,
        // SavedAnchor, or ExplicitJump with zero stale offset or height bleed from prior channels.
        let stream_owner = nsh_core::prelude::Owner::current();
        stream_owner.run(|| {
            drop(nsh_core::prelude::spawn(async move {
                nsh_core::prelude::next_frame().await;
                let _ = list_mounted.try_set(true);
            }));
        });
        let hover_gate = StreamHoverGate::new(stream_owner);
        let (mount_target, mount_tail) = store.active_channel_messages_memo.with_untracked(|items| {
            let target = (!items.is_empty() && !cid.is_nil())
                .then(|| resolve_initial_scroll_target(store, cid, items));
            let tail = items.last().map(|m| (items.len(), m.stable_key()));
            (target, tail)
        });
        let mount_non_bottom = matches!(
            mount_target,
            Some(
                InitialScrollTarget::FirstUnread(_)
                    | InitialScrollTarget::SavedAnchor(_)
                    | InitialScrollTarget::ExplicitJump(_)
            )
        );
        let mut initial_follow = ChatBottomFollowState::new(cid, mount_non_bottom);
        let initial_stick_gen = if !cid.is_nil() && matches!(mount_target, Some(InitialScrollTarget::Bottom)) {
            Some(initial_follow.begin_initial_bottom_stick(cid, mount_tail))
        } else {
            initial_follow.stick_tail = mount_tail;
            None
        };
        let follow_state: Stored<ChatBottomFollowState> = stored(initial_follow);
        if let Some(stick_gen) = initial_stick_gen {
            schedule_entry_stick_expiry(stream_owner, follow_state, stick_gen);
        }
        hover_gate.set_on_settle(Rc::new(move || {
            if cid.is_nil() || store.active_channel_id.get_untracked() != cid {
                return;
            }
            let sticking = follow_state
                .try_with(|st| st.stick_active && st.scope == cid)
                .unwrap_or(false);
            if !sticking
                && positioned_open.try_with(|p| *p)
                    == Some(Some((cid, store.channel_open_seq.get_untracked())))
                && store.show_scroll_to_bottom.get_untracked()
                && let Some(Some((tc, mid))) = last_top_visible_msg.try_with(|v| *v)
                && tc == cid
            {
                store.save_channel_scroll_anchor(cid, Some(mid));
            }
        }));

        effect(move || {
            let _mounted = list_mounted.get();
            let active_cid = store.active_channel_id.get();
            if active_cid != cid {
                return;
            }
            let (open_seq, msgs) = (
                store.channel_open_seq.get(),
                store.active_channel_messages_memo.get(),
            );
            if cid.is_nil() {
                hover_gate.reset_for_channel();
                follow_state.with(|st| st.reset_for_scope(Uuid::nil(), false));
                return;
            }
            if msgs.is_empty() {
                if positioned_open.get().is_some_and(|(pc, po)| pc != cid || po != open_seq) {
                    hover_gate.reset_for_channel();
                    follow_state.with(|st| st.reset_for_scope(cid, false));
                }
                return;
            }
            if positioned_open.get() == Some((cid, open_seq)) {
                return;
            }
            if list_ref.node().is_none() {
                return;
            }
            positioned_open.replace(Some((cid, open_seq)));
            last_top_visible_msg.replace(None);
            hover_gate.reset_for_channel();
            let target = resolve_initial_scroll_target(store, cid, &msgs);
            let tail = msgs.last().map(|m| (msgs.len(), m.stable_key()));
            let eg = entry_settle_gen.with(|g| {
                *g = g.wrapping_add(1);
                *g
            });
            match target {
                InitialScrollTarget::ExplicitJump(_) => {
                    entry_index_target.replace(None);
                    follow_state.with(|st| st.reset_for_scope(cid, true));
                }
                InitialScrollTarget::FirstUnread(idx) | InitialScrollTarget::SavedAnchor(idx) => {
                    let is_unread = matches!(target, InitialScrollTarget::FirstUnread(_));
                    let (vp, vo) = if is_unread {
                        (Percentage(0.08), px(0.0))
                    } else {
                        (Percentage(0.0), px(8.0))
                    };
                    let target_mid = msgs[idx].id;
                    entry_index_target.replace(Some((eg, target_mid, vp.0, vo.0)));
                    follow_state.with(|st| st.reset_for_scope(cid, true));
                    list_ref.scroll_to_index(idx as u32, vp, vo, false);
                    let lr = list_ref;
                    stream_owner.run(|| {
                        drop(nsh_core::prelude::spawn(async move {
                            for delay_ms in [0u64, 140u64] {
                                if delay_ms == 0 {
                                    nsh_core::prelude::next_frame().await;
                                } else {
                                    nsh_core::prelude::timer(std::time::Duration::from_millis(delay_ms)).await;
                                }
                                if entry_settle_gen.try_with(|g| *g == eg) != Some(true) {
                                    return;
                                }
                                if store.active_channel_id.get_untracked() != cid
                                    || store.channel_open_seq.get_untracked() != open_seq
                                    || store.scroll_to_message_request.get_untracked().is_some()
                                    || store.jump_context_loading.get_untracked().is_some()
                                    || follow_state
                                        .try_with(|st| {
                                            st.is_user_dragging() || st.user_scrolled_up || st.stick_active
                                        })
                                        .unwrap_or(true)
                                {
                                    let _ = entry_index_target.try_with(|t| {
                                        if t.is_some_and(|(g, ..)| g == eg) {
                                            *t = None;
                                        }
                                    });
                                    return;
                                }
                                if let Some(cur_idx) = store
                                    .active_channel_messages_memo
                                    .with_untracked(|v| v.iter().position(|m| m.id == target_mid))
                                {
                                    lr.scroll_to_index(cur_idx as u32, vp, vo, false);
                                }
                            }
                            nsh_core::prelude::timer(std::time::Duration::from_millis(710)).await;
                            let _ = entry_index_target.try_with(|t| {
                                if t.is_some_and(|(g, ..)| g == eg) {
                                    *t = None;
                                }
                            });
                        }));
                    });
                }
                InitialScrollTarget::Bottom => {
                    entry_index_target.replace(None);
                    let stick_gen = follow_state.with(|st| st.begin_initial_bottom_stick(cid, tail));
                    list_ref.scroll_to_end(false);
                    schedule_entry_stick_expiry(stream_owner, follow_state, stick_gen);
                    let lr = list_ref;
                    stream_owner.run(|| {
                        drop(nsh_core::prelude::spawn(async move {
                            nsh_core::prelude::next_frame().await;
                            if entry_settle_gen.try_with(|g| *g == eg) != Some(true) {
                                return;
                            }
                            if store.active_channel_id.get_untracked() != cid
                                || store.channel_open_seq.get_untracked() != open_seq
                                || store.scroll_to_message_request.get_untracked().is_some()
                                || store.jump_context_loading.get_untracked().is_some()
                                || follow_state
                                    .try_with(|st| {
                                        !st.stick_active || st.stick_gen != stick_gen || st.is_user_dragging()
                                    })
                                    .unwrap_or(true)
                            {
                                return;
                            }
                            lr.scroll_to_end(false);
                        }));
                    });
                }
            }
        });

        effect(move || {
            let active_cid = store.active_channel_id.get();
            if active_cid != cid {
                return;
            }
            let (lp_on, live, msgs) = (
                store.link_previews_enabled.get(),
                store.is_live_connected(),
                store.active_channel_messages_memo.get(),
            );
            let tail = msgs.last().map(|m| (msgs.len(), m.stable_key()));
            let allow_resting_follow = store.first_unread_message_id.get_untracked().is_none()
                && store.scroll_to_message_request.get_untracked().is_none()
                && store.jump_context_loading.get_untracked().is_none()
                && store.channel_has_newer_gap.get_untracked() != Some(cid);
            if follow_state.with(|st| st.should_follow_tail_append(cid, tail, allow_resting_follow)) {
                list_ref.scroll_to_end(false);
            }
            let (mut unparsed, mut urls, mut media, mut ths, mut av_fids) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
            sched_keys.with(|(sc, slp, slive, set)| {
                if *sc != cid { (*sc, *slp, *slive) = (cid, lp_on, live); set.clear(); }
                else if *slp != lp_on || *slive != live {
                    let became_ready = (!*slp && lp_on) || (!*slive && live);
                    (*slp, *slive) = (lp_on, live);
                    if became_ready { set.clear(); }
                }
                for m in &msgs[msgs.len().saturating_sub(80)..] {
                    // Always inspect attachments and sender avatars independently of body text
                    // deduplication; otherwise photo-only messages (all with `body == ""`) or
                    // repeated captions skip every attachment after the first one.
                    if live {
                        if let Some(av_fid) = crate::state::parse_avatar_file_id(
                            store
                                .resolve_user_avatar_ref_untracked(
                                    m.sender_id,
                                    &m.sender_name,
                                    m.sender_avatar_url.as_deref(),
                                )
                                .as_deref(),
                        ) {
                            av_fids.push(av_fid);
                        }
                        for att in &m.attachments {
                            if crate::attachments::is_raster_image_attachment(&att.name, &att.mime) {
                                media.push((att.id, "thumbnail", att.mime.clone()));
                            } else if crate::attachments::is_video_attachment(&att.name, &att.mime) {
                                media.push((
                                    att.id,
                                    "thumbnail",
                                    crate::attachments::effective_video_mime(&att.name, &att.mime)
                                        .to_string(),
                                ));
                            }
                            if let Some(ref th) = att.thumbhash && !th.is_empty() { ths.push((att.id, th.clone())); }
                        }
                    }
                    let k = ClientStore::markdown_content_key(&m.body);
                    if !set.insert(k) { continue; }
                    if let Some(cached) = store.parsed_markdown_cache.get_untracked(&k) {
                        if live && lp_on {
                            urls.extend(cached.preview_urls.iter().cloned());
                        }
                    } else {
                        unparsed.push((k, m.body.clone()));
                    }
                }
            });
            schedule_markdown_parse_and_unfurl(store, unparsed, live && lp_on);
            for u in urls { crate::live_api_ext::unfurl_link(store, u); }
            for av_fid in av_fids { crate::live_api::resolve_avatar_media_url(store, av_fid); }
            for (id, var, mime) in media { crate::live_api::resolve_file_media_url(store, id, var, &mime); }
            for (id, th) in ths { crate::live_api::decode_thumbhash_async(store, id, th); }
        });

        effect(move || {
            let _mounted = list_mounted.get();
            if store.active_channel_id.get() != cid {
                return;
            }
            let Some(tid) = store.scroll_to_message_request.get() else {
                attempted_jump_fetch.replace(None);
                return;
            };
            let (items, more, loading, jump_loading) = (
                store.active_channel_messages_memo.get(),
                store.has_more_history.get(),
                store.history_loading.get(),
                store.jump_context_loading.get(),
            );
            // Wait until the virtual list has mounted its native `ElementRef` node; calling
            // `list_ref.scroll_to_index` before commit is a silent no-op (`node() == None`)!
            if list_ref.node().is_none() {
                return;
            }
            if let Some(idx) = items.iter().position(|m| m.id == tid) {
                attempted_jump_fetch.replace(None);
                let was_fresh_mount = fresh_mount_jump.with(|f| {
                    let prev = *f;
                    *f = false;
                    prev
                });
                let anim = !was_fresh_mount && !store.viewport.get_untracked().reduce_motion;
                follow_state.with(ChatBottomFollowState::mark_non_bottom);
                list_ref.scroll_to_index(idx as u32, Percentage(0.5), px(0.0), anim);
                store.trigger_message_highlight(tid);
                store.scroll_to_message_request.set(None);
                // Re-center once on the next frame after variable-height rows (images, link
                // preview cards, quotes) finish measuring so the jumped message stays centered.
                let g = jump_settle_gen.with(|c| {
                    *c = c.wrapping_add(1);
                    *c
                });
                let lr = list_ref;
                stream_owner.run(|| {
                    drop(nsh_core::prelude::spawn(async move {
                        nsh_core::prelude::next_frame().await;
                        if jump_settle_gen.try_with(|c| *c == g) != Some(true) {
                            return;
                        }
                        if store.active_channel_id.get_untracked() != cid
                            || store.scroll_to_message_request.get_untracked().is_some()
                            || follow_state
                                .try_with(|st| st.is_user_dragging())
                                .unwrap_or(true)
                        {
                            return;
                        }
                        if let Some(cur_idx) = store
                            .active_channel_messages_memo
                            .with_untracked(|v| v.iter().position(|m| m.id == tid))
                        {
                            follow_state.with(ChatBottomFollowState::mark_non_bottom);
                            lr.scroll_to_index(cur_idx as u32, Percentage(0.5), px(0.0), false);
                        }
                    }));
                });
            } else if let Some(rid) = store.messages.with_untracked(|all| all.iter().find(|m| m.id == tid).and_then(|m| m.parent_id)) {
                store.open_thread(rid);
                store.thread_scroll_to_message_request.set(Some(tid));
                store.scroll_to_message_request.set(Some(rid));
            } else if jump_loading == Some(tid) || loading {
                // Direct jump context fetch or channel history load is in flight — keep waiting.
            } else if store.is_live_connected() {
                let already_tried = attempted_jump_fetch.get() == Some((cid, tid));
                if !already_tried && !cid.is_nil() {
                    attempted_jump_fetch.replace(Some((cid, tid)));
                    let known_seq = [
                        store.messages,
                        store.saved_items,
                        store.later_items,
                        store.mentions_list,
                        store.pinned_items,
                        store.search_results,
                        store.threads_list,
                    ]
                    .into_iter()
                    .find_map(|sig| {
                        sig.with_untracked(|v| {
                            v.iter()
                                .find(|m| m.id == tid && m.seq > 0)
                                .map(|m| m.seq)
                        })
                    });
                    crate::live_api::fetch_message_jump_context(store, cid, tid, known_seq);
                } else if more {
                    if let Some(seq) = items.first().map(|m| m.seq).filter(|&s| s > 1) {
                        crate::live_api::load_older_messages(store, cid, seq);
                    } else {
                        store.scroll_to_message_request.set(None);
                    }
                } else {
                    store.scroll_to_message_request.set(None);
                }
            } else {
                store.scroll_to_message_request.set(None);
            }
        });

        let last_scroll_to_bottom_seq: Stored<u64> =
            stored(store.scroll_to_bottom_seq.get_untracked());
        effect(move || {
            let seq = store.scroll_to_bottom_seq.get();
            let changed = last_scroll_to_bottom_seq.with(|prev| {
                if *prev == seq {
                    false
                } else {
                    *prev = seq;
                    true
                }
            });
            if changed && seq > 0 {
                shared_scroll_snap.replace(None);
                entry_index_target.replace(None);
                let cid = store.active_channel_id.get_untracked();
                let tail = store
                    .active_channel_messages_memo
                    .with_untracked(|v| v.last().map(|m| (v.len(), m.stable_key())));
                let prefer_anim = store.scroll_to_bottom_animate.get_untracked();
                let reduce_motion = store.viewport.get_untracked().reduce_motion;
                let (anim, stick_gen) = follow_state.with(|st| {
                    st.begin_scroll_to_bottom(cid, prefer_anim, reduce_motion, tail)
                });
                list_ref.scroll_to_end(anim);
                schedule_stick_expiry(stream_owner, follow_state, stick_gen, anim);
            }
        });

        let last_page_scroll_seq: Stored<u64> =
            stored(store.channel_page_scroll_req.get_untracked().1);
        effect(move || {
            let (dir, seq) = store.channel_page_scroll_req.get();
            let changed = last_page_scroll_seq.with(|prev| {
                if *prev == seq {
                    false
                } else {
                    *prev = seq;
                    true
                }
            });
            if changed
                && seq > 0
                && store.active_channel_id.get_untracked() == cid
                && !cid.is_nil()
            {
                entry_index_target.replace(None);
                if let Some(target_y) =
                    follow_state.with(|st| st.target_offset_for_page_scroll(cid, dir))
                {
                    let anim = !store.viewport.get_untracked().reduce_motion;
                    list_ref.scroll_to_offset(px(target_y), anim);
                }
            }
        });

        let prev_kb_h: Stored<f32> = stored(keyboard_height().0.max(0.0));
        effect(move || {
            let kb = keyboard_height().0.max(0.0);
            let grew = prev_kb_h.with(|prev| {
                let g = kb > *prev + 0.5;
                *prev = kb;
                g
            });
            if grew {
                let cid = store.active_channel_id.get_untracked();
                if let Some(edit_mid) = store.editing_message_id.get_untracked()
                    && let Some(idx) = store
                        .active_channel_messages_memo
                        .with_untracked(|items| items.iter().position(|m| m.id == edit_mid))
                {
                    follow_state.with(ChatBottomFollowState::mark_non_bottom);
                    list_ref.scroll_to_index(idx as u32, Percentage(0.75), px(0.0), false);
                } else {
                    let pill_shown = store.show_scroll_to_bottom.get_untracked()
                        || store.unread_below_count.get_untracked() > 0;
                    if !cid.is_nil()
                        && follow_state.with(|st| st.should_follow_keyboard_open(cid, pill_shown))
                    {
                        list_ref.scroll_to_end(false);
                    }
                }
            }
        });
        effect(move || {
            let inline_mid = (!store.inline_edit_in_thread.get())
                .then(|| store.inline_editing_message_id.get())
                .flatten();
            let comp_mid = store.editing_message_id.get();
            let target = inline_mid.or(comp_mid);
            let Some(mid) = target else { return; };
            let Some((idx, is_last)) = store.active_channel_messages_memo.with_untracked(|items| {
                let i = items.iter().position(|m| m.id == mid)?;
                Some((i, i + 1 == items.len()))
            }) else {
                return;
            };
            let anim = !store.viewport.get_untracked().reduce_motion;
            if !is_last {
                follow_state.with(ChatBottomFollowState::mark_non_bottom);
            }
            let pct = if inline_mid.is_some() { 0.78 } else { 0.65 };
            list_ref.scroll_to_index(idx as u32, Percentage(pct), px(0.0), anim);
            if inline_mid.is_some() {
                let lr = list_ref;
                let edit_cid = store.active_channel_id.get_untracked();
                stream_owner.run(|| {
                    drop(nsh_core::prelude::spawn(async move {
                        nsh_core::prelude::next_frame().await;
                        if store.inline_editing_message_id.get_untracked() != Some(mid)
                            || store.inline_edit_in_thread.get_untracked()
                            || store.active_channel_id.get_untracked() != edit_cid
                            || follow_state.with(|st| st.user_dragging)
                        {
                            return;
                        }
                        if let Some((cur_idx, cur_is_last)) =
                            store.active_channel_messages_memo.with_untracked(|items| {
                                let i = items.iter().position(|m| m.id == mid)?;
                                Some((i, i + 1 == items.len()))
                            })
                        {
                            if cur_is_last {
                                lr.scroll_to_end(false);
                            } else {
                                lr.scroll_to_index(cur_idx as u32, Percentage(0.78), px(0.0), false);
                            }
                        }
                    }));
                });
            }
        });
        let row_lkey = computed(move || {
            let vf = store.viewport_flags_memo.get();
            (vf.is_touch, vf.allow_compact_density, vf.text_scale_pct, store.density.get())
        });

        let mut vfeed = list(
            move || store.active_channel_messages_memo.with(|v| v.len()),
            move |pos| {
                let cached_live: Stored<Option<RowLiveMetaRef>> = stored(None);
                let slot_live = computed(move || {
                    let idx = pos.index();
                    store.active_channel_messages_memo.with(|items| {
                        let Some(msg) = items.get(idx) else {
                            cached_live.replace(None);
                            return None;
                        };
                        let sk = msg.stable_key();
                        let can_quote = !msg.pending_outbox && msg.parent_id.is_none();
                        if let Some(hit) = cached_live.with(|prev_opt| {
                            let prev = prev_opt.as_ref()?;
                            let p = &prev.0;
                            (p.stable_key == sk
                                && p.id == msg.id
                                && p.edited_at == msg.edited_at
                                && p.pinned == msg.pinned
                                && p.saved == msg.saved
                                && p.pending_outbox == msg.pending_outbox
                                && p.can_quote == can_quote
                                && p.reply_count == msg.reply_count
                                && p.sender_title == msg.sender_title
                                && p.sender_avatar_url == msg.sender_avatar_url
                                && p.reactions == msg.reactions)
                                .then(|| prev.clone())
                        }) {
                            return Some(hit);
                        }
                        let next = RowLiveMetaRef(Arc::new(RowLiveMeta {
                            stable_key: sk,
                            id: msg.id,
                            edited_at: msg.edited_at,
                            pinned: msg.pinned,
                            saved: msg.saved,
                            pending_outbox: msg.pending_outbox,
                            can_quote,
                            reply_count: msg.reply_count,
                            sender_title: msg.sender_title.clone(),
                            sender_avatar_url: msg.sender_avatar_url.clone(),
                            reactions: msg.reactions.clone(),
                        }));
                        cached_live.replace(Some(next.clone()));
                        Some(next)
                    })
                });
                let cmid = computed(move || slot_live.with(|r| r.as_ref().map(|x| x.0.id)));
                let emid = computed(move || {
                    if store.inline_edit_in_thread.get() {
                        return None;
                    }
                    cmid.get().filter(|&id| store.inline_editing_message_id.get() == Some(id))
                });
                let cached_snap: Stored<Option<MessageRowSnapRef>> = stored(None);
                let snap = computed(move || {
                    let (idx, layout, fu, loc) = (pos.index(), row_lkey.get(), store.first_unread_message_id.get(), store.locale.get());
                    store.active_channel_messages_memo.with(|items| {
                        let Some(msg) = items.get(idx) else {
                            cached_snap.replace(None);
                            return None;
                        };
                        let sk = msg.stable_key();
                        let created_at_minute = msg.created_at.timestamp().div_euclid(60);
                        let (date_d, unr_d) = (idx == 0 || items[idx - 1].date_group != msg.date_group, fu == Some(msg.id));
                        let col_s = is_grouped_with_prev(store, items, idx, fu);
                        let editing_now = msg.edited && store.editing_message_id.get() == Some(msg.id);
                        if let Some(hit) = cached_snap.with(|prev_opt| {
                            let prev = prev_opt.as_ref()?;
                            let p = &prev.0;
                            (p.stable_key == sk
                                && p.channel_id == msg.channel_id
                                && p.sender_id == msg.sender_id
                                && p.is_webhook == msg.is_webhook
                                && p.created_at_minute == created_at_minute
                                && p.date_label.is_some() == date_d
                                && p.unread_divider == unr_d
                                && p.collapsed_sender == col_s
                                && p.layout == layout
                                && p.locale == loc
                                && p.sender_name == msg.sender_name
                                && p.body == msg.body
                                && p.edited == msg.edited
                                && p.edited_at == msg.edited_at
                                && p.editing_now == editing_now
                                && p.reply_to == msg.reply_to
                                && p.attachments == msg.attachments)
                                .then(|| prev.clone())
                        }) {
                            return Some(hit);
                        }
                        let next = MessageRowSnapRef(Arc::new(MessageRowSnap {
                            stable_key: sk,
                            channel_id: msg.channel_id,
                            sender_id: msg.sender_id,
                            sender_name: msg.sender_name.clone(),
                            is_webhook: msg.is_webhook,
                            reply_to: msg.reply_to.clone(),
                            body: msg.body.clone(),
                            edited: msg.edited,
                            edited_at: msg.edited_at,
                            editing_now,
                            attachments: msg.attachments.clone(),
                            created_at_minute,
                            time_str: oarchat_i18n::formatters::format_chat_time(msg.created_at),
                            date_label: date_d.then(|| store.format_date_group(msg.created_at)),
                            unread_divider: unr_d,
                            collapsed_sender: col_s,
                            layout,
                            locale: loc,
                        }));
                        cached_snap.replace(Some(next.clone()));
                        Some(next)
                    })
                });
                let bottom_gap = computed(move || {
                    if store.density.get() == MessageDensity::Compact
                        && store.viewport_flags_memo.get().allow_compact_density
                    {
                        return 0.0_f32;
                    }
                    let (idx, fu) = (pos.index(), store.first_unread_message_id.get());
                    let next_grouped = store.active_channel_messages_memo.with(|items| {
                        idx + 1 < items.len() && is_grouped_with_prev(store, items, idx + 1, fu)
                    });
                    [8.0_f32, 2.0][next_grouped as usize]
                });
                view().w_full().pb(move || px(bottom_gap.get())).flex_col()
                    .child(when(move || emid.get().is_none(), move || dynamic(move || {
                        let Some(srow_ref) = snap.get() else { return view(); };
                        let srow = &srow_ref.0;
                        if srow.date_label.is_none() && !srow.unread_divider {
                            return message_row(store, srow, cmid, slot_live, hover_gate);
                        }
                        let mut c = view().w_full().flex_col();
                        if let Some(ref dl) = srow.date_label { c = c.child(date_divider(dl)); }
                        if srow.unread_divider { c = c.child(unread_divider(store)); }
                        c.child(message_row(store, srow, cmid, slot_live, hover_gate))
                    })))
                    .child(when(move || emid.get().is_some(), move || {
                        let Some(mid) = emid.get_untracked() else { return view(); };
                        let fu = store.first_unread_message_id.get_untracked();
                        let Some((msg, dd, unr, col_s)) = store.active_channel_messages_memo.with_untracked(|items| {
                            let i = items.iter().position(|m| m.id == mid)?;
                            Some((
                                items[i].clone(),
                                i == 0 || items[i - 1].date_group != items[i].date_group,
                                fu == Some(mid),
                                is_grouped_with_prev(store, items, i, fu),
                            ))
                        }) else { return view(); };
                        let mut c = view().w_full().flex_col();
                        if dd { c = c.child(date_divider(&store.format_date_group(msg.created_at))); }
                        if unr { c = c.child(unread_divider(store)); }
                        c.child(inline_edit_message_row(store, msg, col_s))
                    }))
            },
        )
        .test_id("message-stream-list").element_ref(&list_ref).flex_1().min_h(px(0.0)).size_full().bounces(false).oarchat_vertical_scroll(true)
        .on_layout(move |bounds: &Bounds<Points>| {
            if !list_mounted.get_untracked() {
                list_mounted.set(true);
            }
            if store.active_channel_id.get_untracked() == cid {
                let prev_h = follow_state.with(|st| st.last_layout_h);
                let cur_h = bounds.size.height.0;
                if follow_state.with(|st| st.on_viewport_resize(cid, cur_h)) {
                    list_ref.scroll_to_end(false);
                } else if prev_h > 0.5
                    && cur_h > 0.5
                    && (cur_h - prev_h).abs() > 1.0
                    && let Some((_, target_mid, vp, vo)) = entry_index_target.get()
                    && !follow_state.with(|st| {
                        st.is_user_dragging() || st.user_scrolled_up || st.stick_active
                    })
                    && store.scroll_to_message_request.get_untracked().is_none()
                    && store.jump_context_loading.get_untracked().is_none()
                    && let Some(cur_idx) = store
                        .active_channel_messages_memo
                        .with_untracked(|v| v.iter().position(|m| m.id == target_mid))
                {
                    list_ref.scroll_to_index(cur_idx as u32, Percentage(vp), px(vo), false);
                }
            }
        })
        .keyboard_dismiss_mode(KeyboardDismissMode::Interactive)
        .content_padding_x(move || {
            let vf = store.viewport_flags_memo.get();
            px(if vf.is_compact_shell {
                6.0
            } else if !vf.is_touch && store.viewport.get().width < 760.0 {
                14.0
            } else {
                20.0
            })
        })
        .content_padding_top(px(6.0))
        .content_padding_bottom(px(8.0))
        .alignment(nsh_core::ListAlignment::Bottom)
        .key_at(move |i| store.active_channel_messages_memo.with(|v| v.get(i).map(|m| m.stable_key()).unwrap_or_default()))
        .estimated_item_size(px(64.0))
        .follow_end(px(64.0))
        .follow_end_animated(move || !store.reduce_motion_memo.get())
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .on_viewable_items_change(move |v: &ViewableItems| {
            if cid.is_nil() || store.active_channel_id.get_untracked() != cid { return; }
            let Some((first_idx, _)) = v.viewable else { return; };
            let top_info = store.active_channel_messages_memo.with_untracked(|items| {
                let m = items.get(first_idx)?;
                let has_inline = first_idx == 0 || items[first_idx - 1].date_group != m.date_group;
                Some((m.id, store.format_date_group(m.created_at), has_inline))
            });
            if let Some((mid, date_lbl, has_inline)) = top_info {
                top_row_has_inline_date.replace(has_inline);
                if floating_date_label.with_untracked(|cur| cur.as_deref() != Some(date_lbl.as_str())) {
                    floating_date_label.set(Some(date_lbl));
                }
                last_top_visible_msg.replace(Some((cid, mid)));
                let (sticking, last_dist) =
                    follow_state.with(|st| (st.stick_active && st.scope == cid, st.last_dist));
                if !sticking
                    && positioned_open.get() == Some((cid, store.channel_open_seq.get_untracked()))
                {
                    if last_dist > 180.0 {
                        shared_scroll_snap.replace(Some((cid, mid, last_dist)));
                    } else if last_dist <= 120.0 {
                        shared_scroll_snap.replace(None);
                    }
                }
                if !sticking
                    && !hover_gate.is_scrolling()
                    && positioned_open.get() == Some((cid, store.channel_open_seq.get_untracked()))
                    && store.show_scroll_to_bottom.get_untracked()
                {
                    store.save_channel_scroll_anchor(cid, Some(mid));
                }
            }
        })
        .on_prefetch(move |range: &std::ops::RangeInclusive<usize>| {
            let (live, mut unparsed, mut pf, mut avs) = (store.is_live_connected_untracked(), Vec::new(), Vec::new(), Vec::new());
            store.active_channel_messages_memo.with_untracked(|items| {
                for idx in range.clone() {
                    if let Some(m) = items.get(idx) {
                        let k = ClientStore::markdown_content_key(&m.body);
                        if !store.parsed_markdown_cache.contains_key_untracked(&k) { unparsed.push((k, m.body.clone())); }
                        if live {
                            if let Some(av_fid) = crate::state::parse_avatar_file_id(
                                store
                                    .resolve_user_avatar_ref_untracked(
                                        m.sender_id,
                                        &m.sender_name,
                                        m.sender_avatar_url.as_deref(),
                                    )
                                    .as_deref(),
                            ) {
                                avs.push(av_fid);
                            }
                            for a in &m.attachments {
                                if crate::attachments::is_raster_image_attachment(&a.name, &a.mime) {
                                    pf.push((a.id, "thumbnail", a.mime.clone(), a.thumbhash.clone()));
                                } else if crate::attachments::is_video_attachment(&a.name, &a.mime) {
                                    pf.push((
                                        a.id,
                                        "thumbnail",
                                        crate::attachments::effective_video_mime(&a.name, &a.mime)
                                            .to_string(),
                                        a.thumbhash.clone(),
                                    ));
                                }
                            }
                        }
                    }
                }
            });
            schedule_markdown_parse(store, unparsed);
            for av_fid in avs { crate::live_api::resolve_avatar_media_url(store, av_fid); }
            for (id, var, mime, th) in pf {
                crate::live_api::resolve_file_media_url(store, id, var, &mime);
                if let Some(th) = th && !th.is_empty() { crate::live_api::decode_thumbhash_async(store, id, th); }
            }
        })
        .on_wheel(move |ev: &WheelEvent| {
            entry_index_target.replace(None);
            if ev.delta.xy().1 < -0.01 {
                follow_state.with(ChatBottomFollowState::on_user_wheel_up);
            }
        })
        .on_scroll_drag_start(move |_: &Point<Points>| {
            entry_index_target.replace(None);
            follow_state.with(ChatBottomFollowState::on_drag_start);
        })
        .on_scroll_drag_end(move |_: &Point<Points>| {
            follow_state.with(ChatBottomFollowState::on_drag_end);
        })
        .on_scroll_end(move |_: &Point<Points>| {
            let cid = store.active_channel_id.get_untracked();
            if follow_state.with(|st| st.on_scroll_end(cid)) {
                list_ref.scroll_to_end(false);
            }
            if !cid.is_nil()
                && positioned_open.get() == Some((cid, store.channel_open_seq.get_untracked()))
                && store.show_scroll_to_bottom.get_untracked()
                && let Some((tc, mid)) = last_top_visible_msg.get()
                && tc == cid
            {
                store.save_channel_scroll_anchor(cid, Some(mid));
            }
        })
        .on_content_size_change(move |sz: &Size<Points>| {
            let cid = store.active_channel_id.get_untracked();
            if follow_state.with(|st| st.on_content_size_change(cid, sz.height.0)) {
                list_ref.scroll_to_end(false);
            }
        })
        .header(render_list_history_header(store))
        .load_more_at_start_threshold(0.35)
        .on_load_more_at_start(move |_: &()| {
            let cid = store.active_channel_id.get_untracked();
            let settled =
                positioned_open.get() == Some((cid, store.channel_open_seq.get_untracked()));
            if settled
                && follow_state.with(|st| st.can_auto_load_older_from_last_sample(cid))
                && store.is_live_connected_untracked()
                && store.has_more_history.get_untracked()
                && !store.history_loading.get_untracked()
                && !store.history_load_error.get_untracked()
                && store.scroll_to_message_request.get_untracked().is_none()
                && store.jump_context_loading.get_untracked().is_none()
                && let Some(seq) = store
                    .active_channel_messages_memo
                    .with_untracked(|v| v.first().map(|m| m.seq).filter(|&s| s > 1))
            {
                crate::live_api::load_older_messages(store, cid, seq);
            }
        })
        .on_scroll(move |ev: &ScrollEvent| {
            hover_gate.on_scroll_offset(ev.offset.y.0);
            if store.active_channel_id.get_untracked() != cid {
                return;
            }
            let settled = positioned_open.get() == Some((cid, store.channel_open_seq.get_untracked()));
            let (dist, suppress_up_ui, moved_up) =
                follow_state.with(|st| st.on_scroll_with_direction(cid, ev));
            let has_gap = !cid.is_nil() && store.channel_has_newer_gap.get_untracked() == Some(cid);
            let up = dist > 180.0 || has_gap;
            let mut returned_to_bottom = false;
            if !suppress_up_ui {
                if moved_up {
                    entry_index_target.replace(None);
                }
                let prev_up = store.show_scroll_to_bottom.get_untracked();
                if prev_up != up && (settled || !up) {
                    store.show_scroll_to_bottom.set(up);
                    if prev_up && !up {
                        returned_to_bottom = true;
                    }
                }
                if settled && !cid.is_nil() {
                    if let Some((tc, mid)) = last_top_visible_msg.get()
                        && tc == cid
                    {
                        if up {
                            shared_scroll_snap.replace(Some((cid, mid, dist)));
                            if !prev_up || !hover_gate.is_scrolling() {
                                store.save_channel_scroll_anchor(cid, Some(mid));
                            }
                        } else if dist <= 120.0 {
                            shared_scroll_snap.replace(None);
                        }
                    }
                    if !up
                        && dist <= 120.0
                        && store.channel_scroll_anchors.with_untracked(|m| m.contains_key(&cid))
                    {
                        store.save_channel_scroll_anchor(cid, None);
                    }
                }
            } else {
                shared_scroll_snap.replace(None);
                if dist <= 120.0 && !cid.is_nil() {
                    if store.show_scroll_to_bottom.get_untracked() {
                        store.show_scroll_to_bottom.set(false);
                        returned_to_bottom = true;
                    }
                    if store.channel_scroll_anchors.with_untracked(|m| m.contains_key(&cid)) {
                        store.save_channel_scroll_anchor(cid, None);
                    }
                }
            }
            if dist <= 48.0 && !has_gap {
                if store.unread_below_count.get_untracked() > 0 {
                    store.unread_below_count.set(0);
                    returned_to_bottom = true;
                }
                if !cid.is_nil() && store.needs_channel_read_sync(cid) {
                    returned_to_bottom = true;
                }
            }
            if returned_to_bottom && !has_gap {
                store.mark_active_channel_read_if_visible();
            }
            let can_show_date_pill = settled
                && !suppress_up_ui
                && hover_gate.is_scrolling()
                && ev.content_size.height.0 > ev.size.height.0 + 64.0
                && ev.offset.y.0 > 24.0
                && (!top_row_has_inline_date.get() || ev.offset.y.0 > 48.0);
            if can_show_date_pill {
                if !floating_date_visible.get_untracked() {
                    floating_date_visible.set(true);
                }
                floating_date_gen.with(|n| *n = n.wrapping_add(1));
                let should_spawn = floating_date_timer_running.with(|running| {
                    if *running {
                        false
                    } else {
                        *running = true;
                        true
                    }
                });
                if should_spawn {
                    stream_owner.run(|| {
                        drop(nsh_core::prelude::spawn(async move {
                            loop {
                                let Some(g_before) = floating_date_gen.try_with(|n| *n) else {
                                    return;
                                };
                                nsh_core::prelude::timer(std::time::Duration::from_millis(950)).await;
                                let settled_idle = floating_date_gen.try_with(|n| *n == g_before);
                                match settled_idle {
                                    Some(true) => {
                                        let _ = floating_date_timer_running.try_with(|r| *r = false);
                                        let _ = floating_date_visible.try_set(false);
                                        return;
                                    }
                                    Some(false) => continue,
                                    None => return,
                                }
                            }
                        }));
                    });
                }
            } else if ev.offset.y.0 <= 12.0 && floating_date_visible.get_untracked() {
                floating_date_visible.set(false);
            }
            if settled
                && follow_state.with(|st| {
                    st.should_auto_load_older(
                        cid,
                        ev.offset.y.0,
                        ev.content_size.height.0,
                        ev.size.height.0,
                        dist,
                        suppress_up_ui,
                        moved_up,
                    )
                })
                && store.is_live_connected_untracked()
                && store.has_more_history.get_untracked()
                && !store.history_loading.get_untracked()
                && !store.history_load_error.get_untracked()
                && store.scroll_to_message_request.get_untracked().is_none()
                && store.jump_context_loading.get_untracked().is_none()
                && let Some(seq) = store.active_channel_messages_memo.with_untracked(|v| v.first().map(|m| m.seq).filter(|&s| s > 1))
            {
                crate::live_api::load_older_messages(store, cid, seq);
            }
        });
        vfeed = match mount_target {
            Some(
                InitialScrollTarget::FirstUnread(idx)
                | InitialScrollTarget::SavedAnchor(idx)
                | InitialScrollTarget::ExplicitJump(Some(idx)),
            ) => vfeed.initial_scroll_index(idx),
            Some(InitialScrollTarget::ExplicitJump(None)) => vfeed,
            Some(InitialScrollTarget::Bottom) | None => vfeed.initial_scroll_at_end(),
        };
        view()
            .relative()
            .size_full()
            .flex_col()
            .child(vfeed)
            .child(render_floating_date_pill(
                store,
                floating_date_visible,
                floating_date_label,
            ))
    };
    pub fn message_stream(store: ClientStore) -> View => {
        let profile = store.viewport.get_untracked();
        let shared_scroll_snap: Stored<Option<(Uuid, Uuid, f32)>> = stored(None);
        let active_cid_memo = computed(move || store.active_channel_id.get());
        // Persist the outgoing channel's scroll anchor in a dedicated `effect` rather than
        // mutating reactive Signals inside the `dynamic` view builder closure.
        effect(move || {
            let cid = active_cid_memo.get();
            if let Some((prev_cid, prev_mid, prev_dist)) = shared_scroll_snap.get()
                && prev_cid != cid
            {
                shared_scroll_snap.replace(None);
                if !prev_cid.is_nil() && prev_dist > 180.0 {
                    store.save_channel_scroll_anchor(prev_cid, Some(prev_mid));
                }
            }
        });
        let vfeed_slot = dynamic(move || {
            let cid = active_cid_memo.get();
            render_channel_virtual_list(store, cid, shared_scroll_snap)
                .key(format!("stream-ch-{cid}"))
        });

        let feed = view()
            .relative()
            .flex_1()
            .min_h(px(0.0))
            .w_full()
            .overflow_hidden()
            .child(vfeed_slot)
            .child(render_message_stream_skeleton(store))
            .child(render_empty_channel(store));
        let ms_bar = when(move || !store.multi_select_ids.with(HashSet::is_empty), move || {
            let copy_cb = move || {
                let merged = store.multi_select_ids.with_untracked(|ids| store.messages.with_untracked(|all| {
                    all.iter().filter(|m| ids.contains(&m.id)).map(|m| format!("{}: {}", m.sender_name, m.body)).collect::<Vec<_>>().join("\n")
                }));
                copy_with_toast(store, merged, store.t("nshToastCopiedSelected").to_string());
                store.multi_select_ids.set(HashSet::new());
            };
            let bar = ui_row(0.0).w_full().px(px(16.0)).py(px(8.0)).bg(P::accent_soft()).border_t_1().border_color(P::accent_border()).justify_between()
                .child(ui_txt(move || store.tr_args("nshMultiSelectCount", &[("count", &store.multi_select_ids.with(HashSet::len).to_string())]), T::SUBHEAD, FontWeight::SEMIBOLD, P::accent()))
                .child(ui_row(8.0)
                    .child(oarchat_button("multiselect-copy-btn", store.t("nshMultiSelectMergeCopy"), V::Secondary, profile, copy_cb))
                    .child(oarchat_button("multiselect-clear-btn", store.t("cancel"), V::Ghost, profile, move || store.multi_select_ids.set(HashSet::new()))));
            enter_bar_up(bar, profile.reduce_motion)
        });
        let maint = dynamic(move || {
            let Some(msg) = store.maintenance_banner.get() else { return view(); };
            let banner = ui_row(0.0).test_id("workspace-maintenance-banner").w_full().px(px(16.0)).py(px(7.0))
                .bg(P::amber_soft()).border_b_1().border_color(P::amber_border()).justify_between()
                .child(ui_txt(msg, T::CAPTION, FontWeight::MEDIUM, P::amber_text()))
                .child(ui_pressable("", move || store.maintenance_banner.set(None)).w(px(22.0)).h(px(22.0)).rounded(px(R::XS))
                    .hover(|s| s.opacity(0.75)).items_center().justify_center().child(tide_icon(I::Close, 13.0, P::amber_text())));
            enter_surface_fade(banner, store.viewport.get_untracked().reduce_motion)
        });
        let btm_pill = when(move || store.unread_below_count.get() > 0 || store.show_scroll_to_bottom.get() || store.channel_has_newer_gap.get() == Some(store.active_channel_id.get()), move || {
            let on_jump_btm = move || {
                shared_scroll_snap.replace(None);
                let cid = store.active_channel_id.get_untracked();
                let had_gap = !cid.is_nil() && store.channel_has_newer_gap.get_untracked() == Some(cid);
                let live = store.is_live_connected_untracked();
                batch(|| {
                    store.save_channel_scroll_anchor(cid, None);
                    store.unread_below_count.set(0);
                    store.first_unread_message_id.set(None);
                    store.pending_unread_read_seq.set(None);
                    store.show_scroll_to_bottom.set(false);
                    store.scroll_to_message_request.set(None);
                    store.jump_context_loading.set(None);
                    store.invalidate_jump_context_requests();
                    if had_gap && live {
                        store.channel_has_newer_gap.set(None);
                    }
                    store.scroll_to_bottom_animate.set(!had_gap);
                    store.scroll_to_bottom_seq.set(store.scroll_to_bottom_seq.get_untracked().wrapping_add(1));
                });
                if had_gap {
                    if live {
                        crate::live_api::fetch_channel_messages(store, cid, None);
                    }
                } else if !cid.is_nil() {
                    crate::live_api_ext::mark_channel_read_live(store, cid);
                }
            };
            render_scroll_to_bottom_fab(
                store,
                "scroll-to-bottom-pill",
                ScrollToBottomScope::Channel,
                store.unread_below_count,
                on_jump_btm,
            )
        });
        let typing = when(move || store.typing_indicator.get().is_some(), move || {
            view().px(px(20.0)).py(px(4.0)).child(text(move || store.typing_indicator.get().unwrap_or_default()).text_size(px(T::MICRO)).text_color(P::ink3()))
        });
        let sched_bar = crate::stream_cards::render_channel_scheduled_banner(store);
        let eph_dock = crate::stream_cards::render_ephemeral_dock(store);
        view().relative().flex_1().min_h(px(0.0)).w_full().overflow_hidden().flex_col()
            .child(maint).child(sched_bar).child(feed).child(eph_dock).child(typing).child(ms_bar).child(btm_pill)
    };
    pub(crate) fn render_editing_status_badge(store: ClientStore) -> View => {
        ui_row(3.0)
            .test_id("msg-editing-badge")
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(4.0))
            .bg(P::accent_soft())
            .border_1()
            .border_color(P::accent_border())
            .child(tide_icon(I::Edit, 10.0, P::accent()))
            .child(
                ui_txt(store.t("inlineEditBadge"), 11.0, FontWeight::SEMIBOLD, P::accent())
                    .line_height(px(13.0)),
            )
    };
    pub(crate) fn render_inline_edit_card(store: ClientStore, mid: Uuid) -> View => {
        if store.inline_edit_composing.get_untracked() {
            store.inline_edit_composing.set(false);
        }
        let vf = store.viewport_flags_memo.get_untracked();
        let touch = vf.is_touch_or_compact;
        let is_mac = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
        let ed_handle = crate::composer_editor::CompactEditorHandle::new();
        let can_save = computed(move || {
            let over_limit = store.inline_edit_draft.with(|d| d.trim().chars().count())
                > store.effective_max_message_chars();
            if over_limit {
                return false;
            }
            store.inline_edit_composing.get()
                || store.inline_edit_draft.with(|d| !d.trim().is_empty())
        });
        let input_area = view()
            .w_full()
            .px(px(12.0))
            .pt(px(8.0))
            .pb(px(6.0))
            .child(crate::composer_editor::compact_markdown_editor_ext(
                store,
                "inline-edit-input",
                ed_handle,
                store.inline_edit_draft,
                store.inline_edit_composing,
                store.tr("nshComposerEditing"),
                touch,
                [26.0, 34.0][touch as usize],
                220.0,
                None,
                true,
                Rc::new(move || {
                    store.inline_edit_composing.set(false);
                    store.commit_inline_edit();
                }),
                Some(Rc::new(move || store.cancel_inline_edit())),
            ));
        let kbd_hint = dynamic(move || {
            let _loc = store.locale.get();
            let txt = if store.enter_to_send.get() {
                store.tr("inlineEditHint")
            } else {
                let mod_lbl = if is_mac { "⌘" } else { "Ctrl" };
                store.tr_args("inlineEditHintMod", &[("mod", mod_lbl)])
            };
            text(txt)
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(P::ink3())
                .truncate()
        });
        let btn_h = [28.0, 44.0][touch as usize];
        let btn_min_w = [0.0, 44.0][touch as usize];
        let cancel_btn = ui_pressable("inline-edit-cancel", move || store.cancel_inline_edit())
            .flex_shrink_0()
            .min_w(px(btn_min_w))
            .h(px(btn_h))
            .px(px(10.0))
            .rounded(px(7.0))
            .bg(P::transparent())
            .hover(|st| st.bg(P::well()))
            .active(|st| st.opacity(0.84))
            .items_center()
            .justify_center()
            .child(ui_txt(store.t("cancel"), 12.0, FontWeight::MEDIUM, P::ink2()).line_height(px(15.0)));
        let save_btn = ui_pressable("inline-edit-save", move || {
            if !can_save.get_untracked() {
                return;
            }
            ed_handle.commit_ime_and_run(
                store.markdown_source_mode.get_untracked(),
                store.inline_edit_composing,
                move || store.inline_editing_message_id.get_untracked() == Some(mid),
                move || store.commit_inline_edit(),
            );
        })
        .flex_shrink_0()
        .min_w(px(btn_min_w))
        .h(px(btn_h))
        .px(px(12.0))
        .rounded(px(7.0))
        .bg(move || {
            if !can_save.get() {
                P::well()
            } else if store.overlay.get().is_some() {
                P::subtle()
            } else {
                P::brand_surface()
            }
        })
        .border_1()
        .border_color(move || {
            if !can_save.get() || store.overlay.get().is_some() {
                P::line()
            } else {
                P::transparent()
            }
        })
        .hover(move |st| {
            st.bg(move || {
                if !can_save.get() || store.overlay.get().is_some() {
                    P::well()
                } else {
                    P::brand_surface_deep()
                }
            })
        })
        .active(|st| st.opacity(0.88))
        .items_center()
        .justify_center()
        .child(
            ui_txt(store.t("save"), 12.0, FontWeight::SEMIBOLD, P::on_brand())
                .text_color(move || {
                    if !can_save.get() {
                        P::ink4()
                    } else if store.overlay.get().is_some() {
                        P::ink()
                    } else {
                        P::on_brand()
                    }
                })
                .line_height(px(15.0)),
        );
        let edit_counter = crate::composer::render_quiet_char_counter(
            store,
            "inline-edit-char-counter",
            store.inline_edit_draft,
            touch,
        );
        let footer = ui_row(8.0)
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .justify_between()
            .items_center()
            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().child(kbd_hint))
            .child(
                ui_row(6.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(edit_counter)
                    .child(cancel_btn)
                    .child(save_btn),
            );
        view()
            .test_id(&format!("inline-editor-{mid}"))
            .w_full()
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::accent_border())
            .shadow_sm()
            .transition()
            .focus_within(|s| s.border_color(P::accent()))
            .overflow_hidden()
            .flex_col()
            .child(input_area)
            .child(footer)
    };
    fn inline_edit_message_row(store: ClientStore, msg: ChatMessageItem, collapsed_sender: bool) -> View => {
        let p = store.viewport.get_untracked();
        let (mid, compact) = (
            msg.id,
            store.density.get_untracked() == MessageDensity::Compact && !p.is_touch && p.width >= 720.0,
        );
        let vf = store.viewport_flags_memo.get_untracked();
        let (ssz, touch) = (
            T::scaled([T::CHAT_SENDER_DESKTOP, T::CHAT_SENDER_MOBILE][p.is_touch as usize], p.text_scale),
            vf.is_touch_or_compact,
        );
        let t_str = oarchat_i18n::formatters::format_chat_time(msg.created_at);
        let asz = [32.0, 20.0][compact as usize];
        let gutter: AnyElement = if collapsed_sender {
            view()
                .w(px(asz))
                .h(px(26.0))
                .flex_shrink_0()
                .items_center()
                .justify_center()
                .child(text(t_str.clone()).text_size(px(11.0)).tabular_nums().text_color(P::ink4()))
                .into_element()
        } else if msg.is_webhook {
            view()
                .flex_shrink_0()
                .w(px(asz))
                .h(px(asz))
                .rounded(px(R::MD))
                .bg(P::accent_soft())
                .border_1()
                .border_color(P::accent_border())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Bot, [17.0, 12.0][compact as usize], P::accent()))
                .into_element()
        } else {
            let live_edit_av = store.resolve_user_avatar_ref_untracked(
                msg.sender_id,
                &msg.sender_name,
                msg.sender_avatar_url.as_deref(),
            );
            let av = store.resolved_avatar_shared(live_edit_av.as_deref());
            let uid = store
                .member_index_memo
                .with_untracked(|idx| idx.resolve(msg.sender_id, &msg.sender_name).map(|m| m.id))
                .or(msg.sender_id);
            let on = uid.is_some_and(|u| store.is_user_online_untracked(u));
            view()
                .flex_shrink_0()
                .child(tide_avatar_shared(&msg.sender_name, av.as_ref(), asz, false, Some(on)))
                .into_element()
        };

        let mut col = ui_col(5.0).flex_1().min_w(px(0.0));
        if !collapsed_sender {
            let unset = store.t("settingsAccountTitleUnset");
            let is_me = msg.sender_id.is_some() && msg.sender_id == store.current_user_id.get_untracked();
            let mm = (!msg.is_webhook).then(|| {
                store.member_index_memo.with_untracked(|idx| {
                    idx.resolve(msg.sender_id, &msg.sender_name).map(|m| {
                        let t = m.title.trim();
                        (m.id, (!t.is_empty() && t != unset).then(|| t.to_string()), m.active_status())
                    })
                })
            }).flatten();
            let m_uid = mm.as_ref().map(|(id, _, _)| *id).or(msg.sender_id);
            let r_title = mm.as_ref().and_then(|(_, t, _)| t.clone())
                .or_else(|| is_me.then(|| store.current_user_title.with_untracked(|mt| {
                    let t = mt.trim();
                    (!t.is_empty() && t != unset).then(|| t.to_string())
                })).flatten())
                .or_else(|| msg.sender_title.as_deref().map(str::trim).filter(|x| !x.is_empty() && *x != unset).map(str::to_string));
            let r_stat = mm.and_then(|(_, _, st)| st)
                .or_else(|| is_me.then(|| store.active_user_status().map(|(e, t, _)| (e, t))).flatten());
            let mut hrow = ui_row(6.0).w_full().flex_wrap()
                .child(ui_txt(msg.sender_name.clone(), ssz, FontWeight::SEMIBOLD, P::ink()));
            if msg.is_webhook {
                hrow = hrow.child(
                    ui_row(3.0).px(px(5.0)).py(px(1.5)).rounded(px(4.0))
                        .bg(P::accent_soft()).border_1().border_color(P::accent_border())
                        .child(tide_icon(I::Bot, 10.5, P::accent()))
                        .child(
                            ui_txt(store.t("nshBotBadge"), 10.5, FontWeight::BOLD, P::accent())
                                .font_family(TideFontFamilies::MONO)
                                .line_height(px(14.0))
                                .letter_spacing(px(0.4)),
                        ),
                );
            }
            if let Some(ref ts) = r_title { hrow = hrow.child(render_sender_title_badge(m_uid, Some(ts.as_str()))); }
            if let Some((ref em, ref tx)) = r_stat { hrow = hrow.child(render_sender_status_badge(m_uid, em, tx)); }
            hrow = hrow
                .child(text(t_str).text_size(px(T::CAPTION)).tabular_nums().text_color(P::ink3()))
                .child(render_editing_status_badge(store));
            col = col.child(hrow);
        }
        if let Some(ref q) = msg.reply_to {
            col = col.child(render_quoted_message_preview(store, msg.channel_id, q, touch));
        }
        col = col.child(render_inline_edit_card(store, mid));
        if !msg.attachments.is_empty() {
            col = col.child(crate::attachments::render_message_attachments_with_origin(
                store,
                &msg.attachments,
                touch,
                Some(crate::state::PreviewOrigin {
                    channel_id: msg.channel_id,
                    message_id: msg.stable_key(),
                    parent_id: msg.parent_id,
                }),
            ));
        }

        view()
            .test_id(&format!("msg-row-{mid}"))
            .relative()
            .w_full()
            .px(px([8.0, 6.0][touch as usize]))
            .py(px([7.0, 5.0][compact as usize]))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .flex_row()
            .items_start()
            .gap(px([11.0, 9.0][touch as usize]))
            .child(gutter)
            .child(col)
    };
    fn hover_emoji_btn(s: ClientStore, stable_key: Uuid, cmid: Memo<Option<Uuid>>, idx: usize, em: String) -> View => {
        let tip = oarchat_i18n::emoji_catalog::emoji_catalog()
            .lookup(&em)
            .map(|e| SharedString::from(e.label(s.locale.get_untracked()).to_string()));
        let em_click = em.clone();
        let mut btn = ui_pressable(&format!("hover-rx-{idx}"), move || {
            s.toggle_reaction(cmid.get_untracked().unwrap_or(stable_key), &em_click);
        })
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(R::XS))
        .hover(|st| st.bg(row_hover_wash()))
        .active(|st| st.scale(0.90).opacity(1.0).bg(icon_btn_press_wash()))
        .items_center()
        .justify_center()
        .child(text(em).text_size(px(13.0)));
        if let Some(lbl) = tip {
            btn = btn.tooltip(oarchat_tooltip(lbl));
        }
        btn
    };
    fn hover_icon_btn(id: &str, ic: I, tip: &'static str, s: ClientStore, cb: impl Fn() + 'static) -> View => {
        ui_pressable(id, cb).w(px(26.0)).h(px(26.0)).rounded(px(R::XS))
            .hover(|st| st.bg(row_hover_wash())).active(|st| st.opacity(1.0).bg(icon_btn_press_wash()))
            .tooltip(oarchat_tooltip(SharedString::from(s.t(tip))))
            .items_center().justify_center().child(tide_icon(ic, 14.0, P::ink2()))
    };
    fn hover_text_btn(id: &str, ic: I, lbl_key: &'static str, tip_key: &'static str, s: ClientStore, cb: impl Fn() + 'static) -> View => {
        ui_pressable(id, cb).h(px(24.0)).px(px(7.5)).rounded(px(6.0)).bg(P::subtle())
            .hover(|st| st.bg(icon_btn_press_wash())).active(|st| st.opacity(0.86))
            .tooltip(oarchat_tooltip(SharedString::from(s.t(tip_key))))
            .flex_row().items_center().gap(px(4.0))
            .child(tide_icon(ic, 14.0, P::ink()))
            .child(ui_txt(s.t(lbl_key), 12.0, FontWeight::SEMIBOLD, P::ink()).line_height(px(14.0)))
    };
    fn render_reactions_bar_live(
        s: ClientStore,
        stable_key: Uuid,
        cmid: Memo<Option<Uuid>>,
        slot_live: Memo<Option<RowLiveMetaRef>>,
        touch: bool,
        rx_add_anchor: ElementRef,
        rx_add_active: Memo<bool>,
    ) -> impl IntoElement => {
        let rx_memo = computed(move || {
            slot_live.with(|r| {
                r.as_ref()
                    .filter(|x| x.0.stable_key == stable_key)
                    .map_or((stable_key, Vec::new()), |x| (x.0.id, x.0.reactions.clone()))
            })
        });
        dynamic(move || {
            let (mid, rxs) = rx_memo.get();
            if rxs.is_empty() { return view().key("rx-empty"); }
            let ch = [26.0, 30.0][touch as usize];
            let row = rxs.into_iter().fold(ui_row(6.0).key("rx-bar").w_full().flex_wrap().mt(px([6.0, 2.0][touch as usize])), |r, rx| {
                let (em, ec, mine, cnt) = (rx.emoji.clone(), rx.emoji, rx.mine, rx.count);
                let tid = format!("rx-{mid}-{em}");
                let on_click = move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.toggle_reaction(cmid.get_untracked().unwrap_or(mid), &ec);
                };
                if touch {
                    let chip = view().h(px(ch)).px(px(9.0)).rounded(px(R::FULL))
                        .bg([P::subtle(), P::accent_soft()][mine as usize])
                        .border_1().border_color([P::line(), P::accent_border()][mine as usize])
                        .flex_row().items_center().gap(px(4.5))
                        .child(text(em).text_size(px(14.0)))
                        .child(ui_txt(cnt.to_string(), T::CAPTION, [FontWeight::MEDIUM, FontWeight::SEMIBOLD][mine as usize], [P::ink2(), P::accent()][mine as usize]).tabular_nums());
                    r.child(ui_pressable(&tid, on_click).min_w(px(44.0)).min_h(px(44.0)).items_center().justify_center().child(chip))
                } else {
                    r.child(ui_pressable(&tid, on_click).h(px(ch)).px(px(9.0)).rounded(px(R::FULL))
                        .bg([P::subtle(), P::accent_soft()][mine as usize])
                        .border_1().border_color([P::line(), P::accent_border()][mine as usize])
                        .hover(move |st| st.bg([P::paper2(), P::accent_soft()][mine as usize]).border_color([P::line_strong(), P::accent()][mine as usize]))
                        .flex_row().items_center().gap(px(4.5))
                        .child(text(em).text_size(px(14.0)))
                        .child(ui_txt(cnt.to_string(), T::CAPTION, [FontWeight::MEDIUM, FontWeight::SEMIBOLD][mine as usize], [P::ink2(), P::accent()][mine as usize]).tabular_nums()))
                }
            });
            let add_tid = format!("rx-add-{mid}");
            let add_cb = move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                open_emoji_for_msg_at(
                    s,
                    cmid.get_untracked().unwrap_or(mid),
                    ReactionPickerAnchor::ReactionAddChip,
                );
            };
            if touch {
                let chip = view().h(px(ch)).px(px(8.0)).rounded(px(R::FULL)).bg(P::subtle()).border_1().border_color(P::line())
                    .flex_row().items_center().gap(px(2.0))
                    .child(tide_icon(I::Smile, 13.0, P::ink3())).child(tide_icon(I::Plus, 10.0, P::ink3()));
                row.child(ui_pressable(&add_tid, add_cb).element_ref(&rx_add_anchor).min_w(px(44.0)).min_h(px(44.0)).items_center().justify_center()
                    .tooltip(oarchat_tooltip(SharedString::from(s.t("addReactionTooltip")))).child(chip))
            } else {
                row.child(
                    ui_pressable(&add_tid, add_cb)
                        .element_ref(&rx_add_anchor)
                        .h(px(ch))
                        .px(px(8.0))
                        .rounded(px(R::FULL))
                        .bg(move || [P::subtle(), P::accent_soft()][rx_add_active.get() as usize])
                        .border_1()
                        .border_color(move || [P::line(), P::accent_border()][rx_add_active.get() as usize])
                        .hover(move |st| {
                            st.bg(move || [P::paper2(), P::accent_soft()][rx_add_active.get() as usize])
                                .border_color(move || [P::line_strong(), P::accent()][rx_add_active.get() as usize])
                        })
                        .tooltip(oarchat_tooltip(SharedString::from(s.t("addReactionTooltip"))))
                        .flex_row()
                        .items_center()
                        .gap(px(2.0))
                        .child(tide_icon(I::Smile, 13.0, move || [P::ink3(), P::accent()][rx_add_active.get() as usize]))
                        .child(tide_icon(I::Plus, 10.0, move || [P::ink3(), P::accent()][rx_add_active.get() as usize])),
                )
            }
        })
    };
    pub(crate) fn render_pending_outbox_pill(s: ClientStore, mid: Uuid, inline_trailing: bool) -> View => {
        let mut pill = ui_row(3.5)
            .test_id(&format!("msg-pending-pill-{mid}"))
            .flex_shrink_0()
            .select_none()
            .px(px(5.5))
            .py(px(1.5))
            .rounded(px(4.5))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .items_center()
            .child(tide_icon(I::Clock, 10.5, P::amber_text()))
            .child(
                ui_txt(s.t("nshPendingOutbox"), T::MICRO, FontWeight::MEDIUM, P::amber_text())
                    .line_height(px(14.0)),
            );
        if inline_trailing {
            pill = pill.ml(px(6.0));
        }
        pill
    };
    fn render_sender_meta_row(
        s: ClientStore,
        row: &MessageRowSnap,
        slot_live: Memo<Option<RowLiveMetaRef>>,
        ssz: f32,
    ) -> impl IntoElement => {
        let (stable_key, sid, sname, webhook, time_str) = (row.stable_key, row.sender_id, row.sender_name.clone(), row.is_webhook, row.time_str.clone());
        let sn_m = sname.clone();
        let mstate = computed(move || {
            let (cur_mid, pin, sav_m, pend_raw, st_m) = slot_live.with(|r| {
                r.as_ref()
                    .filter(|x| x.0.stable_key == stable_key)
                    .map_or((stable_key, false, false, false, None), |x| {
                        (x.0.id, x.0.pinned, x.0.saved, x.0.pending_outbox, x.0.sender_title.clone())
                    })
            });
            let pend = pend_raw
                && !s
                    .pending_outbox_grace_ids
                    .with(|g| g.contains(&stable_key) || g.contains(&cur_mid));
            let sav = sav_m || s.saved_ids.with(|set| set.contains(&cur_mid));
            let editing_now = s.editing_message_id.get() == Some(cur_mid);
            if webhook { return (cur_mid, None, None, None, pin, sav, pend, editing_now); }
            let (unset, is_me) = (s.t("settingsAccountTitleUnset"), sid.is_some() && sid == s.current_user_id.get());
            let mm = s.member_index_memo.with(|idx| idx.resolve(sid, &sn_m).map(|m| {
                let t = m.title.trim();
                (m.id, (!t.is_empty() && t != unset).then(|| t.to_string()), m.active_status())
            }));
            let m_uid = mm.as_ref().map(|(id, _, _)| *id);
            let r_title = mm.as_ref().and_then(|(_, t, _)| t.clone())
                .or_else(|| is_me.then(|| s.current_user_title.with(|mt| {
                    let t = mt.trim();
                    (!t.is_empty() && t != unset).then(|| t.to_string())
                })).flatten())
                .or_else(|| st_m.as_deref().map(str::trim).filter(|x| !x.is_empty() && *x != unset).map(str::to_string));
            let r_stat = mm.and_then(|(_, _, st)| st)
                .or_else(|| is_me.then(|| s.active_user_status().map(|(e, t, _)| (e, t))).flatten());
            (cur_mid, m_uid, r_title, r_stat, pin, sav, pend, editing_now)
        });
        dynamic(move || {
            let (mid, m_uid, r_title, r_stat, pin, sav, pend, editing_now) = mstate.get();
            let cn = sname.clone();
            let mut nbtn = ui_txt(sname.clone(), ssz, FontWeight::SEMIBOLD, P::ink())
                .test_id(&format!("msg-sender-name-{mid}"));
            if !webhook && m_uid.is_some() {
                nbtn = nbtn.role(AccessibilityRole::Button).cursor_pointer().hover(|st| st.opacity(0.75))
                    .on_press(move |_: &()| s.open_member_profile(sid, &cn));
            }
            let mut row = ui_row(6.0).w_full().flex_wrap().child(nbtn);
            if webhook {
                row = row.child(
                    ui_row(3.0).test_id(&format!("msg-bot-badge-{mid}")).px(px(5.0)).py(px(1.5)).rounded(px(4.0))
                        .bg(P::accent_soft()).border_1().border_color(P::accent_border())
                        .child(tide_icon(I::Bot, 10.5, P::accent()))
                        .child(
                            ui_txt(s.t("nshBotBadge"), 10.5, FontWeight::BOLD, P::accent())
                                .font_family(TideFontFamilies::MONO)
                                .line_height(px(14.0))
                                .letter_spacing(px(0.4)),
                        ),
                );
            }
            row = row.child(crate::stream_cards::render_internal_note_badge_el(s, stable_key));
            if let Some(ref ts) = r_title { row = row.child(render_sender_title_badge(m_uid.or(sid), Some(ts.as_str()))); }
            if let Some((ref em, ref tx)) = r_stat { row = row.child(render_sender_status_badge(m_uid.or(sid), em, tx)); }
            row = row.child(text(time_str.clone()).text_size(px(T::CAPTION)).tabular_nums().text_color(P::ink3()));
            if editing_now { row = row.child(render_editing_status_badge(s)); }
            if pin { row = row.child(tide_icon(I::Pin, 11.5, P::accent())); }
            if sav { row = row.child(tide_icon(I::Saved, 11.5, P::accent())); }
            if pend { row = row.child(render_pending_outbox_pill(s, mid, false)); }
            row
        })
    };
    fn render_collapsed_status_row(
        s: ClientStore,
        stable_key: Uuid,
        slot_live: Memo<Option<RowLiveMetaRef>>,
        under_edited: UnderEditedMode,
        text_scale: f32,
        touch: bool,
    ) -> impl IntoElement => {
        let cstate = computed(move || {
            let (cur_mid, ed_at, pin, sav_m) = slot_live.with(|r| {
                r.as_ref()
                    .filter(|x| x.0.stable_key == stable_key)
                    .map_or((stable_key, None, false, false), |x| {
                        (x.0.id, x.0.edited_at, x.0.pinned, x.0.saved)
                    })
            });
            let sav = sav_m || s.saved_ids.with(|set| set.contains(&cur_mid));
            let editing_now = s.editing_message_id.get() == Some(cur_mid);
            let show_ed = under_edited.is_active() && !editing_now;
            (cur_mid, show_ed, ed_at, pin, sav, editing_now)
        });
        when(
            move || {
                let (_, show_ed, _, pin, sav, editing_now) = cstate.get();
                editing_now || show_ed || pin || sav
            },
            move || {
                dynamic(move || {
                    let (mid, show_ed, ed_at, pin, sav, editing_now) = cstate.get();
                    let mut row = ui_row(6.0)
                        .test_id(&format!("msg-collapsed-status-{mid}"))
                        .w_full()
                        .flex_wrap()
                        .pt(px(2.0));
                    if editing_now {
                        row = row.child(render_editing_status_badge(s));
                    }
                    if show_ed {
                        row = row.child(render_edited_indicator(
                            s,
                            mid,
                            ed_at,
                            text_scale,
                            touch,
                            false,
                        ));
                    }
                    if pin {
                        row = row.child(tide_icon(I::Pin, 11.5, P::accent()));
                    }
                    if sav {
                        row = row.child(tide_icon(I::Saved, 11.5, P::accent()));
                    }
                    row
                })
            },
        )
    };
    pub(crate) fn should_fold_long_message(body: &str, touch: bool) -> bool => {
        let trimmed = body.trim();
        if trimmed.is_empty() {
            return false;
        }
        let (char_thresh, line_thresh) = if touch { (1_500usize, 18usize) } else { (2_000usize, 24usize) };
        if trimmed.chars().count() > char_thresh {
            return true;
        }
        // Account for native Markdown code-block and spoiler folding so short
        // rich-Markdown messages are never double-folded by the outer long-message fold.
        let mut effective_lines = 0usize;
        let mut in_fence = false;
        let mut fence_is_spoiler = false;
        let mut fence_lines = 0usize;
        for line in trimmed.lines() {
            let t = line.trim();
            if let Some(rest) = t.strip_prefix("```") {
                if !in_fence {
                    in_fence = true;
                    fence_is_spoiler = rest
                        .trim_start()
                        .to_ascii_lowercase()
                        .starts_with("spoiler");
                    fence_lines = 0;
                } else {
                    effective_lines += if fence_is_spoiler { 1 } else { fence_lines.min(8) };
                    in_fence = false;
                    fence_is_spoiler = false;
                    fence_lines = 0;
                }
                continue;
            }
            if in_fence {
                if !t.is_empty() {
                    fence_lines += 1;
                }
            } else if !t.is_empty() {
                effective_lines += 1;
            }
        }
        if in_fence {
            effective_lines += if fence_is_spoiler { 1 } else { fence_lines.min(8) };
        }
        effective_lines > line_thresh
    };
    pub(crate) fn collapsed_long_message_excerpt(body: &str, touch: bool) -> String => {
        let trimmed = body.trim();
        let (max_lines, max_chars) = if touch { (9usize, 800usize) } else { (12usize, 1_200usize) };
        let mut out = String::new();
        let mut chars_used = 0usize;
        for (idx, line) in trimmed.lines().enumerate() {
            if idx >= max_lines {
                break;
            }
            let sep = usize::from(idx > 0);
            let line_chars = line.chars().count();
            if chars_used + sep + line_chars > max_chars {
                let remain = max_chars.saturating_sub(chars_used + sep);
                if idx > 0 {
                    out.push('\n');
                }
                if remain > 0 {
                    let slice: String = line.chars().take(remain).collect();
                    out.push_str(slice.trim_end());
                }
                out.push('\u{2026}');
                break;
            }
            if idx > 0 {
                out.push('\n');
                chars_used += 1;
            }
            out.push_str(line);
            chars_used += line_chars;
        }
        oarchat_markdown::close_unclosed_code_block_if_needed(out.trim_end())
    };
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_seamless_long_message_body(
        store: ClientStore,
        stable_key: Uuid,
        full_body: String,
        body_size: f32,
        body_lh: f32,
        text_scale: f32,
        can_toggle_tasks: bool,
        allow_inline_select: bool,
        hover_gate: Option<StreamHoverGate>,
        has_no_atts: bool,
        inline_edited_fn: Option<Rc<dyn Fn() -> View>>,
        touch: bool,
        mdk: (u64, u64),
        cached_entry_present: bool,
    ) -> View => {
        let copy_body = full_body.clone();
        let excerpt = collapsed_long_message_excerpt(&full_body, touch);
        let ek = ClientStore::markdown_content_key(&excerpt);
        if !store.parsed_markdown_cache.contains_key_untracked(&ek) {
            schedule_markdown_parse(store, vec![(ek, excerpt.clone())]);
        }
        if !cached_entry_present {
            schedule_markdown_parse(store, vec![(mdk, full_body.clone())]);
        }
        let char_count = full_body.trim().chars().count();
        let line_count = full_body.trim().lines().count().max(1);
        let chars_s = crate::state::format_grouped_usize(char_count);
        let lines_s = crate::state::format_grouped_usize(line_count);
        let expanded = computed(move || store.expanded_long_messages.with(|s| s.contains(&stable_key)));
        let rm = store.reduce_motion_memo.get_untracked();
        let toggle_btn = ui_pressable(&format!("msg-long-toggle-{stable_key}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.toggle_long_message_expanded(stable_key);
        })
        .flex_shrink_0()
        .min_h(px([26.0, 36.0][touch as usize]))
        .px(px(9.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .hover(|st| st.bg(P::well()).border_color(P::line_strong()))
        .flex_row()
        .items_center()
        .gap(px(4.5))
        .child(
            view()
                .flex_shrink_0()
                .rotate(move || deg(if expanded.get() { 180.0 } else { 0.0 }))
                .transition_transform()
                .duration(M::duration(M::CONTROL_MS, rm))
                .ease_bezier(
                    M::EASE_OUT_CUBIC[0],
                    M::EASE_OUT_CUBIC[1],
                    M::EASE_OUT_CUBIC[2],
                    M::EASE_OUT_CUBIC[3],
                )
                .child(tide_icon(I::ChevronDown, 12.5, move || {
                    if expanded.get() { P::ink2() } else { P::accent() }
                })),
        )
        .child(
            text(move || {
                let _loc = store.locale.get();
                store.tr(if expanded.get() { "msgLongCollapse" } else { "msgLongExpand" })
            })
            .text_size(px(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(move || if expanded.get() { P::ink2() } else { P::accent() }),
        );
        let copy_btn = ui_pressable(&format!("msg-long-copy-{stable_key}"), move || {
            let cp = copy_body.clone();
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let write = set_clipboard_text(cp);
            crate::live_api::spawn_app(async move {
                if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                    store.show_toast(store.tr("toastCopyFailed"), OpsToastTone::Warning);
                } else {
                    store.show_toast(store.tr("msgLongCopiedToast"), OpsToastTone::Success);
                }
            });
        })
        .flex_shrink_0()
        .min_h(px([26.0, 36.0][touch as usize]))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::transparent())
        .hover(|st| st.bg(P::subtle()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::Copy, 11.5, P::ink3()))
        .child(
            text(move || {
                let _loc = store.locale.get();
                store.tr("msgLongCopyAll")
            })
            .text_size(px(11.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(P::ink2()),
        );
        let stats_lbl = text(move || {
            let _loc = store.locale.get();
            store.tr_args("msgLongStats", &[("chars", &chars_s), ("lines", &lines_s)])
        })
        .text_size(px(11.5))
        .tabular_nums()
        .text_color(P::ink3())
        .truncate();
        let action_bar = ui_row(8.0)
            .w_full()
            .pt(px(6.0))
            .mt(px(2.0))
            .border_t_1()
            .border_color(move || if expanded.get() { P::transparent() } else { P::line() })
            .items_center()
            .flex_wrap()
            .select_none()
            .child(toggle_btn)
            .child(stats_lbl)
            .child(copy_btn);
        let body_dyn = dynamic(move || {
            let exp = expanded.get();
            let rendered_text = if exp { full_body.clone() } else { excerpt.clone() };
            let sfx = exp.then(|| inline_edited_fn.clone()).flatten();
            view()
                .key(if exp { "long-msg-expanded" } else { "long-msg-collapsed" })
                .w_full()
                .child(render_parsed_message_body_with_suffix(
                    store,
                    stable_key,
                    rendered_text,
                    body_size,
                    body_lh,
                    text_scale,
                    can_toggle_tasks,
                    allow_inline_select,
                    hover_gate,
                    has_no_atts,
                    sfx,
                ))
        });
        ui_col(2.0)
            .test_id(&format!("msg-long-fold-{stable_key}"))
            .w_full()
            .child(body_dyn)
            .child(action_bar)
    };
    fn message_row(
        store: ClientStore,
        msg: &MessageRowSnap,
        cmid: Memo<Option<Uuid>>,
        slot_live: Memo<Option<RowLiveMetaRef>>,
        hover_gate: StreamHoverGate,
    ) -> View => {
        let p = store.viewport.get_untracked();
        let (stable_key, collapsed_sender, compact) = (
            msg.stable_key,
            msg.collapsed_sender,
            store.density.get_untracked() == MessageDensity::Compact && !p.is_touch && p.width >= 720.0,
        );
        let initial_mid = cmid.get_untracked().unwrap_or(stable_key);
        let cur_id = move || cmid.get_untracked().unwrap_or(stable_key);
        let vf = store.viewport_flags_memo.get_untracked();
        let (bsz, blh, touch) = (p.chat_body_size(), p.chat_line_height_px(), vf.is_touch_or_compact);
        let ssz = T::scaled([T::CHAT_SENDER_DESKTOP, T::CHAT_SENDER_MOBILE][p.is_touch as usize], p.text_scale);
        let time_str = msg.time_str.clone();

        let mdk = ClientStore::markdown_content_key(&msg.body);
        let cached_entry_init = store.parsed_markdown_cache.get_untracked(&mdk);
        let p_urls_init = cached_entry_init.as_ref().map(|e| (*e.preview_urls).clone());
        let has_no_atts = msg.attachments.is_empty();
        let can_toggle_tasks = match (store.current_user_id.get_untracked(), msg.sender_id) {
            (Some(me), Some(sid)) => me == sid,
            (None, None) => msg.sender_name == store.current_user_name.get_untracked(),
            _ => false,
        };
        let allow_inline_select = !p.is_touch;
        let has_body = !msg.body.trim().is_empty();
        let init_pending = slot_live.with_untracked(|r| {
            r.as_ref()
                .filter(|x| x.0.stable_key == stable_key)
                .is_some_and(|x| x.0.pending_outbox)
        });
        let pending_phase: Option<Memo<u8>> = init_pending.then(|| {
            computed(move || {
                let (cur_mid, pend) = slot_live.with(|r| {
                    r.as_ref()
                        .filter(|x| x.0.stable_key == stable_key)
                        .map_or((stable_key, false), |x| (x.0.id, x.0.pending_outbox))
                });
                if !pend {
                    0u8
                } else if store
                    .pending_outbox_grace_ids
                    .with(|g| g.contains(&stable_key) || g.contains(&cur_mid))
                {
                    1u8
                } else {
                    2u8
                }
            })
        });
        let show_edited = msg.edited && !msg.editing_now;
        let edited_at = msg.edited_at;
        let text_scale = p.text_scale;
        let inline_pending_active = collapsed_sender && pending_phase.is_some();
        let inline_edited_fn: Option<Rc<dyn Fn() -> View>> =
            if show_edited || inline_pending_active {
                Some(Rc::new(move || {
                    let mut r = ui_row(0.0).flex_shrink_0().items_center();
                    if show_edited {
                        r = r.child(render_edited_indicator(
                            store,
                            initial_mid,
                            edited_at,
                            text_scale,
                            touch,
                            true,
                        ));
                    }
                    if let Some(pp) = pending_phase
                        && collapsed_sender
                    {
                        r = r.child(when(
                            move || pp.get() == 2,
                            move || render_pending_outbox_pill(store, cur_id(), true),
                        ));
                    }
                    r
                }) as Rc<dyn Fn() -> View>)
            } else {
                None
            };
        let needs_top_pending_bar = if let Some(pp) = pending_phase
            && collapsed_sender
        {
            if !has_body {
                Some(computed(move || pp.get() == 2))
            } else if let Some(ref entry) = cached_entry_init {
                let inline_ok = !should_fold_long_message(&msg.body, touch)
                    && (entry_supports_inline_edited(entry, &msg.body, has_no_atts)
                        || (has_no_atts
                            && crate::link_preview::is_standalone_single_url_message(
                                &msg.body,
                                &entry.preview_urls,
                            )));
                (!inline_ok).then(|| computed(move || pp.get() == 2))
            } else {
                let body_tp = msg.body.clone();
                Some(computed(move || {
                    if pp.get() != 2 {
                        return false;
                    }
                    if should_fold_long_message(&body_tp, touch) {
                        return true;
                    }
                    store.parsed_markdown_cache.watch(mdk).is_some_and(|e| {
                        !entry_supports_inline_edited(&e, &body_tp, has_no_atts)
                            && !(has_no_atts
                                && crate::link_preview::is_standalone_single_url_message(
                                    &body_tp,
                                    &e.preview_urls,
                                ))
                    })
                }))
            }
        } else {
            None
        };
        let under_edited = if !show_edited {
            UnderEditedMode::None
        } else if !has_body {
            UnderEditedMode::Always
        } else if let Some(ref entry) = cached_entry_init {
            if entry_supports_inline_edited(entry, &msg.body, has_no_atts) {
                UnderEditedMode::None
            } else {
                UnderEditedMode::Always
            }
        } else {
            let body_ue = msg.body.clone();
            let ue_memo = computed(move || {
                store
                    .parsed_markdown_cache
                    .watch(mdk)
                    .is_some_and(|e| !entry_supports_inline_edited(&e, &body_ue, has_no_atts))
            });
            UnderEditedMode::Reactive(ue_memo)
        };
        let is_long_foldable = has_body && should_fold_long_message(&msg.body, touch);
        let body_inner = if !has_body {
            None
        } else if is_long_foldable {
            Some(render_seamless_long_message_body(
                store,
                stable_key,
                msg.body.clone(),
                bsz,
                blh,
                text_scale,
                can_toggle_tasks,
                allow_inline_select,
                Some(hover_gate),
                has_no_atts,
                show_edited.then(|| {
                    Rc::new(move || {
                        render_edited_indicator(store, initial_mid, edited_at, text_scale, touch, true)
                    }) as Rc<dyn Fn() -> View>
                }),
                touch,
                mdk,
                cached_entry_init.is_some(),
            ))
        } else if let Some(ref p_urls) = p_urls_init {
            Some(if has_no_atts && crate::link_preview::is_standalone_single_url_message(&msg.body, p_urls) {
                let pill = crate::link_preview::render_compact_message_link_pill(store, p_urls[0].clone(), touch);
                if let Some(pp) = pending_phase
                    && collapsed_sender
                {
                    ui_row(6.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .child(pill)
                        .child(when(
                            move || pp.get() == 2,
                            move || render_pending_outbox_pill(store, cur_id(), false),
                        ))
                } else {
                    pill
                }
            } else {
                render_parsed_message_body_with_suffix(
                    store, stable_key, msg.body.clone(), bsz, blh, text_scale,
                    can_toggle_tasks, allow_inline_select, Some(hover_gate),
                    has_no_atts, inline_edited_fn,
                )
            })
        } else {
            let body_c = msg.body.clone();
            let body_u = msg.body.clone();
            let standalone_url = computed(move || {
                if !has_no_atts {
                    return None;
                }
                let entry = store.parsed_markdown_cache.watch(mdk)?;
                crate::link_preview::is_standalone_single_url_message(&body_u, &entry.preview_urls)
                    .then(|| entry.preview_urls[0].clone())
            });
            schedule_markdown_parse(store, vec![(mdk, body_c.clone())]);
            Some(view().w_full().child(dynamic(move || {
                if let Some(url) = standalone_url.get() {
                    let pill = crate::link_preview::render_compact_message_link_pill(store, url, touch);
                    if let Some(pp) = pending_phase
                        && collapsed_sender
                    {
                        ui_row(6.0)
                            .w_full()
                            .flex_wrap()
                            .items_center()
                            .child(pill)
                            .child(when(
                                move || pp.get() == 2,
                                move || render_pending_outbox_pill(store, cur_id(), false),
                            ))
                    } else {
                        pill
                    }
                } else {
                    render_parsed_message_body_with_suffix(
                        store,
                        stable_key,
                        body_c.clone(),
                        bsz,
                        blh,
                        text_scale,
                        can_toggle_tasks,
                        allow_inline_select,
                        Some(hover_gate),
                        has_no_atts,
                        inline_edited_fn.clone(),
                    )
                }
            })))
        };

        let mut col = ui_col(2.0).flex_1().min_w(px(0.0));
        if !collapsed_sender {
            col = col.child(render_sender_meta_row(store, msg, slot_live, ssz));
        } else if let Some(show_top_pend) = needs_top_pending_bar {
            col = col.child(when(
                move || show_top_pend.get(),
                move || {
                    ui_row(6.0)
                        .w_full()
                        .pb(px(1.0))
                        .child(render_pending_outbox_pill(store, cur_id(), false))
                },
            ));
        }
        if let Some(pp) = pending_phase {
            col = col
                .transition_opacity()
                .duration(M::duration(M::MICRO_MS, p.reduce_motion))
                .opacity(move || if pp.get() > 0 { 0.65_f32 } else { 1.0_f32 });
        }
        if let Some(ref q) = msg.reply_to {
            col = col.child(render_quoted_message_preview(store, msg.channel_id, q, touch));
        }
        if let Some(body_inner) = body_inner {
            if allow_inline_select {
                col = col.child(body_inner.w_full().selectable(true));
            } else {
                // Mobile touch standard (WeChat / Lark / Slack / Telegram): disable competing inline
                // text selection inside chat stream so long-press cleanly opens MessageActionSheet,
                // and offer dedicated FreeCopyDialog for partial text selection & quoting.
                col = col.child(body_inner.select_none());
            }
        }
        col = col.child(crate::stream_cards::render_email_card_el(
            store,
            stable_key,
            msg.channel_id,
            touch,
        ));
        col = col.child(render_meeting_card_el(store, stable_key, &msg.body, touch));
        col = col.child(crate::stream_cards::render_structured_card_el(
            store,
            stable_key,
            touch,
        ));
        col = col.child(crate::notebook_view::render_notebook_card_el(
            store,
            stable_key,
            touch,
        ));
        col = col.child(crate::analytics_view::render_analytics_card_el(
            store,
            stable_key,
            touch,
        ));
        col = col.child(crate::monitor_view::render_monitor_card_el(
            store,
            stable_key,
            touch,
        ));
        col = col.child(crate::issues_view::render_inline_issue_chips_el(
            store,
            &msg.body,
        ));
        col = col.child(crate::issues_view::render_issue_card_el(
            store,
            stable_key,
            touch,
        ));
        if !msg.attachments.is_empty() {
            col = col.child(crate::attachments::render_message_attachments_with_origin(
                store,
                &msg.attachments,
                touch,
                Some(crate::state::PreviewOrigin {
                    channel_id: msg.channel_id,
                    message_id: cur_id(),
                    parent_id: None,
                }),
            ));
        }
        if let Some(p_urls) = p_urls_init {
            if !p_urls.is_empty() {
                let standalone = has_no_atts
                    && crate::link_preview::is_standalone_single_url_message(&msg.body, &p_urls);
                col = col.child(crate::link_preview::render_message_link_previews_for_urls_ext(
                    store, stable_key, p_urls, touch, standalone,
                ));
            }
        } else if body_may_contain_url(&msg.body) {
            let body_lp = msg.body.clone();
            let lp_memo = computed(move || {
                let entry = store.parsed_markdown_cache.watch(mdk)?;
                if entry.preview_urls.is_empty() {
                    return None;
                }
                let urls = (*entry.preview_urls).clone();
                let standalone = has_no_atts
                    && crate::link_preview::is_standalone_single_url_message(&body_lp, &urls);
                Some((urls, standalone))
            });
            col = col.child(when(
                move || lp_memo.with(Option::is_some),
                move || {
                    dynamic(move || {
                        let Some((urls, standalone)) = lp_memo.get() else {
                            return view();
                        };
                        crate::link_preview::render_message_link_previews_for_urls_ext(
                            store, stable_key, urls, touch, standalone,
                        )
                    })
                },
            ));
        }
        if collapsed_sender {
            col = col.child(render_collapsed_status_row(
                store,
                stable_key,
                slot_live,
                under_edited,
                text_scale,
                touch,
            ));
        } else {
            match under_edited {
                UnderEditedMode::None => {}
                UnderEditedMode::Always => {
                    col = col.child(
                        ui_row(6.0).w_full().pt(px(2.0)).child(render_edited_indicator(
                            store,
                            initial_mid,
                            edited_at,
                            text_scale,
                            touch,
                            false,
                        )),
                    );
                }
                UnderEditedMode::Reactive(ue_memo) => {
                    col = col.child(when(
                        move || ue_memo.get(),
                        move || {
                            ui_row(6.0).w_full().pt(px(2.0)).child(render_edited_indicator(
                                store,
                                initial_mid,
                                edited_at,
                                text_scale,
                                touch,
                                false,
                            ))
                        },
                    ));
                }
            }
        }
        let rx_add_anchor = element_ref();
        let hover_emoji_anchor = element_ref();
        let rx_picker_open = computed(move || {
            let mid = cmid.get().unwrap_or(stable_key);
            !vf.is_compact_shell
                && store.emoji_target_message_id.get() == Some(mid)
                && !matches!(
                    store.reaction_picker_anchor.get(),
                    ReactionPickerAnchor::None | ReactionPickerAnchor::ThreadContextMenu
                )
        });
        let rx_add_active = computed(move || {
            rx_picker_open.get()
                && store.reaction_picker_anchor.get() == ReactionPickerAnchor::ReactionAddChip
        });
        let hover_emoji_active = computed(move || {
            rx_picker_open.get()
                && store.reaction_picker_anchor.get() == ReactionPickerAnchor::HoverBar
        });

        col = col
            .child(when(
                move || {
                    slot_live.with(|r| {
                        r.as_ref()
                            .is_some_and(|x| x.0.stable_key == stable_key && !x.0.reactions.is_empty())
                    })
                },
                move || {
                    render_reactions_bar_live(
                        store,
                        stable_key,
                        cmid,
                        slot_live,
                        touch,
                        rx_add_anchor,
                        rx_add_active,
                    )
                },
            ))
            .child(when(
                move || {
                    slot_live.with(|r| {
                        r.as_ref()
                            .is_some_and(|x| x.0.stable_key == stable_key && x.0.reply_count > 0)
                    })
                },
                move || {
                    let rc_memo = computed(move || {
                        slot_live.with(|r| {
                            r.as_ref()
                                .filter(|x| x.0.stable_key == stable_key)
                                .map_or((stable_key, 0), |x| (x.0.id, x.0.reply_count))
                        })
                    });
                    dynamic(move || {
                        let (mid, c) = rc_memo.get();
                        if c == 0 { return view(); }
                        let tid = format!("thread-open-{mid}");
                        let pill = if touch {
                            let inner = view().h(px(34.0)).px(px(10.0)).rounded(px(R::SM)).bg(P::subtle()).border_1().border_color(P::line())
                                .flex_row().items_center().gap(px(6.0))
                                .child(tide_icon(I::Threads, 13.0, P::accent()))
                                .child(ui_txt(store.tr_plural("replyCount", c as i64, &[]), T::CAPTION, FontWeight::SEMIBOLD, P::accent()))
                                .child(text(store.t("nshThreadExpandHint")).text_size(px(T::CAPTION)).text_color(P::ink3()));
                            ui_pressable(&tid, move || store.open_thread(cur_id())).min_h(px(44.0)).items_center().child(inner)
                        } else {
                            ui_pressable(&tid, move || store.open_thread(cur_id()))
                                .h(px(28.0)).px(px(10.0)).rounded(px(R::SM)).bg(P::subtle()).border_1().border_color(P::line())
                                .hover(|s| s.bg(P::surface()).border_color(P::line_strong())).flex_row().items_center().gap(px(6.0))
                                .child(tide_icon(I::Threads, 13.0, P::accent()))
                                .child(ui_txt(store.tr_plural("replyCount", c as i64, &[]), T::CAPTION, FontWeight::SEMIBOLD, P::accent()))
                                .child(text(store.t("nshThreadExpandHint")).text_size(px(T::CAPTION)).text_color(P::ink3()))
                        };
                        ui_row(0.0).w_full().mt(px([6.0, 2.0][touch as usize])).child(pill)
                    })
                },
            ));

        let hov = signal(false);
        let hov_bar = signal(false);
        let ctx_open = computed(move || {
            let mid = cmid.get().unwrap_or(stable_key);
            !store.context_menu_in_thread.get()
                && store.context_menu_message_id.get() == Some(mid)
        });
        let row_bg_kind = computed(move || {
            let mid = cmid.get().unwrap_or(stable_key);
            if store.highlighted_message_id.get() == Some(mid) {
                3u8
            } else if store.editing_message_id.get() == Some(mid)
                || store.multi_select_ids.with(|s| s.contains(&mid))
            {
                2u8
            } else if !p.is_touch && (hov.get() || ctx_open.get() || rx_picker_open.get()) {
                1u8
            } else {
                0u8
            }
        });
        let show_hover_bar = computed(move || {
            !p.is_touch && (hov_bar.get() || ctx_open.get() || rx_picker_open.get())
        });

        let compact_hover_bar = vf.is_compact_shell;
        let row_px = [8.0_f32, 6.0][compact_hover_bar as usize];
        let row_py = if compact { 2.0_f32 } else if collapsed_sender { 3.0 } else { 4.0 };
        let row_min_h = if collapsed_sender || compact { 24.0_f32 } else { 40.0 };
        let hover_right = row_px + 4.0;

        let hover_bar = when(move || show_hover_bar.get(), move || {
            let build_bar_row = move |mid_now: Uuid, pending: bool, can_quote: bool| {
                let mut b = ui_row(2.0).test_id(&format!("hover-bar-{mid_now}"))
                    .h(px(30.0)).px(px(5.0)).rounded(px(9.0)).bg(P::active_pill()).border_1().border_color(P::line_strong()).shadow_sm();
                if !pending {
                    let quick_count = if compact_hover_bar { 1 } else { 3 };
                    let quick_rx_strip = view().flex_row().items_center().child(dynamic(move || {
                        let _loc = store.locale.get();
                        store
                            .quick_reaction_emojis(quick_count)
                            .into_iter()
                            .enumerate()
                            .fold(ui_row(2.0), |r, (idx, em)| {
                                r.child(hover_emoji_btn(store, stable_key, cmid, idx, em))
                            })
                    }));
                    let emoji_btn = ui_pressable("hover-emoji-picker", move || {
                        open_emoji_for_msg_at(store, cur_id(), ReactionPickerAnchor::HoverBar);
                    })
                    .element_ref(&hover_emoji_anchor)
                    .w(px(26.0))
                    .h(px(26.0))
                    .rounded(px(R::XS))
                    .bg(move || [P::transparent(), P::accent_soft()][hover_emoji_active.get() as usize])
                    .hover(move |st| {
                        st.bg(move || [row_hover_wash(), P::accent_soft()][hover_emoji_active.get() as usize])
                    })
                    .active(|st| st.opacity(1.0).bg(icon_btn_press_wash()))
                    .tooltip(oarchat_tooltip(SharedString::from(store.t("addReactionTooltip"))))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Smile, 14.0, move || {
                        [P::ink2(), P::accent()][hover_emoji_active.get() as usize]
                    }));
                    b = b
                        .child(quick_rx_strip)
                        .child(emoji_btn)
                        .child(view().w(px(1.0)).h(px(15.0)).mx(px(3.0)).bg(P::line()));
                    if can_quote {
                        let on_quote = move || {
                            let target_id = cur_id();
                            if let Some(m) = store.messages.with_untracked(|all| all.iter().find(|m| m.id == target_id || m.stable_key() == stable_key).cloned()) {
                                let _ = store.set_reply_target(&m);
                            }
                        };
                        b = b.child(if compact_hover_bar {
                            hover_icon_btn(
                                &format!("quote-reply-{mid_now}"),
                                I::Reply,
                                "quoteReplyInChannelTooltip",
                                store,
                                on_quote,
                            )
                        } else {
                            hover_text_btn(
                                &format!("quote-reply-{mid_now}"),
                                I::Reply,
                                "quoteActionLabel",
                                "quoteReplyInChannelTooltip",
                                store,
                                on_quote,
                            )
                        });
                    }
                    let thread_btn = if compact_hover_bar {
                        hover_icon_btn(&format!("hover-thread-{mid_now}"), I::Threads, "replyInThread", store, move || store.open_thread(cur_id()))
                    } else {
                        hover_text_btn(&format!("hover-thread-{mid_now}"), I::Threads, "railThreads", "replyInThread", store, move || store.open_thread(cur_id()))
                    };
                    let is_dm_ch = store
                        .active_channel_meta_memo
                        .get_untracked()
                        .is_some_and(|m| m.kind == "dm");
                    b = b.child(thread_btn);
                    if !is_dm_ch {
                        b = b.child(hover_icon_btn(
                            "hover-create-issue",
                            I::Issues,
                            "issuesConvertAction",
                            store,
                            move || crate::issues_api::open_convert_message_by_id(store, cur_id()),
                        ));
                    }
                    b = b.child(hover_icon_btn("hover-later", I::Bookmark, "nshCtxLater", store, move || store.toggle_later(cur_id())));
                }
                b.child(hover_icon_btn("hover-more", I::MoreHoriz, "mediaMoreActions", store, move || {
                    store.dismiss_anchored_reaction_picker();
                    let mid = cur_id();
                    let next = if !store.context_menu_in_thread.get_untracked()
                        && store.context_menu_message_id.get() == Some(mid)
                    {
                        store.hover_menu_open.set(false);
                        store.hovered_message_id.set(None);
                        None
                    } else {
                        store.image_context_menu_key.set(None);
                        store.dismiss_link_context_menu();
                        store.context_menu_in_thread.set(false);
                        store.hover_menu_open.set(true);
                        Some(mid)
                    };
                    store.context_menu_message_id.set(next);
                }))
            };
            let (init_mid, init_pending, init_can_quote) = slot_live.with_untracked(|r| {
                r.as_ref()
                    .filter(|x| x.0.stable_key == stable_key)
                    .map_or((stable_key, false, true), |x| {
                        (x.0.id, x.0.pending_outbox, x.0.can_quote)
                    })
            });
            let bar_view = if !init_pending {
                // Fast path: 99.9% of messages are already server-confirmed -> flat view
                // with zero reactive `computed` / `dynamic` wrapper overhead.
                build_bar_row(init_mid, false, init_can_quote)
            } else {
                let bar_state = computed(move || {
                    slot_live.with(|r| {
                        r.as_ref()
                            .filter(|x| x.0.stable_key == stable_key)
                            .map_or((stable_key, false, true), |x| {
                                (x.0.id, x.0.pending_outbox, x.0.can_quote)
                            })
                    })
                });
                view().child(dynamic(move || {
                    let (mid_now, pending, can_quote) = bar_state.get();
                    build_bar_row(mid_now, pending, can_quote)
                }))
            };
            let bar = enter_hover_bar(bar_view, p.reduce_motion);
            if collapsed_sender {
                view().absolute().top(px(0.0)).bottom(px(0.0)).right(px(hover_right))
                    .items_center().justify_center().child(bar)
            } else {
                bar.absolute().top(px(row_py)).right(px(hover_right))
            }
        });

        let asz = [32.0, 20.0][compact as usize];
        let gutter: AnyElement = if collapsed_sender {
            if let Some(pp) = pending_phase {
                let ts_hover = time_str.clone();
                view()
                    .w(px(asz))
                    .h(px(22.0))
                    .flex_shrink_0()
                    .items_center()
                    .justify_center()
                    .child(dynamic(move || match pp.get() {
                        1 => view()
                            .test_id(&format!("msg-pending-gutter-dot-{}", cur_id()))
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::ink3()),
                        2 => view()
                            .test_id(&format!("msg-pending-gutter-clock-{}", cur_id()))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(I::Clock, 12.0, P::amber_text())),
                        _ => view().child(when(
                            move || !p.is_touch && (hov.get() || ctx_open.get()),
                            {
                                let tsh = ts_hover.clone();
                                move || {
                                    text(tsh.clone())
                                        .test_id(&format!("collapsed-time-{}", cur_id()))
                                        .text_size(px(11.0))
                                        .tabular_nums()
                                        .text_color(P::ink4())
                                }
                            },
                        )),
                    }))
                    .into_element()
            } else {
                view().w(px(asz)).h(px(22.0)).flex_shrink_0().items_center().justify_center()
                    .child(when(move || !p.is_touch && (hov.get() || ctx_open.get()), move || {
                        text(time_str.clone()).test_id(&format!("collapsed-time-{}", cur_id())).text_size(px(11.0)).tabular_nums().text_color(P::ink4())
                    })).into_element()
            }
        } else if msg.is_webhook {
            let emoji_opt = store.message_icon_emojis.with_untracked(|m| m.get(&stable_key).cloned());
            let av_url = slot_live.with_untracked(|r| {
                r.as_ref()
                    .filter(|x| x.0.stable_key == stable_key)
                    .and_then(|x| x.0.sender_avatar_url.clone())
            });
            let bot_av_fid = crate::state::parse_avatar_file_id(av_url.as_deref());
            crate::developer_view::render_bot_avatar_tile(
                store,
                bot_av_fid,
                emoji_opt,
                asz,
                R::MD,
                true,
                false,
                true,
            )
            .into_element()
        } else {
            let (asid, anm, anm2) = (msg.sender_id, msg.sender_name.clone(), msg.sender_name.clone());
            let av_retried = stored(None::<(Uuid, u64)>);
            let av_st = computed(move || {
                let aurl = slot_live.with(|r| {
                    r.as_ref()
                        .filter(|x| x.0.stable_key == stable_key)
                        .and_then(|x| x.0.sender_avatar_url.clone())
                });
                let uid = store
                    .member_index_memo
                    .with(|idx| idx.resolve(asid, &anm).map(|m| m.id));
                let raw_av = store.resolve_user_avatar_ref(asid, &anm, aurl.as_deref());
                let raw_fid = crate::state::parse_avatar_file_id(raw_av.as_deref());
                let on = uid.or(asid).is_some_and(|u| store.watch_user_online(u));
                (uid.is_some(), on, raw_fid, store.resolved_avatar_shared(raw_av.as_deref()))
            });
            dynamic(move || {
                let (has_m, on, raw_fid, rav) = av_st.get();
                let cur_epoch = store.media_retry_epoch.get_untracked();
                let on_err: Option<std::rc::Rc<dyn Fn()>> = raw_fid.map(|fid| {
                    std::rc::Rc::new(move || {
                        let key = (fid, cur_epoch);
                        let already = av_retried.with(|r| {
                            let same = *r == Some(key);
                            *r = Some(key);
                            same
                        });
                        if !already {
                            store.evict_resolved_avatar_url(fid);
                            crate::live_api::resolve_avatar_media_url_priority(store, fid, true);
                        }
                    }) as std::rc::Rc<dyn Fn()>
                });
                let av = oarchat_ui::tide_avatar_shared_recoverable(&anm2, rav.as_ref(), asz, false, Some(on), on_err);
                if has_m {
                    let cn = anm2.clone();
                    ui_pressable(&format!("msg-avatar-{}", cur_id()), move || store.open_member_profile(asid, &cn))
                        .flex_shrink_0()
                        .hover(|s| s.opacity(0.86))
                        .child(av)
                } else {
                    av.flex_shrink_0()
                }
            }).into_element()
        };

        let row_anchor = element_ref();
        let row_ctx_ov = when(
            move || ctx_open.get(),
            move || {
                let mid = cur_id();
                let Some(m) = store
                    .messages
                    .with_untracked(|all| all.iter().find(|x| x.id == mid || x.stable_key() == mid).cloned())
                else {
                    return view().into_element();
                };
                message_context_menu_overlay(store, &row_anchor, m).into_element()
            },
        );
        let row_rx_emoji_ov = when(
            move || rx_picker_open.get(),
            move || {
                let has_rx = slot_live.with_untracked(|r| {
                    r.as_ref()
                        .is_some_and(|x| x.0.stable_key == stable_key && !x.0.reactions.is_empty())
                });
                let anchor_kind = store.reaction_picker_anchor.get_untracked();
                let (anchor_ref, placement, align, off) = match anchor_kind {
                    ReactionPickerAnchor::HoverBar => {
                        (&hover_emoji_anchor, Placement::Bottom, Align::End, 6.0)
                    }
                    ReactionPickerAnchor::ReactionAddChip if has_rx => {
                        (&rx_add_anchor, Placement::Bottom, Align::Start, 6.0)
                    }
                    ReactionPickerAnchor::ReactionAddChip => {
                        (&row_anchor, Placement::Bottom, Align::Start, 4.0)
                    }
                    ReactionPickerAnchor::ContextMenu
                    | ReactionPickerAnchor::ThreadContextMenu
                    | ReactionPickerAnchor::None => {
                        (&row_anchor, Placement::Bottom, Align::End, 4.0)
                    }
                };
                overlay()
                    .anchor(anchor_ref)
                    .placement(placement)
                    .align(align)
                    .offset(Points(off))
                    .margin(Points(12.0))
                    .on_press_outside(move |_: &Point<Points>| {
                        crate::emoji_picker::dismiss_reaction_picker(store);
                    })
                    .on_cancel(move |_: &()| {
                        store.mark_escape_consumed();
                        crate::emoji_picker::dismiss_reaction_picker(store);
                    })
                    .child(crate::emoji_picker::desktop_emoji_popover_surface(store, p))
            },
        );
        let row_rm = p.reduce_motion;
        #[allow(unused_mut)]
        let mut row_view = view().element_ref(&row_anchor).test_id(&format!("msg-row-{initial_mid}")).relative().w_full().min_h(px(row_min_h))
            .px(px(row_px)).py(px(row_py)).rounded(px(R::SM))
            .transition_colors()
            .duration(M::duration(M::MICRO_MS, row_rm))
            .ease_out()
            .bg(move || match row_bg_kind.get() {
                3 => P::amber_soft(),
                2 => P::accent_soft(),
                1 => P::subtle(),
                _ => P::transparent(),
            })
            .flex_row().items_start().gap(px([11.0, 9.0][touch as usize]))
            .on_mouse_enter(move |_: &MouseEvent| {
                if !store.viewport.with_untracked(|v| v.is_touch) {
                    hover_gate.enter_row_with_bar(stable_key, hov, hov_bar);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| hover_gate.leave_row_with_bar(stable_key, hov, hov_bar))
            .on_context_menu(move |_: &ContextMenuEvent| {
                store.dismiss_anchored_reaction_picker();
                store.dismiss_link_context_menu();
                store.image_context_menu_key.set(None);
                store.context_menu_in_thread.set(false);
                store.hover_menu_open.set(true);
                store.context_menu_message_id.set(Some(cur_id()));
            })
            .on_aux_click(move |ev: &AuxClickEvent| {
                let pending = slot_live.with_untracked(|r| {
                    r.as_ref()
                        .filter(|x| x.0.stable_key == stable_key)
                        .is_some_and(|x| x.0.pending_outbox)
                });
                if ev.button == nsh_core::AuxClickButton::Middle && !pending {
                    store.open_thread(cur_id());
                }
            })
            .on_long_press(move |_: &()| {
                if p.is_touch {
                    dismiss_keyboard();
                    store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                    store.overlay.set(Some(ActiveOverlay::MessageActionSheet(cur_id())));
                }
            })
            .child(gutter)
            .child(col)
            .child(hover_bar)
            .child(row_ctx_ov)
            .child(row_rx_emoji_ov);
        #[cfg(target_arch = "wasm32")]
        {
            row_view = row_view.pointer_events(move || {
                if hover_gate.suppress_pointer_active() {
                    PointerEvents::None
                } else {
                    PointerEvents::Auto
                }
            });
        }
        if p.is_touch {
            let swipe_x = animated_value(0.0);
            let swipe_pos: Stored<f32> = stored(0.0);
            let ind_op = swipe_x.interpolate(&[-54.0, -4.0, 0.0], &[1.0, 0.0, 0.0]);
            let ind_sc = swipe_x.interpolate(&[-54.0, -8.0, 0.0], &[1.0, 0.72, 0.65]);
            let snap_back = move || {
                swipe_pos.replace(0.0);
                if motion_reduced(store.viewport.get_untracked().reduce_motion) {
                    swipe_x.set(0.0);
                } else {
                    let _ = swipe_x.spring(0.0, spring_control());
                }
            };
            let indicator = view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(px(12.0))
                .pointer_events(PointerEvents::None)
                .items_center()
                .justify_center()
                .bind_opacity(&ind_op)
                .bind_scale(&ind_sc)
                .child(
                    view()
                        .w(px(30.0))
                        .h(px(30.0))
                        .rounded(px(R::FULL))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .items_center()
                        .justify_center()
                        .child(tide_icon(I::Reply, 15.0, P::accent())),
                );
            view()
                .relative()
                .w_full()
                .claim_touches(nsh_core::element::TouchClaim::on_pan(
                    nsh_core::PanActivation::horizontal(px(12.0), px(10.0))
                        .direction(nsh_core::PanDirection::Left),
                ))
                .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                    let target_id = cur_id();
                    let can_swipe = store.messages.with_untracked(|all| {
                        all.iter()
                            .find(|m| m.id == target_id || m.stable_key() == stable_key)
                            .is_some_and(|m| !m.pending_outbox && m.parent_id.is_none())
                    });
                    if !can_swipe { return; }
                    let next = ev.gesture.delta.x.0.clamp(-68.0, 0.0);
                    if (swipe_pos.get() - next).abs() > 0.5 {
                        swipe_pos.replace(next);
                        swipe_x.set(next);
                    }
                })
                .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
                    let cur = swipe_pos.get();
                    snap_back();
                    let target_id = cur_id();
                    if (cur <= -48.0 || ev.gesture.vx < -240.0)
                        && let Some(m) = store
                            .messages
                            .with_untracked(|all| all.iter().find(|m| m.id == target_id || m.stable_key() == stable_key).cloned())
                        && store.set_reply_target(&m)
                    {
                        store.trigger_haptic(nsh_core::Haptic::Impact(
                            nsh_core::HapticImpact::Light,
                        ));
                    }
                })
                .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                    if swipe_pos.get() != 0.0 {
                        snap_back();
                    }
                })
                .child(indicator)
                .child(row_view.bind_translate_x(&swipe_x))
        } else {
            row_view
        }
    };
    pub(crate) fn can_modify_message(store: ClientStore, msg: &ChatMessageItem) -> bool => !msg.is_webhook && match (store.current_user_id.get(), msg.sender_id) {
        (Some(me), Some(s)) => me == s,
        (None, None) => msg.sender_name == store.current_user_name.get(),
        _ => false,
    };
    fn message_context_menu_overlay(store: ClientStore, anchor: &ElementRef, msg: ChatMessageItem) -> Overlay => {
        message_context_menu_overlay_ext(store, anchor, msg, false)
    };
    pub(crate) fn message_context_menu_overlay_ext(store: ClientStore, anchor: &ElementRef, msg: ChatMessageItem, in_thread: bool) -> Overlay => {
        let (mid, msg_ch_id, bp, bmd, bfr) = (msg.id, msg.channel_id, msg.body.clone(), msg.body.clone(), msg.body.clone());
        let is_thread_reply = msg.parent_id.is_some();
        let (l_pin, l_sav, is_pending, can_quote, reactions_snap) = store.messages.with_untracked(|items| {
            items
                .iter()
                .find(|m| m.id == mid || m.stable_key() == mid)
                .map_or(
                    (msg.pinned, msg.saved, msg.pending_outbox, !in_thread && !msg.pending_outbox && msg.parent_id.is_none(), msg.reactions.clone()),
                    |m| (m.pinned, m.saved, m.pending_outbox, !in_thread && !m.pending_outbox && m.parent_id.is_none(), m.reactions.clone()),
                )
        });
        let (is_pin, is_sav, is_lat, can_mod) = (
            l_pin,
            l_sav || store.saved_ids.with_untracked(|s| s.contains(&mid)),
            store.later_ids.with_untracked(|s| s.contains(&mid)),
            !is_pending && can_modify_message(store, &msg),
        );
        let free_copy_into_thread = in_thread || is_thread_reply;
        let q_msg = msg;
        let close = move || {
            store.hover_menu_open.set(false);
            store.context_menu_message_id.set(None);
            store.hovered_message_id.set(None);
        };

        let mut spec = ContextMenuSpec::new("message-context-menu", 254.0);

        if !is_pending {
            let quick_emojis = store.quick_reaction_emojis(5);
            let mut rx_row = ui_row(3.0)
                .w_full()
                .px(px(4.0))
                .pt(px(2.0))
                .pb(px(6.0))
                .mb(px(3.0))
                .border_b_1()
                .border_color(P::sheet_divider())
                .justify_between();
            for (idx, em) in quick_emojis.into_iter().enumerate() {
                let mine = reactions_snap.iter().any(|r| r.emoji == em && r.mine);
                let em_click = em.clone();
                rx_row = rx_row.child(
                    ui_pressable(&format!("ctx-rx-{idx}"), move || {
                        store.toggle_reaction(mid, &em_click);
                        close();
                    })
                    .flex_1()
                    .h(px(30.0))
                    .rounded(px(7.0))
                    .bg(if mine { P::accent_soft() } else { P::transparent() })
                    .border_1()
                    .border_color(if mine { P::accent_border() } else { P::transparent() })
                    .hover(|s| s.bg(P::subtle()))
                    .active(|s| s.scale(0.92))
                    .items_center()
                    .justify_center()
                    .child(text(em).text_size(px(15.0)).line_height(px(19.0))),
                );
            }
            rx_row = rx_row.child(
                ui_pressable("ctx-rx-more", move || {
                    close();
                    open_emoji_for_msg_at(
                        store,
                        mid,
                        if in_thread {
                            ReactionPickerAnchor::ThreadContextMenu
                        } else {
                            ReactionPickerAnchor::ContextMenu
                        },
                    );
                })
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(7.0))
                .bg(P::sheet_icon_bg())
                .hover(|s| s.bg(P::well()))
                .items_center()
                .justify_center()
                .child(tide_icon(I::Plus, 14.0, P::ink2())),
            );
            spec = spec.top_slot(rx_row);
        }

        if !is_pending && !in_thread {
            let mut reply_rows = Vec::with_capacity(2);
            if can_quote {
                reply_rows.push(
                    ContextMenuRow::action("ctx-quote", I::Reply, store.tr("nshCtxQuote"), move || {
                        let _ = store.set_reply_target(&q_msg);
                        close();
                    })
                    .with_shortcut("R"),
                );
            }
            reply_rows.push(
                ContextMenuRow::action("ctx-thread", I::Threads, store.tr("nshCtxThread"), move || {
                    close();
                    store.open_thread(mid);
                })
                .with_shortcut("T"),
            );
            spec = spec.group(ContextMenuGroup::unnamed(reply_rows));
        }

        let mut copy_rows = vec![
            ContextMenuRow::action("ctx-copy-text", I::Copy, store.tr("nshCtxCopyText"), move || {
                copy_message_plain_text(store, bp.clone(), store.t("nshToastCopiedText").to_string());
                close();
            })
            .with_shortcut("\u{2318}C"),
            ContextMenuRow::action("ctx-copy-md", I::Code, store.tr("nshCtxCopyMd"), move || {
                copy_with_toast(store, bmd.clone(), store.t("nshToastCopiedMd").to_string());
                close();
            })
            .with_shortcut("\u{21E7}\u{2318}C"),
            ContextMenuRow::action("ctx-free-copy", I::TextSelect, store.tr("nshCtxFreeCopy"), move || {
                close();
                store.overlay.set(Some(ActiveOverlay::FreeCopyDialog {
                    body: bfr.clone(),
                    into_thread: free_copy_into_thread,
                }));
            }),
        ];
        if !is_pending && !in_thread {
            copy_rows.push(ContextMenuRow::action(
                "ctx-multiselect",
                I::ListChecks,
                store.tr("nshCtxMultiSelect"),
                move || {
                    store.multi_select_ids.update(|sel| { sel.insert(mid); });
                    close();
                },
            ));
        }
        spec = spec.group(ContextMenuGroup::unnamed(copy_rows));

        if !is_pending {
            let mut triage_rows = vec![
                ContextMenuRow::action(
                    "ctx-later",
                    I::Clock,
                    store.tr(if is_lat { "nshCtxUnlater" } else { "nshCtxLater" }),
                    move || {
                        store.toggle_later(mid);
                        close();
                    },
                )
                .with_shortcut("L"),
            ];
            if !is_thread_reply {
                triage_rows.push(
                    ContextMenuRow::action(
                        "ctx-pin",
                        I::Pin,
                        store.tr(if is_pin { "nshCtxUnpin" } else { "nshCtxPin" }),
                        move || {
                            store.toggle_pin(mid);
                            close();
                        },
                    )
                    .with_shortcut("P"),
                );
            }
            triage_rows.push(
                ContextMenuRow::action(
                    "ctx-save",
                    I::Saved,
                    store.tr(if is_sav { "nshCtxUnsave" } else { "nshCtxSave" }),
                    move || {
                        store.toggle_saved(mid);
                        close();
                    },
                )
                .with_shortcut("S"),
            );
            triage_rows.push(ContextMenuRow::action(
                "ctx-clip-notebook",
                I::BookOpen,
                store.tr("notebookClipToNotebook"),
                move || {
                    crate::notebook_api::clip_message_to_notebook(store, mid);
                    close();
                },
            ));
            let is_dm_msg = store.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == msg_ch_id)
                    .is_some_and(|c| c.is_direct())
            });
            if !is_dm_msg {
                triage_rows.push(ContextMenuRow::action(
                    "ctx-create-issue",
                    I::Issues,
                    store.tr("issuesConvertAction"),
                    move || {
                        close();
                        crate::issues_api::open_convert_message_by_id(store, mid);
                    },
                ));
            }
            if can_mod {
                triage_rows.push(
                    ContextMenuRow::action("ctx-edit", I::Edit, store.tr("nshCtxEdit"), move || {
                        close();
                        store.start_edit_message(mid, in_thread);
                    })
                    .with_shortcut("E"),
                );
            }
            spec = spec.group(ContextMenuGroup::unnamed(triage_rows));
        }

        if can_mod {
            spec = spec.group(ContextMenuGroup::unnamed(vec![
                ContextMenuRow::danger("ctx-delete", I::Trash, store.tr("nshCtxDelete"), move || {
                    close();
                    store.overlay.set(Some(ActiveOverlay::ConfirmDeleteMessage(mid)));
                })
                .with_shortcut("\u{232B}"),
            ]));
        }

        let card = oarchat_context_menu_card(spec, store.viewport.get_untracked().reduce_motion, false);
        overlay()
            .anchor(anchor)
            .placement(Placement::Bottom)
            .align(Align::End)
            .offset(Points(4.0))
            .margin(Points(8.0))
            .on_press_outside(move |_: &Point<Points>| close())
            .on_cancel(move |_: &()| {
                store.mark_escape_consumed();
                close();
            })
            .child(card)
    };
    fn is_m_before(ch: char) -> bool => !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '.');
    fn is_m_after(ch: char) -> bool => !(ch.is_ascii_alphanumeric() || ch == '_' || ('\u{4E00}'..='\u{9FFF}').contains(&ch));
    fn match_mention_at(s: &str, at_pos: usize, ctx: &MentionContext) -> Option<(usize, MentionKind, Option<Uuid>, String)> => {
        if at_pos > 0 && !is_m_before(s[..at_pos].chars().next_back()?) { return None; }
        let after = &s[at_pos + 1..];
        if after.is_empty() { return None; }
        let ok_end = |n: usize| after[n..].chars().next().is_none_or(is_m_after);
        if let Some((name, mid)) = ctx.index.match_prefix(after) && ok_end(name.len()) {
            let k = if !ctx.index.current_user_name.is_empty() && name.eq_ignore_ascii_case(&ctx.index.current_user_name) {
                MentionKind::Emphasized
            } else {
                MentionKind::Member
            };
            return Some((1 + name.len(), k, Some(mid), name.to_string()));
        }
        let me = ctx.index.current_user_name.as_str();
        if !me.is_empty() && after.len() >= me.len() && after.is_char_boundary(me.len()) && after[..me.len()].eq_ignore_ascii_case(me) && ok_end(me.len()) {
            return Some((1 + me.len(), MentionKind::Emphasized, None, me.to_string()));
        }
        let zh_all = oarchat_i18n::t(oarchat_i18n::Locale::ZhCn, "mentionAllLabel");
        for a in [zh_all, "everyone", "channel", "all"] {
            if after.len() >= a.len() && after.is_char_boundary(a.len()) && after[..a.len()].eq_ignore_ascii_case(a) && ok_end(a.len()) {
                return Some((1 + a.len(), MentionKind::Emphasized, None, a.to_string()));
            }
        }
        None
    };
    fn apply_inline_style(mut span: Text, st: InlineStyle, is_link: bool) -> Text => {
        span = span.text_size(px(st.font_size)).line_height(px(st.line_height));
        if st.tracking_px != 0.0 {
            span = span.letter_spacing(px(st.tracking_px));
        }
        if st.tabular_nums {
            span = span.tabular_nums();
        }
        if st.bold { span = span.font_weight(FontWeight::BOLD); }
        if st.italic { span = span.italic(); }
        if is_link {
            span = span.text_color(P::accent()).underline().text_decoration_color(P::accent_border());
            if st.strike { span = span.line_through(); }
        } else if st.strike {
            span = span.text_color(P::ink3()).line_through().text_decoration_color(P::ink3());
        } else {
            span = span.text_color([P::ink(), P::ink2()][st.muted as usize]);
        }
        span
    };
    fn build_mention_pill(s: ClientStore, mention: String, kind: MentionKind, mid: Option<Uuid>, mname: String, st: InlineStyle) -> View => {
        let emp = kind == MentionKind::Emphasized;
        let (fg, bg, bc) = if emp { (P::amber_text(), P::amber_soft(), P::amber_border()) } else { (P::accent(), P::accent_soft(), P::accent_border()) };
        let mut chip = view().test_id(["md-mention-member", "md-mention-emphasized"][emp as usize])
            .px(px(5.5)).py(px(1.0)).rounded(px(5.0)).bg(bg).border_1().border_color(bc);
        if mid.is_some() {
            chip = chip.role(AccessibilityRole::Button).cursor_pointer().transition()
                .hover(move |s| s.border_color(fg)).active(|s| s.opacity(0.82))
                .on_press(move |_: &()| s.open_member_profile(mid, &mname));
        }
        let mut lbl = ui_txt(mention, (st.font_size - 0.5).max(11.0), FontWeight::SEMIBOLD, fg);
        if st.italic { lbl = lbl.italic(); }
        if st.strike { lbl = lbl.line_through(); }
        chip.child(lbl)
    };
    fn push_mention_spans(mut p: Text, store: ClientStore, s: &str, st: InlineStyle, ctx: &MentionContext) -> Text => {
        if !s.contains('@') {
            return if s.is_empty() { p } else { p.child(apply_inline_style(text(s.to_string()), st, false)) };
        }
        let (b, mut cur, mut sc) = (s.as_bytes(), 0usize, 0usize);
        while sc < b.len() {
            if b[sc] == b'@' && let Some((ml, kind, mid, mn)) = match_mention_at(s, sc, ctx) {
                if sc > cur { p = p.child(apply_inline_style(text(s[cur..sc].to_string()), st, false)); }
                p = p.child(build_mention_pill(store, s[sc..sc + ml].to_string(), kind, mid, mn, st));
                sc += ml;
                cur = sc;
            } else {
                sc += s[sc..].chars().next().unwrap().len_utf8();
            }
        }
        if cur < b.len() { p = p.child(apply_inline_style(text(s[cur..].to_string()), st, false)); }
        p
    };
    #[allow(clippy::too_many_arguments)]
    fn push_inline_nodes(
        mut p: Text, store: ClientStore, msg_id: Uuid, nodes: &[InlineNode], st: InlineStyle,
        ctx: &MentionContext, link_url: Option<&str>, spoiler_counter: &mut usize, depth: usize,
    ) -> Text => {
        if depth >= MAX_RENDER_DEPTH {
            let mut plain = String::new();
            flatten_inlines_plain_iter(nodes, &mut plain);
            if !plain.is_empty() {
                p = p.child(apply_inline_style(text(plain), st, link_url.is_some()));
            }
            return p;
        }
        for n in nodes {
            match n {
                InlineNode::Text(s) => {
                    if let Some(href) = link_url {
                        let (u1, u2) = (href.to_string(), href.to_string());
                        let span = apply_inline_style(text(s.clone()), st, true).role(AccessibilityRole::Link).cursor_pointer()
                            .hover(|st| st.text_decoration_color(P::accent()))
                            .on_press(move |_: &()| open_safe_link(store, u1.clone()))
                            .on_aux_click(move |ev: &AuxClickEvent| {
                                if ev.button == nsh_core::AuxClickButton::Middle { open_safe_link(store, u2.clone()); }
                            });
                        p = p.child(span);
                    } else {
                        p = push_mention_spans(p, store, s, st, ctx);
                    }
                }
                InlineNode::Strong(inlines) => p = push_inline_nodes(p, store, msg_id, inlines, InlineStyle { bold: true, ..st }, ctx, link_url, spoiler_counter, depth + 1),
                InlineNode::Emphasis(inlines) => p = push_inline_nodes(p, store, msg_id, inlines, InlineStyle { italic: true, ..st }, ctx, link_url, spoiler_counter, depth + 1),
                InlineNode::Strikethrough(inlines) => p = push_inline_nodes(p, store, msg_id, inlines, InlineStyle { strike: true, ..st }, ctx, link_url, spoiler_counter, depth + 1),
                InlineNode::Code(code) => {
                    let csz = T::inline_code_size(st.font_size);
                    let mut ct = text(code.clone())
                        .font_family(TideFontFamilies::MONO)
                        .text_size(px(csz))
                        .line_height(px(T::default_line_height(csz)))
                        .text_color(P::accent());
                    if st.bold { ct = ct.font_weight(FontWeight::BOLD); }
                    if st.italic { ct = ct.italic(); }
                    if st.strike { ct = ct.line_through(); }
                    let mut pill = view().px(px(5.5)).py(px(1.0)).rounded(px(5.0)).bg(P::paper2()).border_1().border_color(P::line()).child(ct);
                    if let Some(href) = link_url {
                        let (u1, u2) = (href.to_string(), href.to_string());
                        pill = pill.role(AccessibilityRole::Link).cursor_pointer()
                            .on_press(move |_: &()| open_safe_link(store, u1.clone()))
                            .on_aux_click(move |ev: &AuxClickEvent| {
                                if ev.button == nsh_core::AuxClickButton::Middle {
                                    open_safe_link(store, u2.clone());
                                }
                            });
                    }
                    p = p.child(pill);
                }
                InlineNode::Math(tex) => {
                    let raw_tip = tex.clone();
                    let sz = (st.font_size * 0.96).max(12.0);
                    let tv = text_view()
                        .document(Some(Document::new(vec![Block::Paragraph {
                            content: vec![TvInline::Math { tex: tex.clone() }],
                            align: Default::default(),
                        }])))
                        .styles(oarchat_inline_math_text_view_styles(sz))
                        .selectable(false);
                    let pill = view().test_id("md-inline-math").px(px(5.0)).py(px(0.5)).rounded(px(4.0))
                        .bg(P::subtle()).border_1().border_color(P::line())
                        .tooltip(oarchat_tooltip(move || SharedString::from(raw_tip.clone())))
                        .child(tv);
                    p = p.child(pill);
                }
                InlineNode::Spoiler(inlines) => {
                    let sp_idx = *spoiler_counter;
                    *spoiler_counter += 1;
                    let sp_key = format!("{msg_id}:{sp_idx}");
                    let (k1, k2) = (sp_key.clone(), sp_key);
                    let revealed = computed(move || store.revealed_spoiler_ids.with(|set| set.contains(&k1)));
                    let inner_txt = text("").text_size(px(st.font_size)).line_height(px(st.line_height))
                        .text_color([P::ink(), P::ink2()][st.muted as usize]);
                    let formatted_inner = push_inline_nodes(inner_txt, store, msg_id, inlines, st, ctx, link_url, spoiler_counter, depth + 1)
                        .opacity(move || if revealed.get() { 1.0_f32 } else { 0.0_f32 });
                    let pill = ui_pressable(&format!("md-spoiler-{msg_id}-{sp_idx}"), move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.toggle_spoiler_revealed(k2.clone());
                    }).px(px(5.0)).py(px(0.5)).rounded(px(4.0))
                      .bg(move || [P::spoiler_bg(), P::subtle()][revealed.get() as usize])
                      .border_1().border_color(move || [P::transparent(), P::line()][revealed.get() as usize])
                      .hover(move |s| s.bg(move || [P::spoiler_hover(), P::subtle()][revealed.get() as usize]))
                      .tooltip(oarchat_tooltip(move || SharedString::from(store.tr(if revealed.get() { "spoilerHideHint" } else { "spoilerRevealHint" }))))
                      .child(formatted_inner);
                    p = p.child(pill);
                }
                InlineNode::Link { url, label } => {
                    if let Some(norm) = oarchat_markdown::normalize_markdown_link(url) {
                        let is_bare_label = label.is_empty()
                            || matches!(
                                label.as_slice(),
                                [InlineNode::Text(t)] if t.trim() == url.trim() || t.trim() == norm.as_str()
                            );
                        if is_bare_label && let Some(chip) = oarchat_markdown::detect_smart_link_chip(&norm) {
                            p = p.child(render_smart_link_chip(store, norm, chip, st));
                        } else {
                            let fb;
                            let inner = if label.is_empty() { fb = [InlineNode::Text(norm.clone())]; &fb[..] } else { label.as_slice() };
                            p = push_inline_nodes(p, store, msg_id, inner, st, ctx, Some(&norm), spoiler_counter, depth + 1);
                        }
                    } else {
                        p = push_inline_nodes(p, store, msg_id, label, st, ctx, None, spoiler_counter, depth + 1);
                    }
                }
                InlineNode::SoftBreak | InlineNode::HardBreak => p = p.child(text("\n")),
            }
        }
        p
    };
    fn render_smart_link_chip(
        store: ClientStore, url: String, chip: oarchat_markdown::SmartLinkChip, st: InlineStyle,
    ) -> View => {
        let (ic, b_bg, b_fg) = match chip.kind {
            SmartLinkKind::GitHubPr | SmartLinkKind::GitLabMr => (I::Code, P::accent_soft(), P::accent()),
            SmartLinkKind::GitHubIssue | SmartLinkKind::GitLabIssue => (I::AlertCircle, P::green_soft(), P::green()),
            SmartLinkKind::GitHubCommit => (I::FileCode, P::paper2(), P::ink2()),
            SmartLinkKind::GitHubRepo => (I::Folder, P::paper2(), P::ink2()),
            SmartLinkKind::LinearIssue => (I::ListChecks, P::purple_soft(), P::purple()),
            SmartLinkKind::Figma => (I::Palette, P::amber_soft(), P::amber_text()),
        };
        let (u1, u2, u_tip) = (url.clone(), url.clone(), url);
        let tip_fn = move || {
            let unfurled = store.link_previews.watch(u_tip.clone())
                .map(|p| p.title.trim().to_string())
                .filter(|t| !t.is_empty());
            SharedString::from(unfurled.unwrap_or_else(|| u_tip.clone()))
        };
        let badge = view().px(px(4.5)).py(px(0.5)).rounded(px(4.0)).bg(b_bg)
            .child(ui_txt(chip.badge, (st.font_size * 0.72).max(10.0), FontWeight::SEMIBOLD, b_fg));
        ui_row(4.5).test_id(&format!("md-smart-link-{}", chip.badge.to_lowercase()))
            .role(AccessibilityRole::Link).cursor_pointer()
            .px(px(6.0)).py(px(1.5)).rounded(px(6.0)).bg(P::subtle())
            .border_1().border_color(P::line())
            .hover(|s| s.bg(P::paper2()).border_color(P::accent_border()))
            .tooltip(oarchat_tooltip(tip_fn))
            .on_press(move |_: &()| open_safe_link(store, u1.clone()))
            .on_aux_click(move |ev: &AuxClickEvent| {
                if ev.button == nsh_core::AuxClickButton::Middle { open_safe_link(store, u2.clone()); }
            })
            .child(tide_icon(ic, 12.0, b_fg))
            .child(badge)
            .child(ui_txt(chip.label, (st.font_size * 0.88).max(12.0), FontWeight::MEDIUM, P::ink()).font_family(TideFontFamilies::MONO))
    };
    fn render_inline_para(
        s: ClientStore, msg_id: Uuid, nodes: &[InlineNode], st: InlineStyle,
        ctx: &MentionContext, spoiler_counter: &mut usize,
    ) -> View => {
        render_inline_para_with_suffix(s, msg_id, nodes, st, ctx, spoiler_counter, None)
    };
    fn render_inline_para_with_suffix(
        s: ClientStore, msg_id: Uuid, nodes: &[InlineNode], st: InlineStyle,
        ctx: &MentionContext, spoiler_counter: &mut usize, trailing_suffix: Option<View>,
    ) -> View => {
        if trailing_suffix.is_none()
            && let [InlineNode::Text(plain)] = nodes
            && !plain.contains('@')
        {
            let span = apply_inline_style(text(plain.clone()), st, false);
            let span = if st.selectable { span.select_text() } else { span.select_none() };
            return view().w_full().min_w(px(0.0)).child(span);
        }
        let mut r = text("").text_size(px(st.font_size)).line_height(px(st.line_height))
            .text_color([P::ink(), P::ink2()][st.muted as usize]);
        if st.tracking_px != 0.0 { r = r.letter_spacing(px(st.tracking_px)); }
        if st.tabular_nums { r = r.tabular_nums(); }
        r = if st.selectable { r.select_text() } else { r.select_none() };
        if st.bold { r = r.font_weight(FontWeight::BOLD); }
        let mut built = push_inline_nodes(r, s, msg_id, nodes, st, ctx, None, spoiler_counter, 0);
        if let Some(sfx) = trailing_suffix {
            built = built.child(sfx);
        }
        view().w_full().min_w(px(0.0)).child(built)
    };
    pub fn render_markdown_table(store: ClientStore, table: &TableData, body_size: f32, body_lh: f32, allow_expand: bool) -> View => {
        let mut sp = 0usize;
        render_table_inner(store, Uuid::nil(), table, body_size, body_lh, allow_expand, &MentionContext::from_store(store), &mut sp, true)
    };
    /// Renders full OarChat Markdown (bold, italic, inline code, links, smart
    /// link chips, tables, syntax-highlighted code blocks, lists, math, callouts)
    /// for E2EE Notebook reading & preview views.
    ///
    /// Reuses `store.parsed_markdown_cache` (O(1) hit on subsequent paints),
    /// registers the cache key on `store.notebook` for deterministic eviction
    /// on vault lock / single-note relock, and derives a unique per-block scope
    /// UUID from `(note_id, block_scope_key)` so duplicate blocks with identical
    /// content never collide on `BlockCounters`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_notebook_markdown_view(
        store: ClientStore,
        note_id: Uuid,
        block_scope_key: &str,
        md: &str,
        body_size: f32,
        body_lh: f32,
        muted: bool,
        allow_select: bool,
        hover_gate: Option<StreamHoverGate>,
    ) -> View => {
        if md.trim().is_empty() {
            return view();
        }
        let cache_key = ClientStore::markdown_content_key(md);
        store.notebook.record_notebook_md_cache_key(note_id, cache_key);
        let scope_hash = ClientStore::markdown_content_key(block_scope_key);
        let block_scope_id = Uuid::from_u128(
            note_id.as_u128() ^ (((scope_hash.0 as u128) << 64) | (scope_hash.1 as u128)),
        );
        let render_parsed = move |entry: &CachedMarkdownEntry, raw: &str| {
            let ctx = MentionContext::from_store(store);
            let mut ctrs = BlockCounters::new(allow_select);
            render_blocks_inner(
                store,
                block_scope_id,
                &entry.content.blocks,
                body_size,
                body_lh,
                muted,
                0,
                0,
                &ctx,
                Some(raw),
                false,
                &mut ctrs,
                hover_gate,
            )
        };
        if let Some(entry) = store.parsed_markdown_cache.get_untracked(&cache_key) {
            return render_parsed(&entry, md);
        }
        let body_owned = md.to_string();
        schedule_notebook_markdown_parse(store, note_id, vec![(cache_key, body_owned.clone())]);
        let pm = computed(move || store.parsed_markdown_cache.watch(cache_key));
        view().w_full().min_w(px(0.0)).child(dynamic(move || match pm.get() {
            Some(entry) => render_parsed(&entry, &body_owned),
            None => {
                let t = text(body_owned.clone())
                    .text_size(px(body_size))
                    .line_height(px(body_lh))
                    .text_color([P::ink(), P::ink2()][muted as usize]);
                view().w_full().min_w(px(0.0)).child(if allow_select {
                    t.select_text()
                } else {
                    t.select_none()
                })
            }
        }))
    };
    #[allow(clippy::too_many_arguments)]
    fn render_table_inner(
        s: ClientStore, msg_id: Uuid, tbl: &TableData, bsz: f32, blh: f32,
        allow_exp: bool, ctx: &MentionContext, spoiler_counter: &mut usize, allow_select: bool,
    ) -> View => {
        let compact = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
        let cols = tbl.headers.len().max(tbl.rows.iter().map(Vec::len).max().unwrap_or(0)).max(1);
        let cell_sz = (bsz - 2.0).clamp(T::SUBHEAD, 18.0);
        let cell_lh = (blh - 5.0).max(T::default_line_height(cell_sz));
        let cst = InlineStyle {
            font_size: cell_sz,
            line_height: cell_lh,
            tracking_px: 0.0,
            tabular_nums: true,
            bold: false,
            italic: false,
            strike: false,
            muted: false,
            selectable: allow_select,
        };
        let hst = InlineStyle {
            font_size: T::MICRO,
            line_height: T::MICRO_LINE_HEIGHT_PX,
            tracking_px: T::TRACKING_EYEBROW_PX,
            tabular_nums: true,
            bold: true,
            muted: true,
            ..cst
        };
        let mut mk_row = |cells: &[Vec<InlineNode>], hdr: bool, last: bool| {
            let mut rv = view().flex_row().items_stretch().bg([P::surface(), P::paper2()][hdr as usize]);
            if !last || hdr { rv = rv.border_b_1().border_color(P::line()); }
            for ci in 0..cols {
                let mut cell = view().min_w(px([112.0, 130.0][(cols <= 2) as usize])).flex_1()
                    .px(px(12.0)).py(px([7.0, 8.0][hdr as usize])).flex_col().justify_center();
                cell = match tbl.alignments.get(ci).copied().unwrap_or(TableAlignment::None) {
                    TableAlignment::Center => cell.items_center(),
                    TableAlignment::Right => cell.items_end(),
                    _ => cell.items_start(),
                };
                if ci > 0 { cell = cell.border_l_1().border_color(P::line()); }
                rv = rv.child(cell.child(render_inline_para(s, msg_id, cells.get(ci).map_or(&[], Vec::as_slice), [cst, hst][hdr as usize], ctx, spoiler_counter)));
            }
            rv
        };
        let mut grid = view().flex_col().min_w(relative(1.0));
        if !tbl.headers.is_empty() { grid = grid.child(mk_row(&tbl.headers, true, tbl.rows.is_empty())); }
        let last_i = tbl.rows.len().saturating_sub(1);
        for (ri, r) in tbl.rows.iter().enumerate() { grid = grid.child(mk_row(r, false, ri == last_i)); }
        let mut card = view().test_id("md-table-card").w_full().rounded(px(R::MD)).bg(P::surface()).border_1().border_color(P::line())
            .overflow_hidden().flex_col().child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0))).child(grid));
        let (t_md, t_csv) = (tbl.clone(), tbl.clone());
        let btn_h = [24.0, 44.0][compact as usize];
        let copy_md_btn = ui_pressable("table-copy-md", move || {
            copy_with_toast(s, oarchat_markdown::table_to_markdown(&t_md), s.tr("toastCopiedTableMarkdown"));
        }).min_h(px(btn_h)).px(px(8.0)).rounded(px(R::SM)).hover(|st| st.bg(P::surface()))
          .flex_row().items_center().gap(px(4.0))
          .child(tide_icon(I::Copy, 12.0, P::ink3()))
          .child(ui_txt(s.t("tableCopyMarkdown"), T::CAPTION, FontWeight::MEDIUM, P::ink2()));
        let copy_csv_btn = ui_pressable("table-copy-csv", move || {
            copy_with_toast(s, oarchat_markdown::table_to_csv(&t_csv), s.tr("toastCopiedTableCsv"));
        }).min_h(px(btn_h)).px(px(8.0)).rounded(px(R::SM)).hover(|st| st.bg(P::surface()))
          .flex_row().items_center().gap(px(4.0))
          .child(tide_icon(I::FileSpreadsheet, 12.0, P::ink3()))
          .child(ui_txt(s.t("tableCopyCsv"), T::CAPTION, FontWeight::MEDIUM, P::ink2()));
        let mut actions = ui_row(4.0).flex_wrap().child(copy_md_btn).child(copy_csv_btn);
        if allow_exp && (compact || cols >= 3) {
            let tm = tbl.clone();
            let exp = ui_pressable("markdown-table-expand", move || s.overlay.set(Some(ActiveOverlay::ExpandedTable(tm.clone()))))
                .min_h(px(btn_h)).px(px(8.0)).rounded(px(R::SM)).hover(|st| st.bg(P::surface()))
                .flex_row().items_center().gap(px(4.0))
                .child(tide_icon(I::Maximize2, 12.5, P::accent()))
                .child(ui_txt(s.t("tableExpandView"), T::CAPTION, FontWeight::SEMIBOLD, P::accent()));
            actions = actions.child(exp);
        }
        let mut footer = ui_row(6.0).test_id("markdown-table-footer").w_full().min_h(px([30.0, 44.0][compact as usize]))
            .px(px([10.0, 12.0][compact as usize])).py(px([2.0, 0.0][compact as usize]))
            .bg(P::subtle()).border_t_1().border_color(P::line()).flex_wrap().justify_between().select_none();
        if compact && cols >= 3 {
            footer = footer.child(
                text(s.tr_args("tableSwipeHint", &[("cols", &cols.to_string())]))
                    .text_size(px(T::MICRO))
                    .line_height(px(T::MICRO_LINE_HEIGHT_PX))
                    .text_color(P::ink3()),
            );
        }
        card = card.child(footer.child(actions));
        card
    };
    pub(crate) fn render_markdown_blocks(store: ClientStore, msg_id: Uuid, blocks: &[MarkdownBlock], body_size: f32, body_lh: f32, has_at: bool) -> View => {
        render_markdown_blocks_ext(store, msg_id, blocks, body_size, body_lh, has_at, None, false, true)
    };
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn render_markdown_blocks_ext(
        store: ClientStore, msg_id: Uuid, blocks: &[MarkdownBlock], body_size: f32, body_lh: f32,
        has_at: bool, raw_body: Option<&str>, can_toggle_tasks: bool, allow_select: bool,
    ) -> View => {
        render_markdown_blocks_ext_with_gate(
            store, msg_id, blocks, body_size, body_lh, has_at, raw_body, can_toggle_tasks, allow_select, None,
        )
    };
    #[allow(clippy::too_many_arguments)]
    fn render_markdown_blocks_ext_with_gate(
        store: ClientStore, msg_id: Uuid, blocks: &[MarkdownBlock], body_size: f32, body_lh: f32,
        has_at: bool, raw_body: Option<&str>, can_toggle_tasks: bool, allow_select: bool,
        hover_gate: Option<StreamHoverGate>,
    ) -> View => {
        render_markdown_blocks_ext_with_gate_and_suffix(
            store, msg_id, blocks, body_size, body_lh, has_at, raw_body,
            can_toggle_tasks, allow_select, hover_gate, None,
        )
    };
    #[allow(clippy::too_many_arguments)]
    fn render_markdown_blocks_ext_with_gate_and_suffix(
        store: ClientStore, msg_id: Uuid, blocks: &[MarkdownBlock], body_size: f32, body_lh: f32,
        has_at: bool, raw_body: Option<&str>, can_toggle_tasks: bool, allow_select: bool,
        hover_gate: Option<StreamHoverGate>, trailing_suffix: Option<View>,
    ) -> View => {
        let ctx = if has_at { MentionContext::from_store(store) } else { MentionContext::empty() };
        let mut ctrs = BlockCounters::new(allow_select);
        render_blocks_inner_with_suffix(
            store, msg_id, blocks, body_size, body_lh, false, 0, 0, &ctx, raw_body,
            can_toggle_tasks, &mut ctrs, hover_gate, trailing_suffix,
        )
    };
    #[allow(clippy::too_many_arguments)]
    fn render_single_block_inner_with_suffix(
        s: ClientStore, mid: Uuid, blk: &MarkdownBlock, bsz: f32, blh: f32,
        muted: bool, list_depth: usize, nest_depth: usize, ctx: &MentionContext, raw_body: Option<&str>,
        can_toggle_tasks: bool, ctrs: &mut BlockCounters, hover_gate: Option<StreamHoverGate>,
        trailing_suffix: Option<View>,
    ) -> View => {
        match blk {
            MarkdownBlock::Paragraph(inl) => {
                let para = render_inline_para_with_suffix(
                    s, mid, inl, InlineStyle { font_size: bsz, line_height: blh, tracking_px: 0.0, tabular_nums: false, bold: false, italic: false, strike: false, muted, selectable: ctrs.allow_select }, ctx, &mut ctrs.spoilers, trailing_suffix,
                );
                if nest_depth == 0 && !s.viewport_flags_memo.get_untracked().is_touch_or_compact {
                    para.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    para
                }
            }
            MarkdownBlock::Heading { level, inlines } => {
                let (sz, mult, pt, pb, hm, trk) = match level {
                    1 => (bsz + 5.0, 1.26, 16.0, 4.0, false, T::TRACKING_TITLE_LG_PX),
                    2 => (bsz + 3.0, 1.30, 14.0, 4.0, false, T::TRACKING_TITLE_PX),
                    3 => (bsz + 1.0, 1.34, 10.0, 2.0, false, 0.0),
                    4 => (bsz, 1.38, 8.0, 2.0, false, 0.0),
                    5 => (bsz, 1.40, 6.0, 2.0, false, 0.0),
                    _ => (bsz, 1.40, 6.0, 2.0, true, 0.0),
                };
                let st = InlineStyle { font_size: sz, line_height: (sz * mult).round(), tracking_px: trk, tabular_nums: false, bold: true, italic: false, strike: false, muted: muted || hm, selectable: ctrs.allow_select };
                let v = view().w_full().pt(px(pt)).pb(px(pb)).child(render_inline_para(s, mid, inlines, st, ctx, &mut ctrs.spoilers));
                if nest_depth == 0 && !s.viewport_flags_memo.get_untracked().is_touch_or_compact {
                    v.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    v
                }
            }
            MarkdownBlock::BlockQuote(inner) => {
                let v = view().w_full().rounded(px(8.0)).bg(P::subtle()).overflow_hidden().flex_row().items_stretch()
                    .child(view().w(px(2.5)).flex_shrink_0().bg(P::quote_accent_bar()))
                    .child(view().flex_1().min_w(px(0.0)).pl(px(12.0)).pr(px(13.0)).py(px(7.0))
                        .child(render_blocks_inner(s, mid, inner, bsz, blh, true, list_depth, nest_depth + 1, ctx, raw_body, can_toggle_tasks, ctrs, hover_gate)));
                if nest_depth == 0 && !s.viewport_flags_memo.get_untracked().is_touch_or_compact {
                    v.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    v
                }
            }
            MarkdownBlock::Callout { kind, title, blocks: inner } => {
                let (slug, bg, bdr, bar, fg, ic) = match kind {
                    CalloutKind::Note => ("note", P::accent_soft(), P::accent_border(), P::accent(), P::accent(), I::Info),
                    CalloutKind::Tip => ("tip", P::green_soft(), P::green_border(), P::green(), P::green(), I::Lightbulb),
                    CalloutKind::Important => ("important", P::purple_soft(), P::purple_border(), P::purple(), P::purple(), I::Sparkles),
                    CalloutKind::Warning => ("warning", P::amber_soft(), P::amber_border(), P::amber_text(), P::amber_text(), I::AlertTriangle),
                    CalloutKind::Caution => ("caution", P::red_soft(), P::danger_border(), P::red(), P::red(), I::AlertCircle),
                };
                let title_str = title.clone().unwrap_or_else(|| s.tr(kind.i18n_label_key()));
                let hdr = ui_row(6.0).child(tide_icon(ic, 14.0, fg)).child(ui_txt(title_str, T::BODY_DESKTOP.min(bsz), FontWeight::SEMIBOLD, fg));
                let mut content = ui_col(4.0).flex_1().min_w(px(0.0)).pl(px(12.0)).pr(px(13.0)).py(px(9.0)).child(hdr);
                if !inner.is_empty() {
                    content = content.child(render_blocks_inner(s, mid, inner, bsz, blh, muted, list_depth, nest_depth + 1, ctx, raw_body, can_toggle_tasks, ctrs, hover_gate));
                }
                let v = view().test_id(&format!("md-callout-{slug}")).w_full().rounded(px(R::MD)).bg(bg)
                    .border_1().border_color(bdr).overflow_hidden().flex_row().items_stretch()
                    .child(view().w(px(3.0)).flex_shrink_0().bg(bar))
                    .child(content);
                if nest_depth == 0 && !s.viewport_flags_memo.get_untracked().is_touch_or_compact {
                    v.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    v
                }
            }
            MarkdownBlock::Details { summary, blocks: inner } => {
                let det_idx = ctrs.details;
                ctrs.details += 1;
                let det_key = format!("{mid}:{det_idx}");
                let (k1, k2) = (det_key.clone(), det_key);
                let expanded = computed(move || s.details_expanded_ids.with(|set| set.contains(&k1)));
                let touch = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
                let rm = s.viewport.get_untracked().reduce_motion;
                let lbl = if summary.trim().is_empty() { s.tr("detailsDefaultSummary") } else { summary.clone() };
                let inner_blocks = inner.clone();
                let inner_ctx = ctx.clone();
                let inner_raw = raw_body.map(str::to_string);
                let inner_ctrs = ctrs.clone();
                // Deterministically advance outer counters across collapsed/lazy inner blocks
                // so following tasks, spoilers, nested details, math, and code cards never collide.
                advance_block_counters(inner, ctrs, nest_depth + 1);
                let hdr = ui_pressable(&format!("md-details-toggle-{mid}-{det_idx}"), move || {
                    s.trigger_haptic(nsh_core::Haptic::Selection);
                    s.toggle_details_expanded(k2.clone());
                }).w_full().min_h(px([34.0, 44.0][touch as usize])).px(px(12.0)).py(px(6.0))
                  .hover(|st| st.bg(P::paper2())).flex_row().items_center().gap(px(8.0))
                  .child(
                      view()
                          .flex_shrink_0()
                          .rotate(move || deg(if expanded.get() { 90.0 } else { 0.0 }))
                          .transition_transform()
                          .duration(M::duration(M::CONTROL_MS, rm))
                          .ease_bezier(M::EASE_OUT_CUBIC[0], M::EASE_OUT_CUBIC[1], M::EASE_OUT_CUBIC[2], M::EASE_OUT_CUBIC[3])
                          .child(tide_icon(I::ChevronRight, 14.0, P::ink3())),
                  )
                  .child(ui_txt(lbl, T::BODY_DESKTOP.min(bsz), FontWeight::SEMIBOLD, P::ink()).flex_1().min_w(px(0.0)).truncate());
                let body_panel = when(move || expanded.get(), move || {
                    let mut c = inner_ctrs.clone();
                    let panel = view().w_full().p(px(12.0)).bg(P::surface()).border_t_1().border_color(P::line())
                        .child(render_blocks_inner(
                            s, mid, &inner_blocks, bsz, blh, muted, list_depth, nest_depth + 1, &inner_ctx,
                            inner_raw.as_deref(), can_toggle_tasks, &mut c, hover_gate,
                        ));
                    enter_surface_fade(panel, rm)
                });
                let v = view().test_id(&format!("md-details-{mid}-{det_idx}")).w_full().rounded(px(R::MD))
                    .bg(P::subtle()).border_1().border_color(P::line()).overflow_hidden().flex_col()
                    .child(hdr).child(body_panel);
                if nest_depth == 0 && !touch {
                    v.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    v
                }
            }
            MarkdownBlock::MathBlock(tex) => {
                let m_idx = ctrs.math;
                ctrs.math += 1;
                render_math_block_card(s, mid, m_idx, tex.clone(), bsz, ctrs.allow_select, hover_gate)
            }
            MarkdownBlock::List { ordered_start, items } => {
                let touch = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
                let mut lc = ui_col(4.0).w_full();
                if list_depth > 0 { lc = lc.pl(px(20.0)); }
                for (i, item) in items.iter().enumerate() {
                    let item_muted = muted || item.checked == Some(true);
                    let lead = if let Some(chk) = item.checked {
                        let task_idx = ctrs.tasks;
                        ctrs.tasks += 1;
                        let b_sz = bsz.clamp(14.0, 16.0);
                        let box_v = view().test_id(["md-task-unchecked", "md-task-checked"][chk as usize])
                            .w(px(b_sz)).h(px(b_sz)).rounded(px(4.0)).items_center().justify_center();
                        let box_v = if chk { box_v.bg(P::accent()).child(tide_icon(I::Check, 10.5, P::on_brand())) }
                            else { box_v.bg(P::surface()).border_1().border_color(P::line_strong()) };
                        if can_toggle_tasks && !mid.is_nil() && let Some(src) = raw_body {
                            let src_owned = src.to_string();
                            let hit_sz = [20.0, 44.0][touch as usize];
                            ui_pressable(&format!("md-task-toggle-{mid}-{task_idx}"), move || {
                                let target_msg = s.messages.with_untracked(|all| {
                                    all.iter()
                                        .find(|m| m.stable_key() == mid || m.id == mid)
                                        .map(|m| (m.id, m.body.clone(), m.pending_outbox))
                                });
                                let (actual_mid, latest, pending) = match target_msg {
                                    Some((id, body, p)) => (id, body, p),
                                    None => (mid, src_owned.clone(), false),
                                };
                                if pending {
                                    return;
                                }
                                if let Some(next_md) = oarchat_markdown::toggle_task_checkbox(&latest, task_idx) {
                                    s.trigger_haptic(nsh_core::Haptic::Selection);
                                    s.edit_message_body(actual_mid, next_md);
                                }
                            }).flex_shrink_0().w(px(hit_sz)).h(px(hit_sz)).rounded(px(R::XS))
                              .hover(|st| st.bg(P::accent_soft()))
                              .tooltip(oarchat_tooltip(SharedString::from(s.t("taskChecklistToggleHint"))))
                              .items_center().justify_center().child(box_v)
                        } else {
                            view().flex_shrink_0().pt(px(((blh - b_sz) * 0.5).max(2.0))).pr(px(2.0)).child(box_v)
                        }
                    } else {
                        let b = ordered_start.map_or_else(|| ["•", "◦", "▪"][list_depth.min(2)].to_string(), |st| format!("{}.", st + i as u64));
                        view().flex_shrink_0().min_w(px(14.0))
                            .child(text(b).text_size(px(bsz)).line_height(px(blh)).tabular_nums().select_none().text_color(P::ink3()))
                    };
                    lc = lc.child(view().w_full().flex_row().items_start().gap(px(6.0)).child(lead)
                        .child(view().flex_1().min_w(px(0.0)).child(render_blocks_inner(s, mid, &item.blocks, bsz, blh, item_muted, list_depth + 1, nest_depth + 1, ctx, raw_body, can_toggle_tasks, ctrs, hover_gate))));
                }
                if nest_depth == 0 && !touch {
                    lc.max_w(px(T::CHAT_PROSE_MAX_WIDTH_PX))
                } else {
                    lc
                }
            }
            MarkdownBlock::Table(td) => render_table_inner(s, mid, td, bsz, blh, true, ctx, &mut ctrs.spoilers, ctrs.allow_select),
            MarkdownBlock::ThematicBreak => ui_divider(),
            MarkdownBlock::CodeCard { language, code, show_line_numbers, .. } => {
                let card_idx = ctrs.code_cards;
                ctrs.code_cards += 1;
                render_code_card(s, mid, card_idx, language.clone(), code.clone(), *show_line_numbers, ctrs.allow_select, hover_gate)
            }
        }
    };
    #[allow(clippy::too_many_arguments)]
    fn render_blocks_inner(
        s: ClientStore, mid: Uuid, blocks: &[MarkdownBlock], bsz: f32, blh: f32,
        muted: bool, list_depth: usize, nest_depth: usize, ctx: &MentionContext, raw_body: Option<&str>,
        can_toggle_tasks: bool, ctrs: &mut BlockCounters, hover_gate: Option<StreamHoverGate>,
    ) -> View => {
        render_blocks_inner_with_suffix(
            s, mid, blocks, bsz, blh, muted, list_depth, nest_depth, ctx, raw_body,
            can_toggle_tasks, ctrs, hover_gate, None,
        )
    };
    #[allow(clippy::too_many_arguments)]
    fn render_blocks_inner_with_suffix(
        s: ClientStore, mid: Uuid, blocks: &[MarkdownBlock], bsz: f32, blh: f32,
        muted: bool, list_depth: usize, nest_depth: usize, ctx: &MentionContext, raw_body: Option<&str>,
        can_toggle_tasks: bool, ctrs: &mut BlockCounters, hover_gate: Option<StreamHoverGate>,
        mut trailing_suffix: Option<View>,
    ) -> View => {
        if nest_depth >= MAX_RENDER_DEPTH {
            let plain = flatten_blocks_plain_iter(blocks);
            if plain.is_empty() {
                return view();
            }
            if let Some(sfx) = trailing_suffix {
                let mut r = text("")
                    .text_size(px(bsz))
                    .line_height(px(blh))
                    .text_color([P::ink(), P::ink2()][muted as usize]);
                r = if ctrs.allow_select { r.select_text() } else { r.select_none() };
                let t = text(plain)
                    .text_size(px(bsz))
                    .line_height(px(blh))
                    .text_color([P::ink(), P::ink2()][muted as usize]);
                return view().w_full().min_w(px(0.0)).child(r.child(t).child(sfx));
            }
            let mut t = text(plain)
                .text_size(px(bsz))
                .line_height(px(blh))
                .text_color([P::ink(), P::ink2()][muted as usize]);
            t = if ctrs.allow_select { t.select_text() } else { t.select_none() };
            return view().w_full().min_w(px(0.0)).child(t);
        }
        if let [single] = blocks {
            return render_single_block_inner_with_suffix(
                s, mid, single, bsz, blh, muted, list_depth, nest_depth, ctx, raw_body,
                can_toggle_tasks, ctrs, hover_gate, trailing_suffix,
            );
        }
        let last_idx = blocks.len().saturating_sub(1);
        blocks.iter().enumerate().fold(ui_col(6.0), |col, (idx, blk)| {
            let sfx = if idx == last_idx { trailing_suffix.take() } else { None };
            col.child(render_single_block_inner_with_suffix(
                s, mid, blk, bsz, blh, muted, list_depth, nest_depth, ctx, raw_body,
                can_toggle_tasks, ctrs, hover_gate, sfx,
            ))
        })
    };
    fn render_math_block_card(s: ClientStore, mid: Uuid, m_idx: usize, tex: String, bsz: f32, allow_select: bool, hover_gate: Option<StreamHoverGate>) -> View => {
        let tc = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
        let hov = signal(false);
        let raw_cp = tex.clone();
        let copy_btn = ui_pressable(&format!("md-math-copy-{mid}-{m_idx}"), move || {
            copy_with_toast(s, raw_cp.clone(), s.tr("toastCopiedLatex"));
        }).absolute().top(px(6.0)).right(px(6.0)).select_none()
          .min_w(px([26.0, 44.0][tc as usize])).min_h(px([26.0, 44.0][tc as usize]))
          .px(px(6.0)).rounded(px(R::XS)).bg(P::surface()).border_1().border_color(P::line())
          .hover(|st| st.bg(P::well()).border_color(P::line_strong()))
          .opacity(move || if tc || hov.get() { 1.0_f32 } else { 0.0_f32 })
          .pointer_events(move || {
              if tc || hov.get() {
                  PointerEvents::Auto
              } else {
                  PointerEvents::None
              }
          })
          .tooltip(oarchat_tooltip(SharedString::from(s.t("mathCopyLatex"))))
          .items_center().justify_center().child(tide_icon(I::Copy, 12.0, P::ink2()));
        let formula = text_view()
            .document(Some(Document::new(vec![Block::Math { tex }])))
            .styles(oarchat_math_block_text_view_styles(bsz + 2.0))
            .selectable(allow_select);
        view().test_id(&format!("md-math-block-{mid}-{m_idx}")).relative().w_full().rounded(px(R::MD))
            .bg(P::subtle()).border_1().border_color(P::line()).overflow_hidden()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !tc {
                    if let Some(g) = hover_gate { g.enter_card(hov); } else { hov.set(true); }
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if let Some(g) = hover_gate { g.leave_card(hov); } else { hov.set(false); }
            })
            .child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().w_full().child(
                view().min_w(relative(1.0)).px(px(18.0)).py(px(12.0)).items_center().justify_center().child(formula)
            ))
            .child(copy_btn)
    };
    fn render_diff_body(code: &str, wrap: bool, show_ln: bool, allow_select: bool) -> View => {
        let lines: Vec<&str> = if code.is_empty() { vec![""] } else { code.lines().collect() };
        let lc = lines.len().max(1);
        let num_w = [36.0, 44.0][(lc >= 100) as usize];
        let rows_root = if wrap { view().w_full().flex_col() } else { view().min_w(relative(1.0)).flex_col() };
        let rows = lines.into_iter().enumerate().fold(rows_root, |col, (idx, line)| {
            let (bg, fg, fw) = if line.starts_with("+++ ") || line.starts_with("--- ") || line.starts_with("diff --git") {
                (P::paper2(), P::ink2(), FontWeight::SEMIBOLD)
            } else if line.starts_with("@@") {
                (P::diff_hunk_bg(), P::diff_hunk_text(), FontWeight::SEMIBOLD)
            } else if line.starts_with('+') {
                (P::diff_add_bg(), P::diff_add_text(), FontWeight::NORMAL)
            } else if line.starts_with('-') {
                (P::diff_del_bg(), P::diff_del_text(), FontWeight::NORMAL)
            } else {
                (P::transparent(), P::ink(), FontWeight::NORMAL)
            };
            let mut row = if wrap {
                view().w_full().bg(bg).flex_row().items_start()
            } else {
                view().min_w(relative(1.0)).bg(bg).flex_row().items_start()
            };
            if show_ln && !wrap {
                row = row.child(
                    view().w(px(num_w)).flex_shrink_0().pl(px(10.0)).pr(px(8.0)).py(px(1.0))
                        .border_r_1().border_color(P::line()).items_end()
                        .child(text((idx + 1).to_string()).font_family(TideFontFamilies::MONO).text_size(px(12.0)).line_height(px(19.5)).tabular_nums().select_none().text_color(P::ink4())),
                );
            }
            let mut code_txt = text(if line.is_empty() { " ".to_string() } else { line.to_string() })
                .font_family(TideFontFamilies::MONO).text_size(px(12.0)).line_height(px(19.5))
                .font_weight(fw).text_color(fg);
            code_txt = if allow_select { code_txt.select_text() } else { code_txt.select_none() };
            let text_wrap = if wrap {
                view().flex_1().min_w(px(0.0)).px(px(10.0)).py(px(1.0)).child(code_txt)
            } else {
                code_txt = code_txt.number_of_lines(1);
                view().flex_shrink_0().px(px(10.0)).py(px(1.0)).child(code_txt)
            };
            row = row.child(text_wrap);
            col.child(row)
        });
        if wrap {
            view().w_full().py(px(6.0)).child(rows)
        } else {
            let padded = view().min_w(relative(1.0)).py(px(6.0)).child(rows);
            view().w_full().child(scroll().horizontal().bounces(false).oarchat_horizontal_scroll().w_full().child(padded))
        }
    };
    #[allow(clippy::too_many_arguments)]
    fn render_code_card(s: ClientStore, mid: Uuid, bi: usize, lang_opt: Option<String>, code: String, show_ln: bool, allow_select: bool, hover_gate: Option<StreamHoverGate>) -> View => {
        const COLLAPSE_THRESHOLD: usize = 18;
        const COLLAPSE_VISIBLE: usize = 14;
        let bk = format!("{mid}:{bi}");
        let (bk_t, bk_c, bk_cm, bk_wm, bk_em, bk_ex) = (bk.clone(), bk.clone(), bk.clone(), bk.clone(), bk.clone(), bk);
        let has_lang = lang_opt.as_deref().is_some_and(|l| !l.trim().is_empty());
        let is_diff = lang_opt.as_deref().is_some_and(|l| l.eq_ignore_ascii_case("diff") || l.eq_ignore_ascii_case("patch"));
        let total_lines = if code.is_empty() { 0 } else { code.lines().count() };
        let collapsible = total_lines > COLLAPSE_THRESHOLD;
        let lang_disp = {
            let l = lang_opt.as_deref().unwrap_or("Code");
            let mut ch = l.chars();
            ch.next().map_or_else(|| "Code".into(), |f| format!("{}{}", f.to_uppercase(), ch.as_str()))
        };
        let hov = signal(false);
        let wrapped = computed(move || s.code_block_wrap_ids.with(|set| set.contains(&bk_wm)));
        let copied = computed(move || s.copied_code_block_ids.with(|set| set.contains(&bk_cm)));
        let expanded = computed(move || !collapsible || s.code_block_expanded_ids.with(|set| set.contains(&bk_em)));
        let (cb_code, cb_hl) = (code.clone(), lang_opt);
        let tc = s.viewport_flags_memo.get_untracked().is_touch_or_compact;
        let body = dynamic(move || {
            let (wrap, exp) = (wrapped.get(), expanded.get());
            let visible_code: String = if exp || !collapsible {
                cb_code.clone()
            } else {
                cb_code.lines().take(COLLAPSE_VISIBLE).collect::<Vec<_>>().join("\n")
            };
            if is_diff {
                return view().key("code-diff").test_id(&format!("code-diff-body-{mid}-{bi}")).w_full().child(render_diff_body(&visible_code, wrap, show_ln, allow_select));
            }
            let lc = visible_code.lines().count().max(1);
            let mut blk = CodeBlock::new(cb_hl.clone(), visible_code);
            blk.wrap = wrap;
            let tv = view().test_id(&format!("code-body-{mid}-{bi}")).flex_1().min_w(px(0.0)).child(
                text_view().document(Some(Document::new(vec![Block::CodeBlock(blk)])))
                    .styles(oarchat_code_text_view_styles()).selectable(allow_select)
                    .code_block_language_label(false).code_block_scrollbar(!wrap && !tc),
            );
            if show_ln && !wrap {
                let mut lns = String::with_capacity(lc * 4);
                for n in 1..=lc {
                    if n > 1 { lns.push('\n'); }
                    let _ = write!(lns, "{n}");
                }
                let gut = view().w(px([36.0, 44.0][(lc >= 100) as usize])).flex_shrink_0().py(px(9.0)).pl(px(10.0)).pr(px(8.0))
                    .bg(P::paper2()).border_r_1().border_color(P::line()).items_end()
                    .child(text(lns).font_family(TideFontFamilies::MONO).text_size(px(12.0)).line_height(px(19.5)).tabular_nums().select_none().text_color(P::ink4()));
                view().key("code-gutter").w_full().flex_row().items_start().child(gut).child(tv)
            } else {
                view().key("code-plain").w_full().child(tv)
            }
        });
        let rm = s.viewport.get_untracked().reduce_motion;
        let (hh, bh, bpx) = ([30.0, 40.0][tc as usize], [22.0, 32.0][tc as usize], [7.0, 10.0][tc as usize]);
        let wrap_btn = ui_pressable(&format!("code-wrap-{mid}-{bi}"), move || {
            s.trigger_haptic(nsh_core::Haptic::Selection);
            s.toggle_code_block_wrap(bk_t.clone());
        }).h(px(bh)).px(px(bpx)).rounded(px(R::XS))
          .bg(move || [P::surface(), P::accent_soft()][wrapped.get() as usize])
          .border_1().border_color(move || [P::line(), P::accent_border()][wrapped.get() as usize])
          .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
          .flex_row().items_center().gap(px(4.0))
          .child(tide_icon(I::WrapText, 11.0, move || [P::ink2(), P::accent()][wrapped.get() as usize]))
          .child(text(s.t("nshCodeWrap")).text_size(px(T::MICRO)).text_color(move || [P::ink2(), P::accent()][wrapped.get() as usize]));
        let copy_btn = ui_pressable(&format!("code-copy-{mid}-{bi}"), move || {
            let (cp, km) = (code.clone(), bk_c.clone());
            s.trigger_haptic(nsh_core::Haptic::Selection);
            let write = set_clipboard_text(cp);
            crate::live_api::spawn_app(async move {
                if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                    s.show_toast(s.tr("toastCopyFailed"), OpsToastTone::Warning);
                } else {
                    s.mark_code_block_copied(km);
                    s.show_toast(s.t("nshToastCopiedCode").to_string(), OpsToastTone::Success);
                }
            });
        }).h(px(bh)).px(px(bpx)).rounded(px(R::XS))
          .bg(move || [P::surface(), P::green_soft()][copied.get() as usize])
          .border_1().border_color(move || [P::line(), P::green_border()][copied.get() as usize])
          .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
          .flex_row().items_center().gap(px(4.0))
          .child(dynamic(move || {
              let c = copied.get();
              tide_icon([I::Copy, I::Check][c as usize], 11.0, [P::ink2(), P::green()][c as usize])
          }))
          .child(ui_txt(move || s.tr(if copied.get() { "copiedShortLabel" } else { "nshCodeCopy" }), T::MICRO, FontWeight::MEDIUM, P::ink2())
              .text_color(move || [P::ink2(), P::green()][copied.get() as usize]));
        let hdr = ui_row(0.0).w_full().h(px(hh)).px(px(11.0)).bg(P::paper2()).border_b_1().border_color(P::line()).justify_between().select_none()
            .child(ui_row(6.0)
                .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg([P::ink4(), P::accent()][has_lang as usize]))
                .child(
                    ui_txt(lang_disp, T::MICRO, FontWeight::SEMIBOLD, P::ink2())
                        .font_family(TideFontFamilies::MONO)
                        .line_height(px(T::MICRO_LINE_HEIGHT_PX))
                        .letter_spacing(px(T::TRACKING_EYEBROW_PX)),
                ))
            .child(ui_row(6.0).transition()
                .opacity(move || if tc || hov.get() || wrapped.get() || copied.get() { 1.0_f32 } else { 0.0_f32 })
                .pointer_events(move || {
                    if tc || hov.get() || wrapped.get() || copied.get() {
                        PointerEvents::Auto
                    } else {
                        PointerEvents::None
                    }
                })
                .transition_opacity()
                .duration(M::duration(M::HOVER_BAR_MS, rm))
                .ease_out()
                .child(wrap_btn).child(copy_btn));
        let mut card = view().test_id(&format!("code-card-{mid}-{bi}")).w_full().rounded(px(10.0)).bg(P::code_surface())
            .border_1().border_color(P::line_strong()).overflow_hidden().flex_col()
            .on_mouse_enter(move |_: &MouseEvent| {
                if !tc {
                    if let Some(g) = hover_gate { g.enter_card(hov); } else { hov.set(true); }
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                if let Some(g) = hover_gate { g.leave_card(hov); } else { hov.set(false); }
            })
            .child(hdr).child(body);
        if collapsible {
            let expand_bar = ui_pressable(&format!("code-expand-{mid}-{bi}"), move || {
                s.trigger_haptic(nsh_core::Haptic::Selection);
                s.toggle_code_block_expanded(bk_ex.clone());
            }).w_full().min_h(px([30.0, 44.0][tc as usize])).px(px(12.0)).select_none()
              .bg(P::paper2()).border_t_1().border_color(P::line())
              .hover(|st| st.bg(P::subtle())).flex_row().items_center().justify_center().gap(px(5.0))
              .child(
                  view()
                      .flex_shrink_0()
                      .rotate(move || deg(if expanded.get() { 180.0 } else { 0.0 }))
                      .transition_transform()
                      .duration(M::duration(M::CONTROL_MS, rm))
                      .ease_bezier(M::EASE_OUT_CUBIC[0], M::EASE_OUT_CUBIC[1], M::EASE_OUT_CUBIC[2], M::EASE_OUT_CUBIC[3])
                      .child(tide_icon(I::ChevronDown, 13.0, P::accent())),
              )
              .child(ui_txt(move || {
                  if expanded.get() { s.tr("codeBlockCollapseLines") }
                  else { s.tr_args("codeBlockExpandLines", &[("count", &total_lines.to_string())]) }
              }, T::MICRO, FontWeight::SEMIBOLD, P::accent()));
            card = card.child(expand_bar);
        }
        card
    };
    pub(crate) fn oarchat_code_text_view_styles() -> TextViewStyles => {
        thread_local! {
            static STYLES: TextViewStyles = {
                let ps = |r: StyleRefinement| Some(PartStyle::from(Style::from(r)));
                TextViewStyles {
                    root: ps(StyleRefinement::default().w_full()),
                    code_block: ps(StyleRefinement::default().w_full().border(px(0.0)).border_none().rounded(px(0.0)).bg(P::transparent()).text_size(px(13.0)).line_height(px(19.5))),
                    code_block_code: ps(StyleRefinement::default().font_family(TideFontFamilies::MONO).text_size(px(13.0)).line_height(px(19.5)).text_color(P::ink()).px(px(12.0)).py(px(9.0))),
                    ..TextViewStyles::default()
                }
            };
        }
        STYLES.with(Clone::clone)
    };
    fn oarchat_math_block_text_view_styles(sz: f32) -> TextViewStyles => {
        let ps = |r: StyleRefinement| Some(PartStyle::from(Style::from(r)));
        TextViewStyles {
            root: ps(StyleRefinement::default().w_full().items_center().justify_center()),
            math_block: ps(StyleRefinement::default().text_size(px(sz)).line_height(px(sz * 1.45)).text_color(P::ink()).bg(P::transparent()).p(px(0.0))),
            ..TextViewStyles::default()
        }
    };
    fn oarchat_inline_math_text_view_styles(sz: f32) -> TextViewStyles => {
        let ps = |r: StyleRefinement| Some(PartStyle::from(Style::from(r)));
        TextViewStyles {
            root: ps(StyleRefinement::default().bg(P::transparent()).p(px(0.0))),
            paragraph: ps(StyleRefinement::default().text_size(px(sz)).line_height(px(sz * 1.35)).text_color(P::ink()).p(px(0.0)).m(px(0.0))),
            math: ps(StyleRefinement::default().text_size(px(sz)).text_color(P::ink()).bg(P::transparent()).p(px(0.0))),
            ..TextViewStyles::default()
        }
    };
    fn pinned_code_text_view_styles() -> TextViewStyles => {
        thread_local! {
            static STYLES: TextViewStyles = {
                let ps = |r: StyleRefinement| Some(PartStyle::from(Style::from(r)));
                TextViewStyles {
                    root: ps(StyleRefinement::default().w_full()),
                    code_block: ps(StyleRefinement::default().w_full().border(px(0.0)).border_none().rounded(px(0.0)).bg(P::transparent()).text_size(px(11.0)).line_height(px(17.0))),
                    code_block_code: ps(StyleRefinement::default().font_family(TideFontFamilies::MONO).text_size(px(11.0)).line_height(px(17.0)).text_color(P::ink()).px(px(10.0)).py(px(7.0))),
                    ..TextViewStyles::default()
                }
            };
        }
        STYLES.with(Clone::clone)
    };
    fn push_pinned_mention_spans(mut p: Text, s: &str, st: InlineStyle, ctx: &MentionContext) -> Text => {
        if !s.contains('@') {
            return if s.is_empty() { p } else { p.child(apply_inline_style(text(s.to_string()), st, false)) };
        }
        let (b, mut cur, mut sc) = (s.as_bytes(), 0usize, 0usize);
        while sc < b.len() {
            if b[sc] == b'@' && let Some((ml, kind, _, _)) = match_mention_at(s, sc, ctx) {
                if sc > cur { p = p.child(apply_inline_style(text(s[cur..sc].to_string()), st, false)); }
                let emp = kind == MentionKind::Emphasized;
                let (fg, bg, bc) = if emp {
                    (P::amber_text(), P::amber_soft(), P::amber_border())
                } else {
                    (P::accent(), P::accent_soft(), P::accent_border())
                };
                let chip = view()
                    .test_id(["pinned-mention-member", "pinned-mention-emphasized"][emp as usize])
                    .px(px(5.0)).py(px(0.5)).rounded(px(5.0))
                    .bg(bg).border_1().border_color(bc)
                    .child(ui_txt(s[sc..sc + ml].to_string(), (st.font_size - 0.5).max(11.0), FontWeight::SEMIBOLD, fg));
                p = p.child(chip);
                sc += ml;
                cur = sc;
            } else {
                sc += s[sc..].chars().next().unwrap().len_utf8();
            }
        }
        if cur < b.len() { p = p.child(apply_inline_style(text(s[cur..].to_string()), st, false)); }
        p
    };
    fn push_pinned_inline_nodes(mut p: Text, nodes: &[InlineNode], st: InlineStyle, ctx: &MentionContext, is_link: bool, depth: usize) -> Text => {
        if depth >= MAX_RENDER_DEPTH {
            let mut plain = String::new();
            flatten_inlines_plain_iter(nodes, &mut plain);
            if !plain.is_empty() {
                p = p.child(apply_inline_style(text(plain), st, is_link));
            }
            return p;
        }
        for n in nodes {
            match n {
                InlineNode::Text(s) => {
                    if is_link {
                        p = p.child(apply_inline_style(text(s.clone()), st, true));
                    } else {
                        p = push_pinned_mention_spans(p, s, st, ctx);
                    }
                }
                InlineNode::Strong(inlines) => p = push_pinned_inline_nodes(p, inlines, InlineStyle { bold: true, ..st }, ctx, is_link, depth + 1),
                InlineNode::Emphasis(inlines) => p = push_pinned_inline_nodes(p, inlines, InlineStyle { italic: true, ..st }, ctx, is_link, depth + 1),
                InlineNode::Strikethrough(inlines) => p = push_pinned_inline_nodes(p, inlines, InlineStyle { strike: true, ..st }, ctx, is_link, depth + 1),
                InlineNode::Code(code) => {
                    let csz = T::inline_code_size(st.font_size);
                    let mut ct = text(code.clone())
                        .font_family(TideFontFamilies::MONO)
                        .text_size(px(csz))
                        .line_height(px(T::default_line_height(csz)))
                        .text_color(P::ink());
                    if st.bold { ct = ct.font_weight(FontWeight::BOLD); }
                    if st.italic { ct = ct.italic(); }
                    if st.strike { ct = ct.line_through(); }
                    let pill = view()
                        .test_id("pinned-inline-code")
                        .px(px(5.0)).py(px(0.5)).rounded(px(4.0))
                        .bg(P::subtle()).border_1().border_color(P::line())
                        .child(ct);
                    p = p.child(pill);
                }
                InlineNode::Math(tex) => {
                    let sz = (st.font_size * 0.94).max(11.5);
                    let tv = text_view()
                        .document(Some(Document::new(vec![Block::Paragraph {
                            content: vec![TvInline::Math { tex: tex.clone() }],
                            align: Default::default(),
                        }])))
                        .styles(oarchat_inline_math_text_view_styles(sz))
                        .selectable(false);
                    let pill = view()
                        .px(px(4.5)).py(px(0.5)).rounded(px(4.0))
                        .bg(P::subtle()).border_1().border_color(P::line())
                        .pointer_events(nsh_core::PointerEvents::None)
                        .child(tv);
                    p = p.child(pill);
                }
                InlineNode::Spoiler(_) => {
                    let pill = view()
                        .px(px(5.0)).py(px(0.5)).rounded(px(4.0))
                        .bg(P::spoiler_bg())
                        .child(text("\u{2022}\u{2022}\u{2022}").text_size(px((st.font_size - 1.0).max(10.5))).text_color(P::ink3()));
                    p = p.child(pill);
                }
                InlineNode::Link { url, label } => {
                    if let Some(norm) = oarchat_markdown::normalize_markdown_link(url) {
                        let fb;
                        let inner = if label.is_empty() { fb = [InlineNode::Text(norm)]; &fb[..] } else { label.as_slice() };
                        p = push_pinned_inline_nodes(p, inner, st, ctx, true, depth + 1);
                    } else {
                        p = push_pinned_inline_nodes(p, label, st, ctx, false, depth + 1);
                    }
                }
                InlineNode::SoftBreak | InlineNode::HardBreak => p = p.child(text(" ")),
            }
        }
        p
    };
    fn render_pinned_inline_para(nodes: &[InlineNode], st: InlineStyle, ctx: &MentionContext, max_lines: f32) -> View => {
        let mut r = text("")
            .text_size(px(st.font_size))
            .line_height(px(st.line_height))
            .text_color([P::ink(), P::ink2()][st.muted as usize]);
        if st.bold { r = r.font_weight(FontWeight::BOLD); }
        view()
            .w_full()
            .min_w(px(0.0))
            .max_h(px((st.line_height * max_lines).ceil()))
            .overflow_hidden()
            .child(push_pinned_inline_nodes(r, nodes, st, ctx, false, 0))
    };
    fn render_pinned_code_snippet(s: ClientStore, mid: Uuid, idx: usize, lang_opt: Option<&str>, code: &str) -> View => {
        const MAX_LINES: usize = 3;
        let has_lang = lang_opt.is_some_and(|l| !l.trim().is_empty());
        let lang_disp = {
            let l = lang_opt.filter(|x| !x.trim().is_empty()).unwrap_or("Code");
            let mut ch = l.chars();
            ch.next().map_or_else(|| "Code".into(), |f| format!("{}{}", f.to_uppercase(), ch.as_str()))
        };
        let all_lines: Vec<&str> = code.lines().collect();
        let mut preview_lines: Vec<String> = all_lines.iter().take(MAX_LINES).map(|l| (*l).to_string()).collect();
        if all_lines.len() > MAX_LINES && let Some(last) = preview_lines.last_mut() {
            last.push_str("  \u{2026}");
        }
        let visible_code = if preview_lines.is_empty() { " ".to_string() } else { preview_lines.join("\n") };
        let mut blk = CodeBlock::new(lang_opt.map(ToOwned::to_owned), visible_code);
        blk.wrap = true;
        let hdr = ui_row(0.0)
            .w_full()
            .px(px(9.0))
            .py(px(4.0))
            .bg(P::subtle())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .child(
                ui_row(5.0)
                    .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg([P::ink4(), P::accent()][has_lang as usize]))
                    .child(
                        ui_txt(lang_disp, T::MICRO, FontWeight::SEMIBOLD, P::ink2())
                            .font_family(TideFontFamilies::MONO)
                            .line_height(px(T::MICRO_LINE_HEIGHT_PX))
                            .letter_spacing(px(T::TRACKING_EYEBROW_PX)),
                    ),
            )
            .child(
                text(s.tr("pinnedCodeSnippetBadge"))
                    .text_size(px(T::MICRO))
                    .line_height(px(T::MICRO_LINE_HEIGHT_PX))
                    .text_color(P::ink3()),
            );
        let code_view = view()
            .w_full()
            .pointer_events(nsh_core::PointerEvents::None)
            .child(
                text_view()
                    .document(Some(Document::new(vec![Block::CodeBlock(blk)])))
                    .styles(pinned_code_text_view_styles())
                    .selectable(false)
                    .code_block_language_label(false)
                    .code_block_scrollbar(false),
            );
        view()
            .test_id(&format!("pinned-code-preview-{mid}-{idx}"))
            .w_full()
            .rounded(px(R::SM))
            .bg(P::code_surface())
            .border_1()
            .border_color(P::line())
            .overflow_hidden()
            .flex_col()
            .child(hdr)
            .child(code_view)
    };
    /// Renders a rich, card-tap-safe Quiet Precision v5.0 Markdown preview for a
    /// Pinned Message card: inline code pills, `@self` / `@other` mention chips,
    /// and compact 3-line syntax-highlighted code snippets, backed by the async
    /// `parsed_markdown_cache` with zero raw-Markdown leakage before cache hits.
    pub(crate) fn render_pinned_markdown_preview(
        store: ClientStore,
        msg_id: Uuid,
        body: String,
        body_size: f32,
        body_lh: f32,
    ) -> View => {
        let content_key = ClientStore::markdown_content_key(&body);
        let has_at = body.contains('@');
        view().w_full().min_w(px(0.0)).child(dynamic(move || {
            let parsed_opt = store.parsed_markdown_cache.watch(content_key);
            let ctx = if has_at { MentionContext::from_store(store) } else { MentionContext::empty() };
            let base_st = InlineStyle { font_size: body_size, line_height: body_lh, tracking_px: 0.0, tabular_nums: false, bold: false, italic: false, strike: false, muted: false, selectable: false };
            let Some(entry) = parsed_opt else {
                let stripped = crate::mentions_view::strip_markdown_fast(&body);
                if stripped.is_empty() {
                    return view().key("pinned-md-empty");
                }
                let t = text("")
                    .text_size(px(body_size))
                    .line_height(px(body_lh))
                    .text_color(P::ink());
                return view()
                    .key("pinned-md-fallback")
                    .w_full()
                    .min_w(px(0.0))
                    .max_h(px((body_lh * 3.0).ceil()))
                    .overflow_hidden()
                    .child(push_pinned_mention_spans(t, &stripped, base_st, &ctx));
            };

            let mut col = ui_col(6.0).key("pinned-md-rich").w_full().min_w(px(0.0));
            let mut rendered_blocks = 0usize;
            let mut rendered_code = 0usize;
            for blk in &entry.content.blocks {
                if rendered_blocks >= 3 {
                    break;
                }
                match blk {
                    MarkdownBlock::Paragraph(inlines) => {
                        col = col.child(render_pinned_inline_para(inlines, base_st, &ctx, 3.0));
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::Heading { inlines, .. } => {
                        let st = InlineStyle { bold: true, ..base_st };
                        col = col.child(render_pinned_inline_para(inlines, st, &ctx, 2.0));
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::CodeCard { language, code, .. } => {
                        if rendered_code >= 1 {
                            continue;
                        }
                        col = col.child(render_pinned_code_snippet(store, msg_id, rendered_code, language.as_deref(), code));
                        rendered_code += 1;
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::BlockQuote(inner) => {
                        if let Some(MarkdownBlock::Paragraph(inlines)) = inner.first() {
                            let qst = InlineStyle { muted: true, ..base_st };
                            let quote_v = view()
                                .w_full()
                                .rounded(px(6.0))
                                .bg(P::subtle())
                                .overflow_hidden()
                                .flex_row()
                                .items_stretch()
                                .child(view().w(px(2.5)).flex_shrink_0().bg(P::quote_accent_bar()))
                                .child(view().flex_1().min_w(px(0.0)).px(px(9.0)).py(px(5.0)).child(render_pinned_inline_para(inlines, qst, &ctx, 2.0)));
                            col = col.child(quote_v);
                            rendered_blocks += 1;
                        }
                    }
                    MarkdownBlock::List { ordered_start, items } => {
                        let mut lc = ui_col(3.0).w_full();
                        for (i, item) in items.iter().take(2).enumerate() {
                            if let Some(MarkdownBlock::Paragraph(inlines)) = item.blocks.first() {
                                let marker = if let Some(chk) = item.checked {
                                    if chk { "\u{2611}" } else { "\u{2610}" }.to_string()
                                } else {
                                    ordered_start.map_or_else(|| "\u{2022}".to_string(), |st| format!("{}.", st + i as u64))
                                };
                                let lst = InlineStyle { muted: item.checked == Some(true), ..base_st };
                                lc = lc.child(
                                    view().w_full().flex_row().items_start().gap(px(5.0))
                                        .child(text(marker).text_size(px(body_size)).line_height(px(body_lh)).text_color(P::ink3()))
                                        .child(view().flex_1().min_w(px(0.0)).child(render_pinned_inline_para(inlines, lst, &ctx, 2.0))),
                                );
                            }
                        }
                        col = col.child(lc);
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::Callout { kind, title, blocks: inner } => {
                        let lbl = title.clone().unwrap_or_else(|| store.tr(kind.i18n_label_key()));
                        let mut c_col = ui_col(2.0).flex_1().min_w(px(0.0))
                            .child(ui_txt(lbl, (body_size - 0.5).max(11.0), FontWeight::SEMIBOLD, P::accent()));
                        if let Some(MarkdownBlock::Paragraph(inlines)) = inner.first() {
                            c_col = c_col.child(render_pinned_inline_para(inlines, InlineStyle { muted: true, ..base_st }, &ctx, 2.0));
                        }
                        col = col.child(
                            view().w_full().rounded(px(6.0)).bg(P::subtle()).border_1().border_color(P::line())
                                .overflow_hidden().flex_row().items_stretch()
                                .child(view().w(px(2.5)).flex_shrink_0().bg(P::accent()))
                                .child(view().flex_1().min_w(px(0.0)).px(px(9.0)).py(px(6.0)).child(c_col)),
                        );
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::MathBlock(tex) => {
                        let tv = text_view()
                            .document(Some(Document::new(vec![Block::Math { tex: tex.clone() }])))
                            .styles(oarchat_math_block_text_view_styles(body_size))
                            .selectable(false);
                        col = col.child(
                            view().w_full().px(px(10.0)).py(px(6.0)).rounded(px(6.0))
                                .bg(P::subtle()).border_1().border_color(P::line())
                                .overflow_hidden()
                                .pointer_events(nsh_core::PointerEvents::None)
                                .child(tv),
                        );
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::Details { summary, .. } => {
                        let lbl = if summary.trim().is_empty() { store.tr("detailsDefaultSummary") } else { summary.clone() };
                        col = col.child(
                            ui_row(5.0).w_full().px(px(8.0)).py(px(5.0)).rounded(px(6.0))
                                .bg(P::subtle()).border_1().border_color(P::line())
                                .child(tide_icon(I::ChevronRight, 12.0, P::ink3()))
                                .child(ui_txt(lbl, (body_size - 0.5).max(11.0), FontWeight::MEDIUM, P::ink2()).truncate()),
                        );
                        rendered_blocks += 1;
                    }
                    MarkdownBlock::Table(td) => {
                        let summary = td.headers.iter().take(3)
                            .map(|h| h.iter().filter_map(|n| match n { InlineNode::Text(t) | InlineNode::Code(t) => Some(t.as_str()), _ => None }).collect::<String>())
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" \u{00B7} ");
                        if !summary.is_empty() {
                            col = col.child(
                                ui_row(5.0).w_full().px(px(8.0)).py(px(5.0)).rounded(px(6.0))
                                    .bg(P::subtle()).border_1().border_color(P::line())
                                    .child(tide_icon(I::FileSpreadsheet, 12.0, P::ink3()))
                                    .child(text(summary).text_size(px((body_size - 0.5).max(11.0))).text_color(P::ink2()).truncate()),
                            );
                            rendered_blocks += 1;
                        }
                    }
                    MarkdownBlock::ThematicBreak => {}
                }
            }
            col
        }))
    };
}
