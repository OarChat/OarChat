//! 1:1 Quiet Precision v5.0 (Tide Slate) Mentions views for Desktop & Mobile.
//! Mirrors Flutter `_MentionsPane` (desktop island pane + mobile tab cards),
//! `OarChatPageHeader`, `OarChatFilterChip`, `OarChatTriageListSkeleton`,
//! `_EmptyPageState`, `_PaneItemHeader`, and `_TriageMessageCopyRegion`.

use crate::attachments as att;
use crate::live_api;
use crate::live_api_ext;
use crate::message_stream::{
    format_edited_tooltip, render_compact_edited_tag, render_pinned_markdown_preview,
    render_sender_title_badge, schedule_markdown_parse,
};
use crate::pinned_view::{render_att_thumb, resolve_pinned_sender_title};
use crate::state::{
    ActiveOverlay as Ov, ChatMessageItem, ClientStore, RailView as RV, reactive_user_avatar,
};
use crate::{with_icon_btn_feedback_store, with_row_press_feedback, with_row_press_feedback_touch};
use chrono::{DateTime, Local, Utc};
use nsh_core::element::ElementRef;
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_markdown::{InlineNode, MarkdownBlock, ParsedMessageContent};
use oarchat_theme::{TideMotion as M, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, K_MOBILE_TOP_BAR_HEIGHT,
    K_VERTICAL_FEED_FADE_PT, OarChatButtonVariant as BVar, OarChatScrollExt, PopoverAnimGuard,
    SheetHeader, SheetRow, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    bottom_scrollbar_inset, oarchat_bottom_sheet_overlay, oarchat_button, oarchat_confirm_dialog,
    oarchat_context_menu_card, oarchat_tooltip, skeleton_pulse, tide_icon, ui_col, ui_divider,
    ui_pressable, ui_row, ui_txt, vertical_feed_fade,
};
use std::collections::HashSet;
use std::sync::Arc;
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::SEMIBOLD, c)
}

fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s)
        .text_size(px(sz))
        .line_height(px(T::default_line_height(sz)))
        .text_color(c)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

pub(crate) fn copy_clip(store: ClientStore, val: String) {
    store.copy_text_with_toast(val, store.tr("toastCopiedClipboard"));
}

fn write_inlines_plain(nodes: &[InlineNode], out: &mut String) {
    for node in nodes {
        match node {
            InlineNode::Text(s) | InlineNode::Code(s) | InlineNode::Math(s) => out.push_str(s),
            InlineNode::Strong(children)
            | InlineNode::Emphasis(children)
            | InlineNode::Strikethrough(children)
            | InlineNode::Spoiler(children) => write_inlines_plain(children, out),
            InlineNode::Link { url, label } => {
                let start = out.len();
                write_inlines_plain(label, out);
                if out.len() == start {
                    out.push_str(url);
                }
            }
            InlineNode::SoftBreak | InlineNode::HardBreak => out.push('\n'),
        }
    }
}

fn write_blocks_plain(blocks: &[MarkdownBlock], out: &mut String) {
    for block in blocks {
        match block {
            MarkdownBlock::Paragraph(inlines) | MarkdownBlock::Heading { inlines, .. } => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                write_inlines_plain(inlines, out);
            }
            MarkdownBlock::CodeCard { code, .. } => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(code.trim());
            }
            MarkdownBlock::BlockQuote(children)
            | MarkdownBlock::Callout {
                blocks: children, ..
            } => {
                write_blocks_plain(children, out);
            }
            MarkdownBlock::Details {
                summary, blocks, ..
            } => {
                if !summary.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str(summary);
                }
                write_blocks_plain(blocks, out);
            }
            MarkdownBlock::MathBlock(src) => {
                if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
                out.push_str(src.trim());
            }
            MarkdownBlock::List { items, .. } => {
                for item in items {
                    write_blocks_plain(&item.blocks, out);
                }
            }
            MarkdownBlock::Table(table) => {
                if !table.headers.is_empty() {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    for (idx, h) in table.headers.iter().enumerate() {
                        if idx > 0 {
                            out.push(' ');
                        }
                        write_inlines_plain(h, out);
                    }
                }
                for row in &table.rows {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    for (idx, cell) in row.iter().enumerate() {
                        if idx > 0 {
                            out.push(' ');
                        }
                        write_inlines_plain(cell, out);
                    }
                }
            }
            MarkdownBlock::ThematicBreak => {}
        }
    }
}

fn normalize_preview_ws(raw: &str) -> String {
    let mut normalized = String::with_capacity(raw.len());
    let mut prev_space = false;
    for ch in raw.trim().chars() {
        if ch.is_whitespace() {
            if !prev_space {
                normalized.push(' ');
                prev_space = true;
            }
        } else {
            normalized.push(ch);
            prev_space = false;
        }
    }
    normalized
}

/// Fast single-pass `O(n)` Markdown stripper for uncached triage previews on the
/// Engine thread (avoids running `pulldown-cmark` synchronously during list rendering).
pub(crate) fn strip_markdown_fast(raw: &str) -> String {
    // Bound triage preview scan length (L34) and track link-delimiter search positions
    // so pathological `[...` / `[a](b...` inputs remain strictly O(n).
    const MAX_PREVIEW_SCAN_BYTES: usize = 4096;
    let slice = if raw.len() > MAX_PREVIEW_SCAN_BYTES {
        let mut end = MAX_PREVIEW_SCAN_BYTES;
        while end > 0 && !raw.is_char_boundary(end) {
            end -= 1;
        }
        &raw[..end]
    } else {
        raw
    };
    let mut out = String::with_capacity(slice.len().min(512));
    let mut in_fence = false;
    for line in slice.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            continue;
        }
        let mut s = if in_fence { line } else { trimmed };
        if !in_fence {
            // Strip blockquote prefixes (`> `)
            while let Some(rest) = s.strip_prefix('>') {
                s = rest.trim_start();
            }
            // Strip ATX heading prefixes (`# `..`###### `)
            let hashes = s.bytes().take_while(|&b| b == b'#').count();
            if (1..=6).contains(&hashes) && s.as_bytes().get(hashes) == Some(&b' ') {
                s = s[hashes + 1..].trim_start();
            }
            // Strip unordered bullet prefixes (`- `, `* `, `+ `)
            if let Some(rest) = s
                .strip_prefix("- ")
                .or_else(|| s.strip_prefix("* "))
                .or_else(|| s.strip_prefix("+ "))
            {
                s = rest.trim_start();
            }
        }
        if s.trim().is_empty() {
            continue;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        if in_fence {
            out.push_str(s.trim());
            continue;
        }
        // Strip inline markdown tokens: `[label](url)`, `` `code` ``, `**`, `__`, `~~`, `*`
        let bytes = s.as_bytes();
        let mut i = 0;
        let mut next_link_mid: Option<usize> = s.find("](");
        let mut next_close_paren: Option<usize> = s.find(')');
        while i < bytes.len() {
            if bytes[i] == b'[' {
                // Advance cached `](` cursor monotonically past `i` so each byte is scanned at most once.
                if next_link_mid.is_some_and(|p| p <= i) {
                    next_link_mid = s[i + 1..].find("](").map(|rel| i + 1 + rel);
                }
                if let Some(label_end) = next_link_mid {
                    let url_start = label_end + 2;
                    if next_close_paren.is_some_and(|p| p < url_start) {
                        next_close_paren = s[url_start..].find(')').map(|rel| url_start + rel);
                    }
                    if let Some(close_p) = next_close_paren {
                        let label = &s[i + 1..label_end];
                        if label.trim().is_empty() {
                            out.push_str(&s[url_start..close_p]);
                        } else {
                            out.push_str(label);
                        }
                        i = close_p + 1;
                        continue;
                    }
                }
            }
            if bytes[i] == b'`' {
                i += 1;
                continue;
            }
            if (bytes[i] == b'*' || bytes[i] == b'_' || bytes[i] == b'~')
                && bytes.get(i + 1) == Some(&bytes[i])
            {
                i += 2;
                continue;
            }
            if bytes[i] == b'*' && (i == 0 || bytes[i - 1] != b'\\') {
                i += 1;
                continue;
            }
            if bytes[i] == b'\\' && i + 1 < bytes.len() {
                i += 1;
            }
            let ch = s[i..].chars().next().unwrap_or(' ');
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    normalize_preview_ws(&out)
}

/// Converts raw message Markdown into clean readable plain text matching Flutter's
/// `plainTextFromMarkdown` (stripping `**`, `` ` ``, `[label](url)`, `#`, `>`, etc.).
pub fn plain_text_from_markdown(raw: &str) -> String {
    if raw.trim().is_empty() {
        return String::new();
    }
    let parsed = oarchat_markdown::parse_message(raw);
    plain_text_from_parsed(&parsed)
}

fn plain_text_from_parsed(parsed: &ParsedMessageContent) -> String {
    let mut buf = String::new();
    write_blocks_plain(&parsed.blocks, &mut buf);
    normalize_preview_ws(&buf)
}

fn clamp_preview_chars(s: &str, max_chars: usize) -> String {
    let mut chars = s.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{}\u{2026}", head.trim_end())
    } else {
        head
    }
}

/// Returns the plain-text preview for a mention/triage message, matching Flutter's
/// `_triageMessagePreview` (falls back to `attachmentOnly` when text is empty).
pub fn triage_message_preview(store: ClientStore, msg: &ChatMessageItem) -> String {
    let plain = if msg.body.trim().is_empty() {
        String::new()
    } else {
        let mdk = ClientStore::markdown_cache_key(msg.id, &msg.body);
        store.parsed_markdown_cache.get_untracked(&mdk).map_or_else(
            || strip_markdown_fast(&msg.body),
            |entry| plain_text_from_parsed(&entry.content),
        )
    };
    if !plain.is_empty() {
        return clamp_preview_chars(&plain, 160);
    }
    if !msg.attachments.is_empty() {
        return store.tr("attachmentOnly");
    }
    String::new()
}

/// Exact Flutter `formatRelativeDay`:
/// - `0` => `today`
/// - `1` => `yesterday`
/// - `2` => `dayBeforeYesterday`
/// - `3..7` => `daysAgo(diff)`
/// - otherwise => `earlier(format_local_short_datetime)`
pub fn format_relative_day(store: ClientStore, dt: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let local_now = now.with_timezone(&Local).date_naive();
    let local_day = dt.with_timezone(&Local).date_naive();
    let diff = (local_now - local_day).num_days();
    match diff {
        0 => store.tr("today"),
        1 => store.tr("yesterday"),
        2 => store.tr("dayBeforeYesterday"),
        3..=6 => store.tr_args("daysAgo", &[("count", &diff.to_string())]),
        _ => {
            let formatted = format_local_short_datetime(store.locale.get_untracked(), dt);
            store.tr_args("earlier", &[("time", &formatted)])
        }
    }
}

/// Exact Flutter `_formatTriageChannelLabel`:
/// - Direct message channels render peer display name (never `#dm-...`), falling back to `directMessages`.
/// - Public/private channels render `#name`.
pub fn format_triage_channel_label(
    store: ClientStore,
    channel_id: Uuid,
    raw_name: Option<&str>,
) -> String {
    let ch = store
        .channels
        .with_untracked(|chs| chs.iter().find(|c| c.id == channel_id).cloned());
    let trimmed = raw_name.map(str::trim).unwrap_or("");
    if let Some(ref c) = ch {
        if c.kind == "dm" {
            let name = c.name.trim();
            if !name.is_empty() && !name.starts_with("dm-") {
                return name.to_string();
            }
            if !trimmed.is_empty() && !trimmed.starts_with("dm-") {
                return trimmed.to_string();
            }
            return store.tr("directMessages");
        }
        let name = if !c.name.trim().is_empty() {
            c.name.trim()
        } else {
            trimmed
        };
        if !name.is_empty() {
            return if name.starts_with('#') {
                name.to_string()
            } else {
                format!("#{name}")
            };
        }
    }
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.starts_with("dm-") {
        return store.tr("directMessages");
    }
    if trimmed.starts_with('#') {
        trimmed.to_string()
    } else {
        format!("#{trimmed}")
    }
}

pub(crate) fn resolve_sender_display(
    store: ClientStore,
    msg: &ChatMessageItem,
) -> (String, Option<String>) {
    let mem = msg
        .sender_id
        .and_then(|uid| {
            store
                .member_index_memo
                .with_untracked(|idx| idx.by_id(uid).cloned())
        })
        .or_else(|| {
            (!msg.sender_name.trim().is_empty()).then(|| {
                store
                    .member_index_memo
                    .with_untracked(|idx| idx.by_name(msg.sender_name.trim()).cloned())
            })?
        });
    let name = if let Some(ref m) = mem
        && !m.display_name.trim().is_empty()
        && !msg.is_webhook
    {
        m.display_name.clone()
    } else if !msg.sender_name.trim().is_empty() {
        msg.sender_name.trim().to_string()
    } else {
        store.tr("member")
    };
    let av = if msg.is_webhook {
        msg.sender_avatar_url.clone()
    } else {
        store.resolve_user_avatar_ref_untracked(
            msg.sender_id,
            &name,
            msg.sender_avatar_url.as_deref(),
        )
    };
    (name, av)
}

pub(crate) fn render_sender_avatar(
    store: ClientStore,
    msg: &ChatMessageItem,
    sender_name: &str,
    avatar_url: Option<&str>,
    size: f32,
) -> View {
    if msg.is_webhook {
        return center_v(
            view()
                .flex_shrink_0()
                .w(px(size))
                .h(px(size))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(I::Bot, (size * 0.5).max(14.0), P::ink2()));
    }
    let uid = msg.sender_id.or_else(|| {
        store
            .member_index_memo
            .with_untracked(|idx| idx.by_name(sender_name).map(|m| m.id))
    });
    view().flex_shrink_0().child(reactive_user_avatar(
        store,
        uid,
        sender_name,
        avatar_url,
        size,
        false,
        uid,
    ))
}

fn open_mention_item(store: ClientStore, channel_id: Uuid, message_id: Uuid) {
    store.trigger_haptic(nsh_core::Haptic::Selection);
    store.overlay.set(None);
    store.jump_to_message(channel_id, message_id);
}

fn open_mention_thread(store: ClientStore, channel_id: Uuid, root_id: Uuid, message_id: Uuid) {
    store.trigger_haptic(nsh_core::Haptic::Selection);
    // Delegate through `jump_to_message(channel_id, root_id)` so historical thread roots not
    // yet resident in RAM are fetched via jump context before opening the thread drawer.
    store.jump_to_message(channel_id, root_id);
    batch(|| {
        store.open_thread(root_id);
        store.thread_scroll_to_message_request.set(Some(message_id));
        store.trigger_message_highlight(message_id);
    });
}

/// Exact Flutter `OarChatFilterChip` visual styling (`accent_soft` / `accent_border` / `accent`
/// when active; neutral `surface` / `line` / `ink2` when inactive; `>= 44pt` touch hit-box).
pub(crate) fn filter_chip(
    id: &str,
    label: String,
    count: Option<usize>,
    active: bool,
    touch: bool,
    on_tap: impl Fn() + 'static,
) -> View {
    let font_sz = if touch { 13.0 } else { 12.0 };
    let mut inner = view()
        .min_h(px(30.0))
        .px(px(if touch { 13.0 } else { 11.0 }))
        .py(px(5.0))
        .rounded(px(R::FULL))
        .bg(if active {
            P::accent_soft()
        } else {
            P::surface()
        })
        .border_1()
        .border_color(if active {
            P::accent_border()
        } else {
            P::line()
        })
        .hover(move |s| {
            s.bg(if active {
                P::accent_soft()
            } else {
                P::subtle()
            })
            .border_color(if active {
                P::accent_border()
            } else {
                P::line_strong()
            })
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(
            ui_txt(
                label,
                font_sz,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if active { P::accent() } else { P::ink2() },
            )
            .line_height(px(font_sz * 1.2))
            .truncate(),
        );
    if let Some(n) = count
        && n > 0
    {
        let c_sz = if touch { 12.0 } else { 11.0 };
        inner = inner.child(
            ui_txt(
                n.to_string(),
                c_sz,
                FontWeight::SEMIBOLD,
                if active { P::accent() } else { P::ink3() },
            )
            .line_height(px(c_sz * 1.2))
            .tabular_nums(),
        );
    }
    center_v(
        ui_pressable(id, on_tap)
            .flex_shrink_0()
            .min_h(px(if touch { 44.0 } else { 30.0 }))
            .rounded(px(R::FULL)),
    )
    .child(inner)
}

/// Exact Flutter `_EmptyPageState` for Mentions (`TideIcons.at`, `noMentions`, `mentionsHint`).
fn empty_mentions_state(store: ClientStore, test_id: &str) -> View {
    center_v(
        view()
            .test_id(test_id)
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(48.0)),
    )
    .child(
        ui_col(0.0)
            .max_w(px(280.0))
            .items_center()
            .child(
                center_v(
                    view()
                        .w(px(50.0))
                        .h(px(50.0))
                        .rounded(px(14.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tide_icon(I::At, 22.0, P::ink3())),
            )
            .child(
                view()
                    .pt(px(12.0))
                    .child(tsb(store.tr("noMentions"), 15.0, P::ink()).line_height(px(21.0))),
            )
            .child(
                view()
                    .pt(px(4.0))
                    .child(tc(store.tr("mentionsHint"), 13.0, P::ink3()).line_height(px(19.0))),
            ),
    )
}

fn empty_mentions_filtered_state(
    store: ClientStore,
    test_id: &str,
    on_show_all: impl Fn() + 'static,
) -> View {
    let vp = store.viewport.get_untracked();
    let btn = oarchat_button(
        "mentions-show-all-btn",
        store.t("mentionsShowAllAction"),
        BVar::Secondary,
        vp,
        on_show_all,
    );
    center_v(
        view()
            .test_id(test_id)
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(48.0)),
    )
    .child(
        ui_col(0.0)
            .max_w(px(280.0))
            .items_center()
            .child(
                center_v(
                    view()
                        .w(px(50.0))
                        .h(px(50.0))
                        .rounded(px(14.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tide_icon(I::CheckCircle, 22.0, P::ink3())),
            )
            .child(view().pt(px(12.0)).child(
                tsb(store.tr("mentionsEmptyUnreadTitle"), 15.0, P::ink()).line_height(px(21.0)),
            ))
            .child(view().pt(px(4.0)).child(
                tc(store.tr("mentionsEmptyUnreadHint"), 13.0, P::ink3()).line_height(px(19.0)),
            ))
            .child(view().pt(px(14.0)).child(btn)),
    )
}

/// Centered confirmation dialog for marking all unread mentions read.
pub(crate) fn overlay_confirm_mark_all_mentions_read(
    store: ClientStore,
    vp: ViewportProfile,
) -> View {
    let close = move || store.overlay.set(None);
    oarchat_confirm_dialog(
        "confirm-mark-all-mentions-read",
        &store.tr("mentionsMarkAllReadConfirmTitle"),
        &store.tr("mentionsMarkAllReadConfirmBody"),
        store.t("cancel"),
        store.t("threadsMarkAllRead"),
        true,
        vp,
        close,
        move || {
            store.overlay.set(None);
            live_api_ext::mark_all_mentions_read(store);
        },
    )
}

/// Exact Flutter `OarChatTriageListSkeleton` (`cardStyle: false` on desktop, `cardStyle: true` on mobile).
pub(crate) fn triage_loading_skeleton_with_id(card_style: bool, test_id: &str) -> View {
    let mut col = ui_col(if card_style { 10.0 } else { 0.0 })
        .test_id(test_id)
        .w_full()
        .px(px(16.0))
        .pt(px(if card_style { 4.0 } else { 8.0 }))
        .pb(px(16.0));
    let av_sz = if card_style { 32.0 } else { 28.0 };
    for idx in 0..5usize {
        if !card_style && idx > 0 {
            col = col.child(ui_divider());
        }
        let name_w = if idx % 2 == 0 { 74.0 } else { 92.0 };
        let ch_w = if idx % 2 == 0 { 58.0 } else { 48.0 };
        let row_body = view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(av_sz))
                    .h(px(av_sz))
                    .rounded(px(R::FULL))
                    .bg(P::well()),
            )
            .child(
                ui_col(7.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(
                                ui_row(8.0)
                                    .child(
                                        view()
                                            .w(px(name_w))
                                            .h(px(11.5))
                                            .rounded(px(4.0))
                                            .bg(P::well()),
                                    )
                                    .child(
                                        view()
                                            .w(px(ch_w))
                                            .h(px(10.5))
                                            .rounded(px(4.0))
                                            .bg(P::subtle()),
                                    ),
                            )
                            .child(
                                view()
                                    .w(px(34.0))
                                    .h(px(10.0))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            ),
                    )
                    .child(
                        view()
                            .w(relative(if idx % 2 == 0 { 0.88 } else { 0.72 }))
                            .h(px(11.0))
                            .rounded(px(4.0))
                            .bg(P::subtle()),
                    ),
            );
        if card_style {
            col = col.child(
                view()
                    .w_full()
                    .p(px(13.0))
                    .rounded(px(R::LG))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .child(row_body),
            );
        } else {
            col = col.child(view().w_full().py(px(12.0)).child(row_body));
        }
    }
    skeleton_pulse(col, false)
}

struct VisibleMentionsSnapshot {
    visible: Vec<ChatMessageItem>,
    total: usize,
    unread: usize,
    channels: Vec<(Uuid, String, usize)>,
}

fn collect_visible_mentions(
    store: ClientStore,
    ch_filter: Option<Uuid>,
) -> VisibleMentionsSnapshot {
    let unread_only = store.mentions_unread_only.get();
    let _meta_watch = store.mentions_meta.get();
    let chs = store.channels.get();
    let allowed_ch: HashSet<Uuid> = chs.iter().map(|c| c.id).collect();
    let filter_by_ws_channels = !allowed_ch.is_empty() || store.live_mode.get_untracked();
    let all: Vec<ChatMessageItem> = store
        .mentions_list
        .get()
        .into_iter()
        .filter(|m| {
            !store.is_channel_purged_untracked(m.channel_id)
                && (!filter_by_ws_channels || allowed_ch.contains(&m.channel_id))
        })
        .collect();
    let total_count = all.len();
    let mut unread_count = 0usize;
    let mut visible = Vec::with_capacity(all.len());
    let mut ch_counts: Vec<(Uuid, String, usize)> = Vec::new();
    let mut seen_ch: HashSet<Uuid> = HashSet::new();

    let ch_ranks = store.channel_sort_ranks();
    for msg in &all {
        if seen_ch.insert(msg.channel_id) {
            let meta = store.mention_meta_for(msg.id);
            let lbl = format_triage_channel_label(
                store,
                msg.channel_id,
                meta.as_ref().map(|m| m.channel_name.as_str()),
            );
            let cnt = all
                .iter()
                .filter(|x| x.channel_id == msg.channel_id)
                .count();
            ch_counts.push((msg.channel_id, lbl, cnt));
        }
    }
    ch_counts.sort_by(|(id_a, lbl_a, _), (id_b, lbl_b, _)| {
        let ra = ch_ranks
            .get(id_a)
            .copied()
            .unwrap_or((u8::from(!lbl_a.starts_with('#')), usize::MAX));
        let rb = ch_ranks
            .get(id_b)
            .copied()
            .unwrap_or((u8::from(!lbl_b.starts_with('#')), usize::MAX));
        ra.cmp(&rb).then_with(|| {
            lbl_a
                .trim_start_matches('#')
                .to_lowercase()
                .cmp(&lbl_b.trim_start_matches('#').to_lowercase())
        })
    });

    for msg in all {
        let is_unread = store.mention_is_unread(&msg);
        if is_unread {
            unread_count += 1;
        }
        let ch_ok = ch_filter.is_none_or(|cid| msg.channel_id == cid);
        if ch_ok && (!unread_only || is_unread) {
            visible.push(msg);
        }
    }
    VisibleMentionsSnapshot {
        visible,
        total: total_count,
        unread: unread_count,
        channels: ch_counts,
    }
}

pub(crate) fn render_triage_attachment_chip(
    store: ClientStore,
    msg: &ChatMessageItem,
    test_id_prefix: &str,
) -> Option<View> {
    let first = msg.attachments.first()?;
    let thumb = render_att_thumb(store, first, 20.0, 4.0);
    let name = if first.name.trim().is_empty() {
        store.tr("attachmentOnly")
    } else {
        first.name.clone()
    };
    let size_s = att::format_file_size(first.size_bytes);
    let lbl = if first.size_bytes > 0 {
        format!("{name} \u{00B7} {size_s}")
    } else {
        name
    };
    let mut chip = ui_row(6.0)
        .test_id(&format!("{test_id_prefix}-{}", msg.id))
        .max_w(px(280.0))
        .h(px(28.0))
        .pl(px(5.0))
        .pr(px(9.0))
        .rounded(px(7.0))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(P::line())
        .child(thumb)
        .child(
            tc(lbl, 12.0, P::ink2())
                .line_height(px(16.0))
                .min_w(px(0.0))
                .truncate(),
        );
    if msg.attachments.len() > 1 {
        let extra = format!("+{}", msg.attachments.len() - 1);
        chip = chip.child(tsb(extra, 11.0, P::ink3()).flex_shrink_0().tabular_nums());
    }
    Some(chip)
}

fn render_mention_attachment_chip(store: ClientStore, msg: &ChatMessageItem) -> Option<View> {
    render_triage_attachment_chip(store, msg, "mention-att-chip")
}

fn render_mention_body(
    store: ClientStore,
    msg: &ChatMessageItem,
    body_sz: f32,
    body_lh: f32,
) -> Option<View> {
    if !msg.body.trim().is_empty() {
        let key = ClientStore::markdown_content_key(&msg.body);
        if store.parsed_markdown_cache.get_untracked(&key).is_none() {
            schedule_markdown_parse(store, vec![(key, msg.body.clone())]);
        }
        return Some(render_pinned_markdown_preview(
            store,
            msg.id,
            msg.body.clone(),
            body_sz,
            body_lh,
        ));
    }
    if !msg.attachments.is_empty() {
        return Some(
            view()
                .w_full()
                .child(tc(store.tr("attachmentOnly"), body_sz, P::ink2()).line_height(px(body_lh))),
        );
    }
    None
}

fn render_mention_meta_row(store: ClientStore, msg: &ChatMessageItem) -> Option<View> {
    let att_chip = render_mention_attachment_chip(store, msg);
    let reply_chip = (msg.reply_count > 0).then(|| {
        let cid = msg.channel_id;
        let root_id = msg.parent_id.unwrap_or(msg.id);
        let lbl = store.tr_plural("replyCount", msg.reply_count as i64, &[]);
        let mid = msg.id;
        ui_pressable(&format!("mention-replies-{}", msg.id), move || {
            open_mention_thread(store, cid, root_id, mid);
        })
        .h(px(26.0))
        .px(px(7.0))
        .rounded(px(6.0))
        .bg(P::transparent())
        .hover(|s| s.bg(P::accent_soft()))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tide_icon(I::Chat, 13.0, P::accent()))
        .child(
            tm(lbl, 12.0, P::accent())
                .line_height(px(16.0))
                .tabular_nums(),
        )
    });
    if att_chip.is_none() && reply_chip.is_none() {
        return None;
    }
    Some(
        view()
            .w_full()
            .pt(px(3.0))
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(8.0))
            .child(att_chip)
            .child(reply_chip),
    )
}

fn render_time_group_header(label: String, desktop: bool) -> View {
    if desktop {
        ui_row(8.0)
            .w_full()
            .px(px(4.0))
            .pt(px(6.0))
            .pb(px(2.0))
            .child(
                tsb(label, 12.0, P::ink3())
                    .line_height(px(16.0))
                    .flex_shrink_0(),
            )
            .child(view().flex_1().h(px(1.0)).bg(P::line()))
    } else {
        view()
            .w_full()
            .px(px(4.0))
            .pt(px(6.0))
            .pb(px(2.0))
            .child(tsb(label, 12.0, P::ink3()).line_height(px(16.0)))
    }
}

fn desktop_mention_context_menu(
    store: ClientStore,
    anchor: &ElementRef,
    msg: ChatMessageItem,
    is_unread: bool,
    skip_enter: bool,
    close: impl Fn() + Copy + 'static,
) -> Overlay {
    let (mid, cid) = (msg.id, msg.channel_id);
    let root_id = msg.parent_id.unwrap_or(mid);
    let copy_val = msg.body.clone();
    let free_val = msg.body;
    let mut g1 = vec![
        ContextMenuRow::action(
            format!("mention-ctx-copy-{mid}"),
            I::Copy,
            store.tr("copyText"),
            move || {
                close();
                copy_clip(store, copy_val.clone());
            },
        )
        .with_shortcut("\u{2318}C"),
        ContextMenuRow::action(
            format!("mention-ctx-free-copy-{mid}"),
            I::TextSelect,
            store.tr("nshCtxFreeCopy"),
            move || {
                close();
                store.overlay.set(Some(Ov::FreeCopyDialog {
                    body: free_val.clone(),
                    into_thread: false,
                }));
            },
        ),
    ];
    if is_unread {
        g1.push(ContextMenuRow::action(
            format!("mention-ctx-mark-read-{mid}"),
            I::Check,
            store.tr("markAsRead"),
            move || {
                close();
                live_api_ext::mark_single_mention_read(store, cid, mid);
            },
        ));
    }
    let g2 = vec![
        ContextMenuRow::action(
            format!("mention-ctx-reply-{mid}"),
            I::Chat,
            store.tr("replyInThread"),
            move || {
                close();
                open_mention_thread(store, cid, root_id, mid);
            },
        )
        .with_shortcut("T"),
        ContextMenuRow::action(
            format!("mention-ctx-jump-{mid}"),
            I::ArrowUpRight,
            store.tr("jumpToMessage"),
            move || {
                close();
                open_mention_item(store, cid, mid);
            },
        ),
    ];
    let spec = ContextMenuSpec::new(format!("mention-ctx-menu-{mid}"), 224.0)
        .group(ContextMenuGroup::unnamed(g1))
        .group(ContextMenuGroup::unnamed(g2));
    let menu = oarchat_context_menu_card(
        spec,
        store.viewport.get_untracked().reduce_motion,
        skip_enter,
    );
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
        .child(menu)
}

fn render_desktop_mention_row(
    store: ClientStore,
    msg: ChatMessageItem,
    open_ctx: Signal<Option<Uuid>>,
    ctx_anim: PopoverAnimGuard<Uuid>,
    now: DateTime<Utc>,
    hover_gate: crate::message_stream::StreamHoverGate,
) -> View {
    let hovered: Signal<bool> = signal(false);
    let (mid, cid) = (msg.id, msg.channel_id);
    let root_id = msg.parent_id.unwrap_or(mid);
    let meta = store.mention_meta_for(mid);
    let is_unread = store.mention_is_unread(&msg);
    let ch_label =
        format_triage_channel_label(store, cid, meta.as_ref().map(|m| m.channel_name.as_str()));
    let (sender, av_url) = resolve_sender_display(store, &msg);
    let sender_title = resolve_pinned_sender_title(store, &msg);
    let time_s = format_relative_day(store, msg.created_at, now);
    let text_scale = store.viewport.get_untracked().text_scale;
    let body_sz = T::scaled(14.5, text_scale);
    let body_lh = T::scaled_line_height(22.0, text_scale);

    let mut ctx_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden();
    if is_unread {
        ctx_left = ctx_left.child(
            view()
                .test_id(&format!("mention-unread-dot-{mid}"))
                .flex_shrink_0()
                .w(px(7.0))
                .h(px(7.0))
                .rounded(px(R::FULL))
                .bg(P::brand_surface()),
        );
    }
    if !ch_label.is_empty() {
        ctx_left = ctx_left.child(
            center_v(
                view()
                    .flex_shrink_0()
                    .h(px(20.0))
                    .px(px(7.0))
                    .rounded(px(5.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(
                tsb(ch_label, 11.0, P::ink2())
                    .line_height(px(15.0))
                    .truncate(),
            ),
        );
    }
    ctx_left = ctx_left.child(
        tc(store.tr("mobileMentionedYou"), 11.0, P::ink3())
            .line_height(px(15.0))
            .flex_shrink_0(),
    );
    if msg.parent_id.is_some() {
        ctx_left = ctx_left.child(
            center_v(
                view()
                    .flex_shrink_0()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(4.0))
                    .bg(P::accent_soft()),
            )
            .child(tm(store.tr("mentionsThreadReplyTag"), 11.0, P::accent()).line_height(px(14.0))),
        );
    }

    let time_el = tc(time_s, 12.0, P::ink3())
        .line_height(px(16.0))
        .tabular_nums()
        .flex_shrink_0();
    let ctx_right: View = if msg.edited {
        let is_touch = store.viewport.get_untracked().is_touch;
        ui_row(6.0)
            .flex_shrink_0()
            .child(render_compact_edited_tag(
                store,
                &format!("mention-edited-{mid}"),
                msg.edited_at,
                text_scale,
                is_touch,
            ))
            .child(time_el)
    } else {
        view().flex_shrink_0().child(time_el)
    };
    let ctx_row = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(ctx_left)
        .child(ctx_right);

    let av = render_sender_avatar(store, &msg, &sender, av_url.as_deref(), 36.0);
    let mut sender_line = ui_row(6.0).w_full().overflow_hidden().child(
        tsb(sender, T::scaled(14.0, text_scale), P::ink())
            .line_height(px(T::scaled_line_height(20.0, text_scale)))
            .min_w(px(0.0))
            .truncate(),
    );
    if let Some(ref st) = sender_title {
        sender_line =
            sender_line.child(render_sender_title_badge(msg.sender_id, Some(st.as_str())));
    }

    let mut content_col = ui_col(4.0).flex_1().min_w(px(0.0)).child(sender_line);
    if let Some(body_v) = render_mention_body(store, &msg, body_sz, body_lh) {
        content_col = content_col.child(body_v);
    }
    if let Some(meta_v) = render_mention_meta_row(store, &msg) {
        content_col = content_col.child(meta_v);
    }

    let main_row = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(11.0))
        .child(av)
        .child(content_col);

    let more_ref = element_ref();
    let more_anch = more_ref;
    let msg_ctx = msg.clone();
    let ctx_pop = when(
        move || open_ctx.get() == Some(mid),
        move || {
            desktop_mention_context_menu(
                store,
                &more_anch,
                msg_ctx.clone(),
                is_unread,
                ctx_anim.skip_enter(mid),
                move || {
                    if open_ctx.get_untracked() == Some(mid) {
                        open_ctx.set(None);
                    }
                },
            )
        },
    );

    let pill_btn = |id: &str, ic: I, lbl: Option<String>, tip: String, cb: Box<dyn Fn()>| {
        let mut b = ui_pressable(id, cb)
            .h(px(26.0))
            .rounded(px(6.0))
            .bg(P::transparent())
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.0))
            .tooltip(oarchat_tooltip(move || SharedString::from(tip.clone())));
        if let Some(l) = lbl {
            b = b
                .px(px(7.0))
                .child(tide_icon(ic, 13.0, P::ink2()))
                .child(tm(l, 12.0, P::ink2()).line_height(px(16.0)));
        } else {
            b = b.w(px(26.0)).child(tide_icon(ic, 14.0, P::ink2()));
        }
        b
    };

    // Keep hover bar mounted & visible while its popup menu is open (`AGENTS.md`).
    let mut hover_bar = ui_row(2.0)
        .test_id(&format!("mention-hover-pill-{mid}"))
        .absolute()
        .top(px(10.0))
        .right(px(12.0))
        .z_index(6)
        .p(px(3.0))
        .rounded(px(9.0))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_md()
        .opacity(move || {
            if hovered.get() || open_ctx.get() == Some(mid) {
                1.0_f32
            } else {
                0.0_f32
            }
        })
        .transition_opacity()
        .duration(move || M::duration(M::HOVER_BAR_MS, store.reduce_motion_memo.get()))
        .ease_out()
        .on_press(|_: &()| {})
        .child(pill_btn(
            &format!("mention-hover-jump-{mid}"),
            I::ArrowUpRight,
            Some(store.tr("pinnedJumpShort")),
            store.tr("jumpToMessage"),
            Box::new(move || open_mention_item(store, cid, mid)),
        ))
        .child(pill_btn(
            &format!("mention-hover-reply-{mid}"),
            I::Chat,
            Some(store.tr("mentionsReplyShort")),
            store.tr("replyInThread"),
            Box::new(move || open_mention_thread(store, cid, root_id, mid)),
        ));
    if is_unread {
        hover_bar = hover_bar.child(pill_btn(
            &format!("mention-hover-read-{mid}"),
            I::Check,
            None,
            store.tr("markAsRead"),
            Box::new(move || live_api_ext::mark_single_mention_read(store, cid, mid)),
        ));
    }
    hover_bar = hover_bar.child(
        pill_btn(
            &format!("mention-hover-more-{mid}"),
            I::MoreHoriz,
            None,
            store.tr("settingsMembersMoreActions"),
            Box::new(move || {
                let next = if open_ctx.get_untracked() == Some(mid) {
                    None
                } else {
                    Some(mid)
                };
                open_ctx.set(next);
            }),
        )
        .element_ref(&more_ref),
    );

    let unread_rail = is_unread.then(|| {
        view()
            .absolute()
            .left(px(0.0))
            .top(px(12.0))
            .bottom(px(12.0))
            .w(px(3.0))
            .rounded_r(px(3.0))
            .bg(P::brand_surface())
            .pointer_events(nsh_core::PointerEvents::None)
    });

    let card_bg = if is_unread {
        P::sheet_bg()
    } else {
        P::surface()
    };

    let press_body = with_row_press_feedback_touch(
        ui_pressable(&format!("mention-row-{mid}"), move || {
            open_ctx.set(None);
            open_mention_item(store, cid, mid);
        })
        .w_full()
        .px(px(16.0))
        .py(px(13.0))
        .bg(P::transparent()),
        false,
    )
    .on_context_menu(move |_: &ContextMenuEvent| {
        open_ctx.set(Some(mid));
    })
    .flex_col()
    .gap(px(9.0))
    .child(ctx_row)
    .child(main_row);

    #[allow(unused_mut)]
    let mut card = view()
        .relative()
        .w_full()
        .rounded(px(R::LG))
        .bg(card_bg)
        .border_1()
        .border_color(move || {
            if is_unread {
                P::accent_border()
            } else if hovered.get() || open_ctx.get() == Some(mid) {
                P::line_strong()
            } else {
                P::line()
            }
        })
        .overflow_hidden()
        .hover(|s| s.bg(P::subtle()))
        .on_mouse_enter(move |_: &MouseEvent| hover_gate.enter_item(mid, hovered))
        .on_mouse_leave(move |_: &MouseEvent| hover_gate.leave_item(mid, hovered))
        .child(unread_rail)
        .child(press_body)
        .child(hover_bar)
        .child(ctx_pop);
    #[cfg(target_arch = "wasm32")]
    {
        card = card.pointer_events(move || {
            if hover_gate.suppress_pointer_active() && open_ctx.get() != Some(mid) {
                nsh_core::PointerEvents::None
            } else {
                nsh_core::PointerEvents::Auto
            }
        });
    }
    card
}

fn render_mobile_mention_card(
    store: ClientStore,
    msg: ChatMessageItem,
    now: DateTime<Utc>,
) -> View {
    let (mid, cid) = (msg.id, msg.channel_id);
    let meta = store.mention_meta_for(mid);
    let is_unread = store.mention_is_unread(&msg);
    let ch_label =
        format_triage_channel_label(store, cid, meta.as_ref().map(|m| m.channel_name.as_str()));
    let (sender, av_url) = resolve_sender_display(store, &msg);
    let sender_title = resolve_pinned_sender_title(store, &msg);
    let time_s = format_relative_day(store, msg.created_at, now);
    let text_scale = store.viewport.get_untracked().text_scale;
    let body_sz = T::scaled(15.0, text_scale);
    let body_lh = T::scaled_line_height(22.5, text_scale);

    let mut ctx_left = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .overflow_hidden();
    if is_unread {
        ctx_left = ctx_left.child(
            view()
                .test_id(&format!("mention-unread-dot-{mid}"))
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::brand_surface()),
        );
    }
    if !ch_label.is_empty() {
        ctx_left = ctx_left.child(
            center_v(
                view()
                    .flex_shrink_0()
                    .h(px(20.0))
                    .px(px(6.5))
                    .rounded(px(5.0))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(
                tsb(ch_label, 11.0, P::ink2())
                    .line_height(px(15.0))
                    .truncate(),
            ),
        );
    }
    ctx_left = ctx_left.child(
        tsb(
            store.tr("mobileMentionedYou"),
            11.0,
            if is_unread { P::accent() } else { P::ink3() },
        )
        .line_height(px(15.0))
        .flex_shrink_0(),
    );
    if msg.parent_id.is_some() {
        ctx_left = ctx_left.child(
            center_v(
                view()
                    .flex_shrink_0()
                    .px(px(5.0))
                    .py(px(1.0))
                    .rounded(px(4.0))
                    .bg(P::accent_soft()),
            )
            .child(tm(store.tr("mentionsThreadReplyTag"), 11.0, P::accent()).line_height(px(14.0))),
        );
    }

    let more_btn = center_v(with_icon_btn_feedback_store(
        ui_pressable(&format!("mention-card-more-{mid}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::MentionActionSheet(mid)));
        })
        .flex_shrink_0()
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::MD)),
        store,
    ))
    .child(tide_icon(I::MoreHoriz, 17.0, P::ink3()));

    let ctx_row = ui_row(6.0)
        .w_full()
        .justify_between()
        .child(ctx_left)
        .child(
            ui_row(2.0)
                .flex_shrink_0()
                .child(
                    tc(time_s, 11.0, P::ink3())
                        .line_height(px(15.0))
                        .tabular_nums()
                        .flex_shrink_0(),
                )
                .child(view().my(px(-10.0)).mr(px(-10.0)).child(more_btn)),
        );

    let av = render_sender_avatar(store, &msg, &sender, av_url.as_deref(), 34.0);
    let is_touch = store.viewport.get_untracked().is_touch;
    let mut sender_line = ui_row(6.0).w_full().min_w(px(0.0)).flex_wrap().child(
        tsb(sender, T::scaled(14.0, text_scale), P::ink())
            .line_height(px(T::scaled_line_height(19.0, text_scale)))
            .min_w(px(0.0))
            .truncate(),
    );
    if let Some(ref st) = sender_title {
        sender_line =
            sender_line.child(render_sender_title_badge(msg.sender_id, Some(st.as_str())));
    }
    if msg.edited {
        sender_line = sender_line.child(render_compact_edited_tag(
            store,
            &format!("mention-edited-{mid}"),
            msg.edited_at,
            text_scale,
            is_touch,
        ));
    }

    let mut text_col = ui_col(3.0).flex_1().min_w(px(0.0)).child(sender_line);
    if let Some(body_v) = render_mention_body(store, &msg, body_sz, body_lh) {
        text_col = text_col.child(body_v);
    }
    if let Some(meta_v) = render_mention_meta_row(store, &msg) {
        text_col = text_col.child(meta_v);
    }
    let body_row = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(av)
        .child(text_col);

    let unread_rail = is_unread.then(|| {
        view()
            .absolute()
            .left(px(0.0))
            .top(px(12.0))
            .bottom(px(12.0))
            .w(px(3.0))
            .rounded_r(px(3.0))
            .bg(P::brand_surface())
            .pointer_events(nsh_core::PointerEvents::None)
    });

    let press_card = with_row_press_feedback(
        ui_pressable(&format!("mention-card-{mid}"), move || {
            open_mention_item(store, cid, mid);
        })
        .w_full()
        .pl(px(14.0))
        .pr(px(12.0))
        .pt(px(12.0))
        .pb(px(13.0))
        .bg(P::transparent()),
        store,
    )
    .on_long_press(move |_: &()| {
        store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
        store.overlay.set(Some(Ov::MentionActionSheet(mid)));
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::MentionActionSheet(mid)));
    })
    .flex_col()
    .gap(px(8.0))
    .child(ctx_row)
    .child(body_row);

    view()
        .relative()
        .w_full()
        .rounded(px(14.0))
        .bg(P::surface())
        .border_1()
        .border_color(if is_unread {
            P::accent_border()
        } else {
            P::line()
        })
        .overflow_hidden()
        .child(unread_rail)
        .child(press_card)
}

/// Mobile bottom `OarChatModalSheet` for a Mention row (`jumpToMessage`, `replyInThread`,
/// `markAsRead`, `copyText`, `nshCtxFreeCopy`).
pub(crate) fn overlay_mention_action_sheet(store: ClientStore, message_id: Uuid) -> View {
    let vp = store.viewport.get_untracked();
    let close = move || store.overlay.set(None);
    let msg_opt = store
        .mentions_list
        .with_untracked(|list| list.iter().find(|m| m.id == message_id).cloned());
    let Some(msg) = msg_opt else {
        if store.overlay.get_untracked()
            == Some(crate::state::ActiveOverlay::MentionActionSheet(message_id))
        {
            store.overlay.set(None);
        }
        return view();
    };
    let cid = msg.channel_id;
    let root_id = msg.parent_id.unwrap_or(message_id);
    let (is_unread, meta) = untracked(|| {
        (
            store.mention_is_unread(&msg),
            store.mention_meta_for(message_id),
        )
    });
    let ch_label =
        format_triage_channel_label(store, cid, meta.as_ref().map(|m| m.channel_name.as_str()));
    let (sender, av_url) = resolve_sender_display(store, &msg);
    let time_s = format_relative_day(store, msg.created_at, Utc::now());
    let ctx_title = if ch_label.is_empty() {
        sender.clone()
    } else {
        format!("{sender} \u{00B7} {ch_label}")
    };
    let ctx_sub = if msg.parent_id.is_some() {
        format!("{time_s} \u{00B7} {}", store.tr("mentionsThreadReplyTag"))
    } else {
        time_s
    };
    let copy_val = msg.body.clone();
    let free_val = msg.body.clone();

    let mut rows = vec![
        SheetRow::action(
            "mention-sheet-jump",
            I::ArrowUpRight,
            store.tr("jumpToMessage"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                open_mention_item(store, cid, message_id);
            },
        ),
        SheetRow::action(
            "mention-sheet-reply",
            I::Chat,
            store.tr("replyInThread"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                open_mention_thread(store, cid, root_id, message_id);
            },
        ),
    ];
    if is_unread {
        rows.push(SheetRow::action(
            "mention-sheet-mark-read",
            I::Check,
            store.tr("markAsRead"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                live_api_ext::mark_single_mention_read(store, cid, message_id);
            },
        ));
    }
    let copy_rows = vec![
        SheetRow::action(
            "mention-sheet-copy-text",
            I::Copy,
            store.tr("copyText"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                copy_clip(store, copy_val.clone());
            },
        ),
        SheetRow::action(
            "mention-sheet-free-copy",
            I::TextSelect,
            store.tr("nshCtxFreeCopy"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.overlay.set(Some(Ov::FreeCopyDialog {
                    body: free_val.clone(),
                    into_thread: false,
                }));
            },
        ),
    ];

    let av = render_sender_avatar(store, &msg, &sender, av_url.as_deref(), 36.0);
    let mut spec = BottomSheetSpec::new("mention-action-sheet")
        .header(SheetHeader::with_thumb(
            av,
            ctx_title,
            Some(ctx_sub),
            Some("mention-action-sheet-close".to_string()),
            store.tr("close"),
        ))
        .group(rows)
        .group(copy_rows);
    if msg.edited {
        spec = spec.footnote(format_edited_tooltip(store, msg.edited_at));
    }

    oarchat_bottom_sheet_overlay(
        Some("mention-action-sheet-backdrop"),
        None,
        spec,
        vp,
        move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        },
        close,
    )
}

/// Desktop (and standalone compact rail fallback) Mentions workspace:
/// - `52pt` page header with count pill, `全部 / 仅未读` filters, conditional `全部已读`, and `×` close
/// - Channel filter strip when mentions span `>= 2` channels
/// - Centered comfortable reading measure (`max-width: 820pt`), `今天 / 昨天 / 更早` time groups,
///   rich `@self` Tide Slate highlights, attachments, reply counts, floating Hover Action Pill
///   (kept mounted while its `⋯` menu is open), and right-click context menu.
pub fn desktop_mentions_view(store: ClientStore) -> View {
    let open_ctx: Signal<Option<Uuid>> = signal(None);
    let ctx_anim = PopoverAnimGuard::new(open_ctx);

    let data_memo = computed(move || {
        let _loc = store.locale.get();
        let loading = store.mentions_loading.get();
        let unread_only = store.mentions_unread_only.get();
        let ch_filter = store.mentions_channel_filter.get();
        let snap = collect_visible_mentions(store, ch_filter);
        (
            Arc::new(snap.visible),
            snap.total,
            snap.unread,
            Arc::new(snap.channels),
            ch_filter,
            loading,
            unread_only,
        )
    });

    let hdr = dynamic(move || {
        let _loc = store.locale.get();
        let vf = store.viewport_flags_memo.get();
        let compact = vf.is_compact_shell;
        let touch = vf.is_touch_or_compact;
        let (items, total, unread, _, _, _, unread_only) = data_memo.get();
        let count_s = items.len().to_string();

        let leading = if compact {
            center_v(with_icon_btn_feedback_store(
                ui_pressable("rail-mobile-back", move || {
                    store.pop_mobile_screen(move || store.rail_view.set(RV::Home));
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
                store,
            ))
            .child(tide_icon(I::ArrowLeft, 20.0, P::ink2()))
        } else {
            ui_row(6.0)
                .flex_shrink_0()
                .child(crate::workspace_chrome::render_sidebar_toggle_btn(store))
                .child(tide_icon(I::At, 17.0, P::ink3()))
        };
        let title_group = ui_row(7.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                tb(
                    store.tr("mentionsTitle"),
                    if compact { 16.0 } else { 15.0 },
                    P::ink(),
                )
                .line_height(px(if compact { 20.0 } else { 19.0 }))
                .min_w(px(0.0))
                .truncate(),
            )
            .child(
                center_v(
                    view()
                        .test_id("mentions-header-count")
                        .flex_shrink_0()
                        .min_w(px(20.0))
                        .h(px(20.0))
                        .px(px(6.5))
                        .rounded(px(R::FULL))
                        .bg(P::subtle()),
                )
                .child(tm(count_s, 11.0, P::ink3()).tabular_nums()),
            );
        let left = ui_row(if compact { 2.0 } else { 7.0 })
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(leading)
            .child(title_group);

        let all_chip = (!compact).then(|| {
            filter_chip(
                "mentions-filter-all",
                store.tr("mobileMentionsFilterAll"),
                (total > 0).then_some(total),
                !unread_only,
                false,
                move || {
                    if store.mentions_unread_only.get_untracked() {
                        live_api::set_mentions_unread_only(store, false);
                    }
                },
            )
        });
        let unread_chip = filter_chip(
            "mentions-unread-only-toggle",
            store.tr("unreadOnly"),
            (unread > 0).then_some(unread),
            unread_only,
            touch,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api::set_mentions_unread_only(
                    store,
                    !store.mentions_unread_only.get_untracked(),
                );
            },
        );
        let mark_all_btn = (!compact && unread > 0).then(|| {
            ui_pressable("mentions-mark-all-read", move || {
                store.overlay.set(Some(Ov::ConfirmMarkAllMentionsRead));
            })
            .flex_shrink_0()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .bg(P::transparent())
            .hover(|s| s.bg(P::subtle()))
            .flex_row()
            .items_center()
            .gap(px(5.0))
            .child(tide_icon(I::Check, 13.5, P::ink2()))
            .child(tm(store.tr("threadsMarkAllRead"), 12.0, P::ink2()))
        });

        let right = ui_row(6.0)
            .flex_shrink_0()
            .child(all_chip)
            .child(unread_chip)
            .child(mark_all_btn);

        let bar = ui_row(if compact { 4.0 } else { 8.0 })
            .test_id("mentions-page-header")
            .flex_shrink_0()
            .w_full()
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .overflow_hidden()
            .child(left)
            .child(right);
        if compact {
            bar.h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
                .pt(move || px(store.viewport_chrome_memo.get().safe_top))
                .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
        } else {
            bar.h(px(52.0)).px(px(20.0)).window_drag(true)
        }
    });

    let channel_subbar = dynamic(move || {
        let _loc = store.locale.get();
        let compact = store.viewport_flags_memo.get().is_compact_shell;
        let (_, total, _, channels, active_ch, loading, _) = data_memo.get();
        if compact || loading || channels.len() < 2 {
            return view();
        }
        let mk_pill = |id: &str, lbl: String, cnt: usize, active: bool, cb: Box<dyn Fn()>| {
            ui_pressable(id, cb)
                .flex_shrink_0()
                .h(px(26.0))
                .px(px(9.0))
                .rounded(px(7.0))
                .bg(if active {
                    P::surface()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if active {
                    P::line_strong()
                } else {
                    P::transparent()
                })
                .hover(move |s| s.bg(if active { P::surface() } else { P::subtle() }))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(
                    ui_txt(
                        lbl,
                        12.0,
                        if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if active { P::ink() } else { P::ink3() },
                    )
                    .line_height(px(16.0)),
                )
                .child(
                    tc(cnt.to_string(), 11.0, P::ink3())
                        .line_height(px(15.0))
                        .tabular_nums(),
                )
        };
        let mut strip = ui_row(6.0).child(mk_pill(
            "mentions-ch-filter-all",
            store.tr("threadsAllChannels"),
            total,
            active_ch.is_none(),
            Box::new(move || store.mentions_channel_filter.set(None)),
        ));
        for (cid, lbl, cnt) in channels.iter() {
            let cid = *cid;
            strip = strip.child(mk_pill(
                &format!("mentions-ch-filter-{cid}"),
                lbl.clone(),
                *cnt,
                active_ch == Some(cid),
                Box::new(move || store.mentions_channel_filter.set(Some(cid))),
            ));
        }
        view()
            .test_id("mentions-channel-filter-bar")
            .flex_shrink_0()
            .w_full()
            .px(px(20.0))
            .py(px(8.0))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .child(
                scroll()
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                    .child(strip),
            )
    });

    let body = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(move || {
            if store.viewport_flags_memo.get().is_compact_shell {
                P::canvas()
            } else {
                P::surface()
            }
        })
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let compact = store.viewport_flags_memo.get().is_compact_shell;
            let (items, total, _, _, ch_filter, loading, unread_only) = data_memo.get();
            if loading && items.is_empty() {
                return scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(triage_loading_skeleton_with_id(
                        compact,
                        "mentions-loading-skeleton",
                    ))
                    .into_element();
            }
            if items.is_empty() {
                if total > 0 && (unread_only || ch_filter.is_some()) {
                    return empty_mentions_filtered_state(
                        store,
                        if compact {
                            "mobile-mentions-empty"
                        } else {
                            "desktop-mentions-empty"
                        },
                        move || {
                            store.mentions_channel_filter.set(None);
                            if store.mentions_unread_only.get_untracked() {
                                live_api::set_mentions_unread_only(store, false);
                            }
                        },
                    )
                    .into_element();
                }
                return empty_mentions_state(
                    store,
                    if compact {
                        "mobile-mentions-empty"
                    } else {
                        "desktop-mentions-empty"
                    },
                )
                .into_element();
            }
            let now = Utc::now();
            if compact {
                let mut stack = ui_col(10.0)
                    .test_id("mentions-mobile-list")
                    .w_full()
                    .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
                    .pt(px(10.0))
                    .pb(move || px(16.0 + store.viewport_chrome_memo.get().safe_bottom));
                let mut last_group = String::new();
                for item in items.iter() {
                    let grp =
                        crate::threads_view::thread_time_group_label(store, item.created_at, now);
                    if grp != last_group {
                        stack = stack.child(render_time_group_header(grp.clone(), false));
                        last_group = grp;
                    }
                    stack = stack.child(render_mobile_mention_card(store, item.clone(), now));
                }
                return scroll()
                    .key("mentions-compact-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .child(stack)
                    .into_element();
            }
            let hover_gate =
                crate::message_stream::StreamHoverGate::new(nsh_core::prelude::Owner::current());
            let items_c = items.clone();
            if items.len() > 24 {
                let items_k = items.clone();
                let lst = list(items.len(), move |pos: Position| {
                    let i = pos.index();
                    items_c.get(i).cloned().map_or_else(view, |m| {
                        let grp =
                            crate::threads_view::thread_time_group_label(store, m.created_at, now);
                        let prev_grp = i.checked_sub(1).and_then(|pi| items_c.get(pi)).map(|pm| {
                            crate::threads_view::thread_time_group_label(store, pm.created_at, now)
                        });
                        let show_hdr = prev_grp.as_deref() != Some(grp.as_str());
                        let mut cell = ui_col(8.0).w_full().max_w(px(820.0)).pb(px(10.0));
                        if i == 0 {
                            cell = cell.pt(px(12.0));
                        }
                        if show_hdr {
                            cell = cell.child(render_time_group_header(grp, true));
                        }
                        cell = cell.child(render_desktop_mention_row(
                            store, m, open_ctx, ctx_anim, now, hover_gate,
                        ));
                        view().w_full().px(px(24.0)).items_center().child(cell)
                    })
                })
                .key_at(move |i| items_k.get(i).map_or_else(Uuid::nil, |m| m.id))
                .estimated_item_size(px(108.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                .on_scroll(move |ev: &ScrollEvent| {
                    hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .size_full();
                view()
                    .test_id("mentions-desktop-list")
                    .size_full()
                    .child(lst)
                    .into_element()
            } else {
                let mut measure = ui_col(10.0)
                    .test_id("mentions-desktop-list")
                    .w_full()
                    .max_w(px(820.0));
                let mut last_group = String::new();
                for item in items.iter() {
                    let grp =
                        crate::threads_view::thread_time_group_label(store, item.created_at, now);
                    if grp != last_group {
                        measure = measure.child(render_time_group_header(grp.clone(), true));
                        last_group = grp;
                    }
                    measure = measure.child(render_desktop_mention_row(
                        store,
                        item.clone(),
                        open_ctx,
                        ctx_anim,
                        now,
                        hover_gate,
                    ));
                }
                let outer = view()
                    .w_full()
                    .px(px(24.0))
                    .pt(px(10.0))
                    .pb(px(28.0))
                    .items_center()
                    .child(measure);
                scroll()
                    .key("mentions-desktop-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .on_scroll(move |ev: &ScrollEvent| {
                        hover_gate.on_scroll_offset(ev.offset.y.0);
                    })
                    .child(outer)
                    .into_element()
            }
        }));

    view()
        .test_id("mentions-pane-root")
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(hdr)
        .child(channel_subbar)
        .child(body)
}

/// Mobile Messages tab `@提及` segment view:
/// - Filter chip bar (`全部` + count, `仅未读` + unreadCount) inside `>= 44pt` touch targets
///   plus conditional `全部已读` button opening centered `OarChatConfirmDialog`
/// - Time-grouped (`今天` / `昨天` / `更早`) ceramic cards with left Tide Slate unread rail,
///   rich `@self` highlight preview, attachment & reply count chips, and `>= 44pt` `⋯` button.
pub fn mobile_mentions_tab_view(store: ClientStore) -> View {
    let data_memo = computed(move || {
        let _loc = store.locale.get();
        let loading = store.mentions_loading.get();
        let unread_only = store.mentions_unread_only.get();
        let snap = collect_visible_mentions(store, None);
        (
            Arc::new(snap.visible),
            snap.total,
            snap.unread,
            loading,
            unread_only,
        )
    });

    let filters = dynamic(move || {
        let _loc = store.locale.get();
        let (_, total, unread, _, unread_only) = data_memo.get();
        let all_chip = filter_chip(
            "mobile-mentions-filter-all",
            store.tr("mobileMentionsFilterAll"),
            (total > 0).then_some(total),
            !unread_only,
            true,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api::set_mentions_unread_only(store, false);
            },
        );
        let unread_chip = filter_chip(
            "mobile-mentions-filter-unread",
            store.tr("unreadOnly"),
            (unread > 0).then_some(unread),
            unread_only,
            true,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api::set_mentions_unread_only(store, true);
            },
        );
        let mark_all_btn = (unread > 0).then(|| {
            center_v(
                ui_pressable("mobile-mentions-mark-all-read", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::ConfirmMarkAllMentionsRead));
                })
                .flex_shrink_0()
                .min_h(px(44.0))
                .px(px(6.0))
                .rounded(px(R::SM)),
            )
            .child(tm(store.tr("threadsMarkAllRead"), 13.0, P::ink3()))
        });
        ui_row(8.0)
            .test_id("mobile-mentions-filters")
            .w_full()
            .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
            .pb(px(4.0))
            .justify_between()
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(all_chip)
                    .child(unread_chip),
            )
            .child(mark_all_btn)
    });

    let mentions_scroll_ref = element_ref();
    crate::workspace_chrome::bind_mobile_tab_scroll_top(store, 1, mentions_scroll_ref);

    let body = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let (items, total, _, loading, unread_only) = data_memo.get();
            if loading && items.is_empty() {
                return scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .scrollbar_inset(move || {
                        bottom_scrollbar_inset(
                            crate::workspace_chrome::mobile_floating_dock_scrollbar_inset(store),
                        )
                    })
                    .child(triage_loading_skeleton_with_id(
                        true,
                        "mentions-loading-skeleton",
                    ))
                    .into_element();
            }
            if items.is_empty() {
                if total > 0 && unread_only {
                    return empty_mentions_filtered_state(
                        store,
                        "mobile-mentions-empty",
                        move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            live_api::set_mentions_unread_only(store, false);
                        },
                    )
                    .into_element();
                }
                return empty_mentions_state(store, "mobile-mentions-empty").into_element();
            }
            let now = Utc::now();
            let mut stack = ui_col(10.0)
                .test_id("mentions-mobile-list")
                .w_full()
                .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
                .pt(px(2.0))
                .pb(move || {
                    px(if keyboard_height().0 > 0.5 {
                        16.0
                    } else {
                        56.0 + store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 18.0
                    })
                });
            let mut last_group = String::new();
            for item in items.iter() {
                let grp = crate::threads_view::thread_time_group_label(store, item.created_at, now);
                if grp != last_group {
                    stack = stack.child(render_time_group_header(grp.clone(), false));
                    last_group = grp;
                }
                stack = stack.child(render_mobile_mention_card(store, item.clone(), now));
            }
            scroll()
                .key("mobile-mentions-scroll")
                .element_ref(&mentions_scroll_ref)
                .size_full()
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .scrollbar_inset(move || {
                    bottom_scrollbar_inset(
                        crate::workspace_chrome::mobile_floating_dock_scrollbar_inset(store),
                    )
                })
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                .child(stack)
                .into_element()
        }));

    view()
        .test_id("mobile-mentions-tab-view")
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .child(filters)
        .child(body)
}
