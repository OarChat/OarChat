//! 1:1 Quiet Precision v5.0 (Tide Slate) Threads (`话题串`) workspace for Desktop & Mobile.
//! Mirrors Flutter `ThreadsPane`:
//! - Desktop (`>= 900pt`): Master-Detail split workspace (`380/330pt` filterable list +
//!   embedded thread detail & reply composer on the right, `↑`/`↓` keyboard navigation).
//! - Mobile (`< 900pt` root tab): top header with conditional `全部已读` pill + collapsible
//!   search toggle, `全部 / 未读 / 关注中` segmented control, horizontal channel chips,
//!   time-grouped (`今天`/`昨天`/`更早`) structured root → branch-reply cards with
//!   participant avatar stack, destructive Mark-All-Read confirm dialog, and bottom action sheet.

use crate::live_api_ext;
use crate::mentions_view::{
    copy_clip, format_triage_channel_label, render_sender_avatar, resolve_sender_display,
    strip_markdown_fast, triage_loading_skeleton_with_id, triage_message_preview,
};
use crate::message_stream::{format_edited_tooltip, render_compact_edited_tag};
use crate::state::{
    ActiveOverlay as Ov, ChatMessageItem, ClientStore, RailView as RV, ThreadsFilter as TF,
    reactive_user_avatar,
};
use crate::{row_hover_wash, row_press_wash, with_icon_btn_feedback_store};
use chrono::{DateTime, Datelike, Local, NaiveDate, Utc};
use nsh_core::element::{Composition, ElementRef, input};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::{format_chat_time, format_local_date, format_local_short_datetime};
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, K_COMPACT_VERTICAL_FADE_PT,
    K_MOBILE_TOP_BAR_HEIGHT, K_VERTICAL_FEED_FADE_PT, OarChatButtonVariant as BVar,
    OarChatScrollExt, PopoverAnimGuard, SheetRow, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, bottom_scrollbar_inset, oarchat_action_button, oarchat_bottom_sheet_overlay,
    oarchat_confirm_dialog, oarchat_context_menu_card, oarchat_tooltip, tide_icon, ui_col,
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

/// Exact Flutter `threadsCalendarDayDiff` using calendar dates so DST transitions
/// never truncate a 1-day delta to 0.
pub fn threads_calendar_day_diff(from: DateTime<Utc>, to: DateTime<Utc>) -> i64 {
    let f = from.with_timezone(&Local).date_naive();
    let t = to.with_timezone(&Local).date_naive();
    let from_d = NaiveDate::from_ymd_opt(f.year(), f.month(), f.day()).unwrap_or(f);
    let to_d = NaiveDate::from_ymd_opt(t.year(), t.month(), t.day()).unwrap_or(t);
    (to_d - from_d).num_days()
}

/// Time group label matching Flutter `_timeGroupFor` (`today` / `yesterday` / `threadsGroupEarlier`).
pub fn thread_time_group_label(
    store: ClientStore,
    timestamp: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    let diff = threads_calendar_day_diff(timestamp, now);
    if diff <= 0 {
        store.tr("today")
    } else if diff == 1 {
        store.tr("yesterday")
    } else {
        store.tr("threadsGroupEarlier")
    }
}

/// Conversation timestamp matching Flutter `formatConversationTimestamp`.
pub fn format_thread_timestamp(
    store: ClientStore,
    timestamp: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    let diff = threads_calendar_day_diff(timestamp, now);
    if diff <= 0 {
        return format_chat_time(timestamp);
    }
    if diff == 1 {
        return store.tr("yesterday");
    }
    let loc = store.locale.get_untracked();
    if timestamp.with_timezone(&Local).year() == now.with_timezone(&Local).year() {
        format_local_short_datetime(loc, timestamp)
    } else {
        format_local_date(loc, timestamp)
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct ResolvedThreadSummary {
    pub parent: ChatMessageItem,
    pub channel_name: String,
    pub is_private: bool,
    pub is_direct: bool,
    pub last_reply_text: String,
    pub last_reply_sender_name: String,
    pub last_reply_sender_id: Option<Uuid>,
    pub last_reply_attachment_kind: Option<String>,
    pub last_reply_at: DateTime<Utc>,
    pub unread_reply_count: u32,
    pub following: bool,
    pub participant_ids: Vec<Uuid>,
    pub participant_names: Vec<String>,
}

fn collect_all_threads(store: ClientStore) -> Vec<ResolvedThreadSummary> {
    let roots = store.merged_threads();
    let meta_map = store.threads_meta.get();
    let unread_map = store.thread_unread_counts.get();
    let followed_set = store.followed_thread_ids.get();
    let channels = store.channels.get();
    let focus_active = store.focus_mode.with(|f| f.active);

    let mut out = Vec::with_capacity(roots.len());
    for root in roots {
        let rid = root.id;
        let ch = channels.iter().find(|c| c.id == root.channel_id);
        let is_private = ch.is_some_and(|c| c.kind == "private");
        let is_direct = ch.is_some_and(|c| c.kind == "dm");
        let meta = meta_map.get(&rid);

        let raw_ch_name = meta
            .map(|m| m.channel_name.as_str())
            .filter(|s| !s.trim().is_empty())
            .or_else(|| ch.map(|c| c.name.as_str()))
            .unwrap_or("");
        let channel_label = format_triage_channel_label(store, root.channel_id, Some(raw_ch_name));
        let clean_channel = channel_label
            .strip_prefix('#')
            .unwrap_or(&channel_label)
            .to_string();

        let (
            last_reply_text,
            last_reply_sender_name,
            last_reply_sender_id,
            last_reply_attachment_kind,
            last_reply_at,
            participant_ids,
            participant_names,
        ) = if let Some(m) = meta {
            (
                m.last_reply_text.clone(),
                m.last_reply_sender_name.clone(),
                m.last_reply_sender_id,
                m.last_reply_attachment_kind.clone(),
                m.last_reply_at,
                m.participant_ids.clone(),
                m.participant_names.clone(),
            )
        } else {
            // Synthesize rich summary from local replies when offline/demo
            store.messages.with_untracked(|all| {
                let reps: Vec<&ChatMessageItem> =
                    all.iter().filter(|m| m.parent_id == Some(rid)).collect();
                let mut pids = Vec::new();
                let mut pnames = Vec::new();
                for r in &reps {
                    if let Some(sid) = r.sender_id
                        && !pids.contains(&sid)
                    {
                        pids.push(sid);
                        pnames.push(r.sender_name.clone());
                    }
                }
                if let Some(last) = reps.last() {
                    let att_k = last.attachments.first().map(|a| {
                        let mime = a.mime.to_ascii_lowercase();
                        if mime.starts_with("image/") {
                            "image".to_string()
                        } else if mime.starts_with("video/") {
                            "video".to_string()
                        } else {
                            "file".to_string()
                        }
                    });
                    (
                        last.body.clone(),
                        last.sender_name.clone(),
                        last.sender_id,
                        att_k,
                        last.created_at,
                        pids,
                        pnames,
                    )
                } else {
                    (
                        String::new(),
                        String::new(),
                        None,
                        None,
                        root.created_at,
                        pids,
                        pnames,
                    )
                }
            })
        };

        let unread_reply_count = if focus_active {
            0
        } else {
            unread_map.get(&rid).copied().unwrap_or(0)
        };
        let following = followed_set.contains(&rid) || meta.is_some_and(|m| m.following);

        out.push(ResolvedThreadSummary {
            parent: root,
            channel_name: clean_channel,
            is_private,
            is_direct,
            last_reply_text,
            last_reply_sender_name,
            last_reply_sender_id,
            last_reply_attachment_kind,
            last_reply_at,
            unread_reply_count,
            following,
            participant_ids,
            participant_names,
        });
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.last_reply_at));
    out
}

fn filter_threads(
    all: &[ResolvedThreadSummary],
    filter: TF,
    ch_filter: Option<Uuid>,
    query: &str,
) -> Vec<ResolvedThreadSummary> {
    let q = query.trim().to_lowercase();
    all.iter()
        .filter(|item| {
            if filter == TF::Unread && item.unread_reply_count == 0 {
                return false;
            }
            if filter == TF::Following && !item.following {
                return false;
            }
            if let Some(cid) = ch_filter
                && item.parent.channel_id != cid
            {
                return false;
            }
            if !q.is_empty() {
                let hit = [
                    item.parent.body.as_str(),
                    item.parent.sender_name.as_str(),
                    item.last_reply_text.as_str(),
                    item.last_reply_sender_name.as_str(),
                    item.channel_name.as_str(),
                ]
                .iter()
                .any(|s| s.to_lowercase().contains(&q));
                if !hit {
                    return false;
                }
            }
            true
        })
        .cloned()
        .collect()
}

fn root_preview_text(store: ClientStore, msg: &ChatMessageItem) -> String {
    let p = triage_message_preview(store, msg);
    if !p.is_empty() {
        return p;
    }
    if let Some(att) = msg.attachments.first() {
        let mime = att.mime.to_ascii_lowercase();
        if mime.starts_with("image/") {
            return store.tr("mobileMessagesPreviewImageTag");
        }
        if mime.starts_with("video/") {
            return store.tr("mobileMessagesPreviewVideoTag");
        }
        return store.tr("mobileMessagesPreviewFileTag");
    }
    store.tr("attachmentOnly")
}

fn reply_snippet_text(store: ClientStore, item: &ResolvedThreadSummary) -> String {
    let raw = item.last_reply_text.trim();
    if !raw.is_empty() {
        return strip_markdown_fast(raw);
    }
    match item.last_reply_attachment_kind.as_deref() {
        Some("image") => store.tr("mobileMessagesPreviewImageTag"),
        Some("video") => store.tr("mobileMessagesPreviewVideoTag"),
        Some("file") => store.tr("mobileMessagesPreviewFileTag"),
        _ => store.tr("attachmentOnly"),
    }
}

/// Centered destructive confirmation dialog matching Flutter `ThreadsPane._handleMarkAllRead`.
pub(crate) fn overlay_confirm_mark_all_threads_read(
    store: ClientStore,
    vp: ViewportProfile,
) -> View {
    let all_len = untracked(|| store.merged_threads().len());
    let unread_cnt = store
        .thread_unread_counts
        .with_untracked(|m| m.values().filter(|&&c| c > 0).count()) as i64;
    let may_overflow = all_len >= 100;
    let msg = if !may_overflow {
        store.tr_plural("threadsMarkAllReadConfirmBody", unread_cnt, &[])
    } else if unread_cnt > 0 {
        store.tr_plural("threadsMarkAllReadConfirmBodyWithOverflow", unread_cnt, &[])
    } else {
        store.tr("threadsMarkAllReadConfirmBodyUnlistedOnly")
    };
    let close = move || store.overlay.set(None);
    oarchat_confirm_dialog(
        "confirm-mark-all-threads-read",
        &store.tr("threadsMarkAllReadConfirmTitle"),
        &msg,
        store.t("cancel"),
        store.t("threadsMarkAllRead"),
        true,
        vp,
        close,
        move || {
            store.overlay.set(None);
            live_api_ext::mark_all_threads_read(store);
        },
    )
}

/// Mobile bottom `OarChatModalSheet` for a Thread summary card (`copyText`, `nshCtxFreeCopy`,
/// Follow/Unfollow, and `threadsViewInChannel`).
pub(crate) fn overlay_thread_action_sheet(store: ClientStore, root_id: Uuid) -> View {
    let vp = store.viewport.get_untracked();
    let close = move || store.overlay.set(None);
    let root_opt = untracked(|| store.merged_threads())
        .into_iter()
        .find(|m| m.id == root_id);
    let Some(root) = root_opt else {
        if store.overlay.get_untracked()
            == Some(crate::state::ActiveOverlay::ThreadActionSheet(root_id))
        {
            store.overlay.set(None);
        }
        return view();
    };
    let cid = root.channel_id;
    let following = store.is_thread_followed_untracked(root_id);
    let root_edited = root.edited;
    let root_edited_at = root.edited_at;
    let copy_val = root.body.clone();
    let free_val = root.body;
    let follow_lbl = store.tr(if following {
        "settingsNotificationsThreadUnfollow"
    } else {
        "settingsNotificationsThreadFollow"
    });

    let mut spec = BottomSheetSpec::new("thread-action-sheet")
        .group(vec![
            SheetRow::action(
                "thread-sheet-copy-text",
                I::Copy,
                store.tr("copyText"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    copy_clip(store, copy_val.clone());
                },
            ),
            SheetRow::action(
                "thread-sheet-free-copy",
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
        ])
        .group(vec![
            SheetRow::action(
                "thread-sheet-toggle-follow",
                if following { I::BellOff } else { I::Bell },
                follow_lbl,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    live_api_ext::set_thread_follow(store, root_id, !following);
                },
            ),
            SheetRow::action(
                "thread-sheet-view-channel",
                I::ArrowUpRight,
                store.tr("threadsViewInChannel"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    store.jump_to_message(cid, root_id);
                },
            ),
        ]);
    if root_edited {
        spec = spec.footnote(format_edited_tooltip(store, root_edited_at));
    }

    oarchat_bottom_sheet_overlay(
        Some("thread-action-sheet-backdrop"),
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

fn filter_segmented_control(store: ClientStore, unread_thread_count: usize, touch: bool) -> View {
    let cur = store.threads_filter.get();
    let make_thumb = |id: &str, val: TF, lbl_key: &'static str, badge: usize| {
        let active = cur == val;
        let mut inner_row = ui_row(5.0).items_center().justify_center().child(
            ui_txt(
                store.tr(lbl_key),
                if touch { 13.0 } else { 12.0 },
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if active { P::ink() } else { P::ink3() },
            )
            .min_w(px(0.0))
            .truncate(),
        );
        if badge > 0 {
            let b_s = if badge > 99 {
                "99+".to_string()
            } else {
                badge.to_string()
            };
            inner_row = inner_row.child(
                center_v(
                    view()
                        .test_id(&format!("{id}-badge"))
                        .flex_shrink_0()
                        .min_w(px(18.0))
                        .h(px(18.0))
                        .px(px(5.0))
                        .rounded(px(R::FULL))
                        .bg(if active {
                            P::brand_surface()
                        } else {
                            P::accent_soft()
                        }),
                )
                .child(
                    tb(b_s, 11.0, if active { P::on_brand() } else { P::accent() }).tabular_nums(),
                ),
            );
        }
        let pill = center_v(
            view()
                .w_full()
                .min_h(px(if touch { 38.0 } else { 30.0 }))
                .px(px(6.0))
                .py(px(if touch { 6.0 } else { 4.0 }))
                .rounded(px(R::SM))
                .bg(if active {
                    P::active_pill()
                } else {
                    P::transparent()
                })
                .border_1()
                .border_color(if active { P::line() } else { P::transparent() }),
        )
        .child(inner_row);
        let pill = if active { pill.shadow_2xs() } else { pill };

        center_v(
            ui_pressable(id, move || {
                if store.threads_filter.get_untracked() != val {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.threads_filter.set(val);
                }
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(if touch { 44.0 } else { 32.0 }))
            .rounded(px(R::SM)),
        )
        .child(pill)
    };

    ui_row(2.0)
        .test_id("threads-filter-segmented")
        .w_full()
        .p(px(3.0))
        .rounded(px(R::MD))
        .bg(P::well())
        .child(make_thumb(
            "threads-segment-all",
            TF::All,
            "threadsFilterAll",
            0,
        ))
        .child(make_thumb(
            "threads-segment-unread",
            TF::Unread,
            "threadsFilterUnread",
            unread_thread_count,
        ))
        .child(make_thumb(
            "threads-segment-following",
            TF::Following,
            "threadsFilterFollowing",
            0,
        ))
}

fn channel_chips_bar(
    store: ClientStore,
    all: &[ResolvedThreadSummary],
    touch: bool,
    pad_h: f32,
) -> View {
    let mut seen = HashSet::new();
    let mut opts = Vec::new();
    for item in all {
        let cid = item.parent.channel_id;
        if seen.insert(cid) {
            opts.push((
                cid,
                item.channel_name.clone(),
                item.is_private,
                item.is_direct,
            ));
        }
    }
    if opts.len() <= 1 {
        return view();
    }
    let ch_ranks = store.channel_sort_ranks();
    opts.sort_by(|(id_a, lbl_a, _, dm_a), (id_b, lbl_b, _, dm_b)| {
        let ra = ch_ranks
            .get(id_a)
            .copied()
            .unwrap_or((u8::from(*dm_a), usize::MAX));
        let rb = ch_ranks
            .get(id_b)
            .copied()
            .unwrap_or((u8::from(*dm_b), usize::MAX));
        ra.cmp(&rb)
            .then_with(|| lbl_a.to_lowercase().cmp(&lbl_b.to_lowercase()))
    });
    let cur = store.threads_channel_filter.get();
    let make_chip = |id: &str, ic: Option<I>, label: String, active: bool, cb: Box<dyn Fn()>| {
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
            .gap(px(5.0));
        if let Some(icon) = ic {
            inner = inner.child(tide_icon(
                icon,
                13.5,
                if active { P::accent() } else { P::ink3() },
            ));
        }
        inner = inner.child(
            view().max_w(px(150.0)).overflow_hidden().child(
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
                .truncate(),
            ),
        );
        center_v(
            ui_pressable(id, move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                cb();
            })
            .flex_shrink_0()
            .min_h(px(if touch { 44.0 } else { 32.0 }))
            .rounded(px(R::FULL)),
        )
        .child(inner)
    };

    let mut row = view().flex_row().items_center().gap(px(6.0)).px(px(pad_h));
    row = row.child(make_chip(
        "threads-channel-chip-all",
        None,
        store.tr("threadsAllChannels"),
        cur.is_none(),
        Box::new(move || store.threads_channel_filter.set(None)),
    ));
    for (cid, label, is_priv, is_dm) in opts {
        let ic = if is_dm {
            I::Chat
        } else if is_priv {
            I::Lock
        } else {
            I::Hash
        };
        let active = cur == Some(cid);
        row = row.child(make_chip(
            &format!("threads-channel-chip-{cid}"),
            Some(ic),
            label,
            active,
            Box::new(move || {
                let next = if store.threads_channel_filter.get_untracked() == Some(cid) {
                    None
                } else {
                    Some(cid)
                };
                store.threads_channel_filter.set(next);
            }),
        ));
    }

    view().test_id("threads-channel-chips").w_full().child(
        scroll()
            .horizontal()
            .bounces(false)
            .oarchat_horizontal_scroll()
            .fading_edge_length(|| nsh_core::FadingEdge::both(px(12.0)))
            .child(row),
    )
}

fn build_threads_search_box(
    store: ClientStore,
    committed_query: Signal<String>,
    touch: bool,
    ime_focus: Option<(Signal<bool>, Signal<bool>)>,
) -> View {
    let composing = signal(false);
    let inp = input()
        .test_id("threads-search-input")
        .flex_1()
        .min_w(px(0.0))
        .value(move || store.threads_search_query.get())
        .placeholder(store.tr("threadsSearchHint"))
        .text_size(px(if touch { 14.0 } else { 13.0 }))
        .text_color(P::ink())
        .on_focus(move |_: &()| {
            if let Some((focused, _)) = ime_focus {
                focused.set(true);
            }
        })
        .on_blur(move |_: &()| {
            if let Some((focused, comp)) = ime_focus {
                focused.set(false);
                comp.set(false);
            }
        })
        .on_composition_change(move |c: &Composition| {
            composing.set(c.composing);
            if let Some((_, comp)) = ime_focus {
                comp.set(c.composing);
            }
            if !c.composing {
                committed_query.set(store.threads_search_query.get_untracked());
            }
        })
        .on_change(move |v: &str| {
            store.threads_search_query.set(v.to_string());
            if !composing.get_untracked() {
                committed_query.set(v.to_string());
            }
        });

    let clear_btn = dynamic(move || {
        if store.threads_search_query.with(String::is_empty) {
            return view();
        }
        let sz = if touch { 44.0 } else { 24.0 };
        center_v(
            ui_pressable("threads-search-clear", move || {
                store.threads_search_query.set(String::new());
                committed_query.set(String::new());
            })
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(R::FULL))
            .hover(|s| s.bg(P::subtle())),
        )
        .child(tide_icon(I::Close, 14.0, P::ink3()))
    });

    ui_row(8.0)
        .w_full()
        .h(px(if touch { 44.0 } else { 34.0 }))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(if touch { R::MD } else { R::SM }))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .focus_within(|s| s.border_color(P::accent()))
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Search, 15.0, P::ink3())),
        )
        .child(inp)
        .child(clear_btn)
}

fn empty_threads_state(store: ClientStore, has_any_items: bool, mobile: bool) -> View {
    let filter = store.threads_filter.get();
    let (title_k, hint_k) = if !has_any_items {
        ("noThreads", "threadsHint")
    } else if filter == TF::Unread {
        ("threadsEmptyUnreadTitle", "threadsEmptyUnreadHint")
    } else if filter == TF::Following {
        ("threadsEmptyFollowingTitle", "threadsEmptyFollowingHint")
    } else {
        ("threadsEmptyFilteredTitle", "threadsEmptyFilteredHint")
    };
    let tid = if mobile && !has_any_items {
        "mobile-threads-empty"
    } else {
        "threads-filtered-empty"
    };
    let icon_box = center_v(
        view()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(I::Threads, 20.0, P::ink3()));

    center_v(
        view()
            .test_id(tid)
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(40.0)),
    )
    .child(
        ui_col(0.0)
            .max_w(px(280.0))
            .items_center()
            .child(icon_box)
            .child(
                view()
                    .pt(px(12.0))
                    .child(tsb(store.tr(title_k), T::BODY_MOBILE, P::ink()).line_height(px(22.0))),
            )
            .child(
                view()
                    .pt(px(4.0))
                    .child(tc(store.tr(hint_k), T::SUBHEAD, P::ink3()).line_height(px(20.0))),
            ),
    )
}

fn participant_avatar_stack(
    store: ClientStore,
    item: &ResolvedThreadSummary,
    ring_bg: impl Fn() -> AdaptiveColor + Copy + 'static,
) -> View {
    let mut entries: Vec<(Option<Uuid>, String)> = Vec::new();
    if !item.participant_ids.is_empty() {
        for (i, uid) in item.participant_ids.iter().take(3).enumerate() {
            let fallback = item
                .participant_names
                .get(i)
                .map(String::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(ToOwned::to_owned)
                .unwrap_or_else(|| store.tr("member"));
            entries.push((Some(*uid), fallback));
        }
    } else if let Some(sid) = item.last_reply_sender_id {
        let nm = if item.last_reply_sender_name.trim().is_empty() {
            store.tr("member")
        } else {
            item.last_reply_sender_name.clone()
        };
        entries.push((Some(sid), nm));
    } else if !item.last_reply_sender_name.trim().is_empty() {
        entries.push((None, item.last_reply_sender_name.clone()));
    }
    if entries.is_empty() {
        return view();
    }
    let size = 18.0_f32;
    let step = 13.0_f32;
    let count = entries.len().min(3);
    let total_w = size + (count.saturating_sub(1) as f32) * step;
    let mut stack = view().relative().flex_shrink_0().w(px(total_w)).h(px(size));
    for (i, (uid_opt, name)) in entries.into_iter().take(3).enumerate() {
        let ring = center_v(
            view()
                .absolute()
                .left(px(i as f32 * step))
                .top(px(0.0))
                .w(px(size))
                .h(px(size))
                .rounded(px(R::FULL))
                .bg(ring_bg)
                .border_1()
                .border_color(ring_bg)
                .overflow_hidden(),
        )
        .child(reactive_user_avatar(
            store,
            uid_opt,
            &name,
            None,
            size - 2.0,
            true,
            None,
        ));
        stack = stack.child(ring);
    }
    stack
}

fn desktop_thread_context_menu(
    store: ClientStore,
    anchor: &ElementRef,
    item: ResolvedThreadSummary,
    skip_enter: bool,
    close: impl Fn() + Copy + 'static,
) -> Overlay {
    let rid = item.parent.id;
    let cid = item.parent.channel_id;
    let following = item.following;
    let copy_val = item.parent.body.clone();
    let free_val = item.parent.body;
    let follow_lbl = store.tr(if following {
        "settingsNotificationsThreadUnfollow"
    } else {
        "settingsNotificationsThreadFollow"
    });
    let spec = ContextMenuSpec::new(format!("thread-ctx-menu-{rid}"), 224.0)
        .group(ContextMenuGroup::unnamed(vec![
            ContextMenuRow::action(
                format!("thread-ctx-copy-{rid}"),
                I::Copy,
                store.tr("copyText"),
                move || {
                    close();
                    copy_clip(store, copy_val.clone());
                },
            )
            .with_shortcut("\u{2318}C"),
            ContextMenuRow::action(
                format!("thread-ctx-free-copy-{rid}"),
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
            ContextMenuRow::action(
                format!("thread-ctx-follow-{rid}"),
                if following { I::BellOff } else { I::Bell },
                follow_lbl,
                move || {
                    close();
                    live_api_ext::set_thread_follow(store, rid, !following);
                },
            ),
        ]))
        .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
            format!("thread-ctx-jump-{rid}"),
            I::ArrowUpRight,
            store.tr("threadsViewInChannel"),
            move || {
                close();
                store.jump_to_message(cid, rid);
            },
        )]));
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

#[allow(clippy::too_many_arguments)]
fn render_thread_summary_card(
    store: ClientStore,
    item: &ResolvedThreadSummary,
    now: DateTime<Utc>,
    master_detail: bool,
    mobile: bool,
    vp: ViewportProfile,
    open_ctx: Option<(Signal<Option<Uuid>>, PopoverAnimGuard<Uuid>)>,
    on_tap: impl Fn() + 'static,
) -> View {
    let rid = item.parent.id;
    let is_selected = move || master_detail && store.active_thread_root_id.get() == Some(rid);
    let has_unread = item.unread_reply_count > 0;
    let following = item.following;
    let (sender_name, av_url) = resolve_sender_display(store, &item.parent);
    let time_label = format_thread_timestamp(store, item.last_reply_at, now);
    let root_preview = root_preview_text(store, &item.parent);
    let reply_snippet = reply_snippet_text(store, item);
    let reply_author = item.last_reply_sender_name.trim();
    let reply_line = if reply_author.is_empty() {
        reply_snippet
    } else {
        let pfx = store.tr_args("threadsReplyAuthorPrefix", &[("author", reply_author)]);
        format!("{pfx}{reply_snippet}")
    };

    let ch_icon = if item.is_direct {
        I::Chat
    } else if item.is_private {
        I::Lock
    } else {
        I::Hash
    };

    let stack_meta = (has_unread || following)
        && ((mobile && vp.width < 360.0)
            || vp.text_scale >= 1.2
            || (has_unread && following && mobile && vp.width < 380.0));

    let make_following_pill = || {
        ui_row(3.0)
            .test_id(&format!("thread-following-tag-{rid}"))
            .flex_shrink_0()
            .px(px(6.0))
            .py(px(1.5))
            .rounded(px(R::FULL))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(tide_icon(I::Bell, 10.5, P::ink3()))
            .child(tm(store.tr("threadsFilterFollowing"), 11.0, P::ink3()).truncate())
    };
    let make_unread_pill = || {
        let lbl = store.tr_plural("threadsNewReplies", item.unread_reply_count as i64, &[]);
        view()
            .test_id(&format!("thread-unread-badge-{rid}"))
            .flex_shrink_0()
            .px(px(7.0))
            .py(px(2.0))
            .rounded(px(R::FULL))
            .bg(P::brand_surface())
            .child(tsb(lbl, T::MICRO, P::on_brand()).tabular_nums().truncate())
    };

    let mut ch_hdr = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .overflow_hidden()
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(ch_icon, 12.5, P::ink3())),
        )
        .child(
            tm(item.channel_name.clone(), T::CAPTION, P::ink2())
                .min_w(px(0.0))
                .truncate(),
        );
    if following && !stack_meta {
        ch_hdr = ch_hdr.child(view().pl(px(2.0)).child(make_following_pill()));
    }
    let time_el = tc(time_label, 11.0, P::ink3())
        .tabular_nums()
        .flex_shrink_0();

    let ctx_row = if stack_meta {
        let mut pills = view()
            .w_full()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0));
        if has_unread {
            pills = pills.child(make_unread_pill());
        }
        if following {
            pills = pills.child(make_following_pill());
        }
        ui_col(6.0)
            .w_full()
            .child(
                ui_row(8.0)
                    .w_full()
                    .justify_between()
                    .child(ch_hdr)
                    .child(time_el),
            )
            .child(pills)
    } else {
        let mut r = ui_row(6.0).w_full().justify_between().child(ch_hdr);
        if has_unread {
            r = r.child(make_unread_pill());
        }
        r.child(time_el)
    };

    // 2. Root Message Row
    let av = render_sender_avatar(
        store,
        &item.parent,
        &sender_name,
        av_url.as_deref(),
        if mobile { 34.0 } else { 30.0 },
    );
    let root_sz: f32 = if mobile { 14.5 } else { T::BODY_DESKTOP };
    let root_lh: f32 = root_sz * 1.44;
    let mut root_sender_row = ui_row(6.0).w_full().min_w(px(0.0)).flex_wrap().child(
        tsb(
            sender_name,
            T::scaled(if mobile { 14.0 } else { 13.0 }, vp.text_scale),
            P::ink(),
        )
        .line_height(px(T::scaled_line_height(
            if mobile { 17.5 } else { 17.0 },
            vp.text_scale,
        )))
        .min_w(px(0.0))
        .truncate(),
    );
    if item.parent.edited {
        root_sender_row = root_sender_row.child(render_compact_edited_tag(
            store,
            &format!("thread-edited-{rid}"),
            item.parent.edited_at,
            vp.text_scale,
            vp.is_touch,
        ));
    }
    let root_row = view()
        .w_full()
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(av)
        .child(
            ui_col(3.0)
                .flex_1()
                .min_w(px(0.0))
                .child(root_sender_row)
                .child(
                    view()
                        .w_full()
                        .max_h(px((root_lh * 2.0).ceil()))
                        .overflow_hidden()
                        .child(tc(root_preview, root_sz, P::ink()).line_height(px(root_lh))),
                ),
        );

    // 3. Thread Branch Reply Well
    let rep_cnt_lbl = store.tr_plural("replyCount", item.parent.reply_count as i64, &[]);
    let stack = participant_avatar_stack(store, item, move || {
        if is_selected() {
            P::surface()
        } else {
            P::subtle()
        }
    });
    let rep_hdr = ui_row(6.0)
        .w_full()
        .justify_between()
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .child(stack)
                .child(
                    tsb(
                        rep_cnt_lbl,
                        T::CAPTION,
                        if has_unread { P::accent() } else { P::ink3() },
                    )
                    .tabular_nums()
                    .min_w(px(0.0))
                    .truncate(),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::ChevronRight, 14.0, P::ink4())),
        );

    let rep_sz: f32 = if mobile { 13.5 } else { 12.5 };
    let rep_lh: f32 = rep_sz * 1.4;
    let rep_max_lines = if mobile { 2.0 } else { 1.0 };
    let branch_bar = view()
        .flex_shrink_0()
        .w(px(2.5))
        .my(px(8.0))
        .rounded(px(2.0))
        .bg(if has_unread {
            P::accent()
        } else {
            P::line_strong()
        });
    let well = view()
        .w_full()
        .pl(px(if mobile { 16.0 } else { 12.0 }))
        .child(
            view()
                .w_full()
                .rounded(px(R::MD))
                .bg(move || {
                    if is_selected() {
                        P::surface()
                    } else {
                        P::subtle()
                    }
                })
                .border_1()
                .border_color(P::line())
                .pl(px(8.0))
                .pr(px(10.0))
                .flex_row()
                .items_stretch()
                .gap(px(8.0))
                .child(branch_bar)
                .child(
                    ui_col(4.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .py(px(8.0))
                        .child(rep_hdr)
                        .child(
                            view()
                                .w_full()
                                .max_h(px((rep_lh * rep_max_lines).ceil()))
                                .overflow_hidden()
                                .child(tc(reply_line, rep_sz, P::ink2()).line_height(px(rep_lh))),
                        ),
                ),
        );

    let row_ref = element_ref();
    let row_anch = row_ref;
    let ctx_pop = if let Some((ctx_sig, ctx_anim)) = open_ctx {
        let item_c = item.clone();
        Some(when(
            move || ctx_sig.get() == Some(rid),
            move || {
                desktop_thread_context_menu(
                    store,
                    &row_anch,
                    item_c.clone(),
                    ctx_anim.skip_enter(rid),
                    move || {
                        if ctx_sig.get_untracked() == Some(rid) {
                            ctx_sig.set(None);
                        }
                    },
                )
            },
        ))
    } else {
        None
    };

    let mut card = ui_pressable(&format!("thread-card-{rid}"), move || {
        if let Some((ctx_sig, _)) = open_ctx {
            ctx_sig.set(None);
        }
        on_tap();
    })
    .element_ref(&row_ref)
    .w_full()
    .px(px(if mobile { 14.0 } else { 12.0 }))
    .py(px(if mobile { 12.0 } else { 11.0 }))
    .rounded(px(R::LG))
    .bg(move || {
        if is_selected() {
            P::accent_soft()
        } else {
            P::surface()
        }
    })
    .border_1()
    .border_color(move || {
        if is_selected() || has_unread {
            P::accent_border()
        } else {
            P::line()
        }
    })
    .hover(move |s| {
        s.bg(move || {
            if is_selected() {
                P::accent_soft_hover()
            } else if vp.is_touch {
                P::surface()
            } else {
                row_hover_wash()
            }
        })
    })
    .active(move |s| {
        s.opacity(1.0).bg(move || {
            if is_selected() {
                P::accent_soft_hover()
            } else {
                row_press_wash()
            }
        })
    })
    .on_long_press(move |_: &()| {
        if mobile {
            store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
            store.overlay.set(Some(Ov::ThreadActionSheet(rid)));
        }
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        if let Some((ctx_sig, _)) = open_ctx {
            ctx_sig.set(Some(rid));
        } else {
            store.overlay.set(Some(Ov::ThreadActionSheet(rid)));
        }
    })
    .flex_col()
    .gap(px(9.0))
    .child(ctx_row)
    .child(root_row)
    .child(well)
    .child(ctx_pop);

    if mobile {
        card = card.shadow_2xs();
    }
    card
}

#[allow(clippy::too_many_arguments)]
fn grouped_thread_list(
    store: ClientStore,
    visible: &[ResolvedThreadSummary],
    has_any_items: bool,
    loading: bool,
    mobile: bool,
    master_detail: bool,
    vp: ViewportProfile,
    open_ctx: Option<(Signal<Option<Uuid>>, PopoverAnimGuard<Uuid>)>,
    scroll_ref: Option<ElementRef>,
) -> AnyElement {
    if loading && !has_any_items {
        return scroll()
            .size_full()
            .bounces(false)
            .oarchat_vertical_scroll(mobile || !master_detail)
            .child(triage_loading_skeleton_with_id(
                true,
                "threads-loading-skeleton",
            ))
            .into_element();
    }
    if visible.is_empty() {
        return empty_threads_state(store, has_any_items, mobile).into_element();
    }
    let now = Utc::now();

    let mut stack = ui_col(if mobile { 10.0 } else { 8.0 })
        .test_id(if mobile {
            "threads-mobile-list"
        } else {
            "threads-desktop-list"
        })
        .w_full()
        .px(px(if mobile { 16.0 } else { 12.0 }))
        .pt(px(if mobile { 2.0 } else { 6.0 }))
        .pb(move || {
            px(if mobile && keyboard_height().0 <= 0.5 {
                56.0 + store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 18.0
            } else {
                16.0
            })
        });

    let mut last_group: Option<String> = None;
    for (idx, item) in visible.iter().enumerate() {
        let group = thread_time_group_label(store, item.last_reply_at, now);
        if last_group.as_deref() != Some(group.as_str()) {
            stack = stack.child(
                view()
                    .w_full()
                    .px(px(2.0))
                    .pt(px(if idx == 0 { 2.0 } else { 8.0 }))
                    .child(tsb(group.clone(), T::CAPTION, P::ink3())),
            );
            last_group = Some(group);
        }
        let rid = item.parent.id;
        let cid = item.parent.channel_id;
        let card = render_thread_summary_card(
            store,
            item,
            now,
            master_detail,
            mobile,
            vp,
            open_ctx,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                if master_detail {
                    store.open_thread_in_threads_pane(rid);
                } else {
                    batch(|| {
                        store.select_channel(cid);
                        store.open_thread(rid);
                    });
                }
            },
        );
        stack = stack.child(card);
    }

    let mut sc = scroll()
        .key(if mobile {
            "threads-mobile-scroll"
        } else {
            "threads-desktop-scroll"
        })
        .size_full()
        .bounces(false)
        .oarchat_vertical_scroll(mobile || !master_detail)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(move || {
            vertical_feed_fade(if mobile {
                K_VERTICAL_FEED_FADE_PT
            } else {
                K_COMPACT_VERTICAL_FADE_PT
            })
        });
    if mobile {
        sc = sc.scrollbar_inset(move || {
            bottom_scrollbar_inset(
                crate::workspace_chrome::mobile_floating_dock_scrollbar_inset(store),
            )
        });
    }
    if let Some(sref) = scroll_ref {
        sc = sc.element_ref(&sref);
    }
    sc.child(stack).into_element()
}

fn desktop_empty_detail_placeholder(store: ClientStore) -> View {
    let icon_box = center_v(
        view()
            .w(px(48.0))
            .h(px(48.0))
            .rounded(px(R::LG))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(I::Threads, 22.0, P::ink3()));
    center_v(
        view()
            .test_id("threads-desktop-empty-detail")
            .flex_1()
            .size_full()
            .p(px(32.0)),
    )
    .child(
        ui_col(0.0)
            .max_w(px(300.0))
            .items_center()
            .child(icon_box)
            .child(
                view().pt(px(14.0)).child(
                    tsb(
                        store.tr("threadsSelectPromptTitle"),
                        T::BODY_MOBILE,
                        P::ink(),
                    )
                    .line_height(px(22.0)),
                ),
            )
            .child(
                view().pt(px(4.0)).child(
                    tc(store.tr("threadsSelectPromptHint"), T::SUBHEAD, P::ink3())
                        .line_height(px(20.0)),
                ),
            ),
    )
}

/// Desktop Threads workspace mirroring Flutter `ThreadsPane(mobileTab: false)`:
/// Master-Detail split when wide (`>= 900pt`), single-column fallback when narrow.
pub fn desktop_threads_view(store: ClientStore) -> View {
    let open_ctx: Signal<Option<Uuid>> = signal(None);
    let ctx_anim = PopoverAnimGuard::new(open_ctx);
    let committed_query = signal(store.threads_search_query.get_untracked());
    let auto_selected = signal(false);

    effect(move || {
        if store.threads_search_query.with(String::is_empty)
            && !committed_query.with_untracked(String::is_empty)
        {
            committed_query.set(String::new());
        }
    });

    let all_memo = computed(move || {
        let _loc = store.locale.get();
        Arc::new(collect_all_threads(store))
    });
    let visible_memo = computed(move || {
        let all = all_memo.get();
        let filter = store.threads_filter.get();
        let ch_f = store.threads_channel_filter.get();
        let q = committed_query.get();
        Arc::new(filter_threads(&all, filter, ch_f, &q))
    });

    // Clear stale channel filter & auto-select first thread in Master-Detail mode
    effect(move || {
        let all = all_memo.get();
        if all.is_empty() {
            auto_selected.set(false);
        }
        if let Some(ch_f) = store.threads_channel_filter.get_untracked()
            && !all.iter().any(|t| t.parent.channel_id == ch_f)
        {
            store.threads_channel_filter.set(None);
        }
        let master_detail = !store.viewport_flags_memo.get().is_compact_shell;
        let loading = store.threads_loading.get();
        if master_detail
            && !auto_selected.get_untracked()
            && store.active_thread_root_id.get_untracked().is_none()
            && !loading
        {
            let vis = visible_memo.get();
            if let Some(first) = vis.first() {
                auto_selected.set(true);
                store.open_thread_in_threads_pane(first.parent.id);
            }
        }
    });

    let search_focused = signal(false);
    let search_composing = signal(false);
    let search_box = build_threads_search_box(
        store,
        committed_query,
        false,
        Some((search_focused, search_composing)),
    );

    let master_hdr = dynamic(move || {
        let _loc = store.locale.get();
        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let compact = vf.is_compact_shell;
        let all = all_memo.get();
        let vis = visible_memo.get();
        let unread_cnt = all.iter().filter(|t| t.unread_reply_count > 0).count();
        let can_mark_all = unread_cnt > 0 || all.len() >= 100;
        let marking = store.threads_marking_all_read.get();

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
                .child(tide_icon(I::Threads, 17.0, P::ink2()))
        };
        let title_group = ui_row(7.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                tb(
                    store.tr("threadsTitle"),
                    if compact { 16.0 } else { 15.0 },
                    P::ink(),
                )
                .line_height(px(20.0))
                .min_w(px(0.0))
                .truncate(),
            )
            .child(
                center_v(
                    view()
                        .test_id("threads-header-count")
                        .flex_shrink_0()
                        .min_w(px(20.0))
                        .h(px(20.0))
                        .px(px(7.0))
                        .rounded(px(R::FULL))
                        .bg(P::well()),
                )
                .child(tsb(vis.len().to_string(), T::MICRO, P::ink3()).tabular_nums()),
            );
        let left = ui_row(if compact { 2.0 } else { 8.0 })
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(leading)
            .child(title_group);

        let mut right = ui_row(4.0).flex_shrink_0();
        if can_mark_all {
            right = right.child(oarchat_action_button(
                "threads-mark-all-read",
                Some(I::CheckCircle),
                store.t("threadsMarkAllRead"),
                BVar::Ghost,
                ViewportProfile {
                    is_touch: false,
                    ..vp
                },
                !marking,
                false,
                marking,
                move || {
                    store.overlay.set(Some(Ov::ConfirmMarkAllThreadsRead));
                },
            ));
        }

        let bar = ui_row(if compact { 4.0 } else { 8.0 })
            .test_id("threads-desktop-header")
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
            bar.h(px(52.0)).pl(px(16.0)).pr(px(12.0)).window_drag(true)
        }
    });

    let filter_seg = dynamic(move || {
        let _loc = store.locale.get();
        let all = all_memo.get();
        let unread_cnt = all.iter().filter(|t| t.unread_reply_count > 0).count();
        filter_segmented_control(store, unread_cnt, false)
    });

    let ch_chips = dynamic(move || {
        let _loc = store.locale.get();
        let all = all_memo.get();
        let bar = channel_chips_bar(store, &all, false, 0.0);
        if all
            .iter()
            .map(|t| t.parent.channel_id)
            .collect::<HashSet<_>>()
            .len()
            > 1
        {
            view().w_full().pt(px(8.0)).child(bar)
        } else {
            view()
        }
    });

    let filter_band = ui_col(8.0)
        .w_full()
        .px(px(14.0))
        .py(px(10.0))
        .border_b_1()
        .border_color(P::line())
        .child(filter_seg)
        .child(search_box)
        .child(ch_chips);

    let list_body = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let vp_flags = store.viewport_flags_memo.get();
            let vp = store.viewport.get_untracked();
            let master_detail = !vp_flags.is_compact_shell;
            let all = all_memo.get();
            let vis = visible_memo.get();
            let loading = store.threads_loading.get();
            grouped_thread_list(
                store,
                &vis,
                !all.is_empty(),
                loading,
                false,
                master_detail,
                vp,
                Some((open_ctx, ctx_anim)),
                None,
            )
        }));

    let master_col = ui_col(0.0)
        .test_id("threads-master-column")
        .h_full()
        .bg(move || {
            if store.viewport_flags_memo.get().is_compact_shell {
                P::surface()
            } else {
                P::sheet_bg()
            }
        })
        .child(master_hdr)
        .child(filter_band)
        .child(list_body);

    let is_compact = computed(move || store.viewport_flags_memo.get().is_compact_shell);
    let master_w = computed(move || {
        let w = store.viewport.get().width;
        if w >= 1140.0 {
            380.0
        } else if w >= 900.0 {
            330.0
        } else {
            272.0
        }
    });

    let root = view()
        .test_id("threads-pane-root")
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .bg(P::surface());

    // Keyboard ↑/↓ navigation scoped strictly to the master thread list column (excluding
    // modifier combos) so arrow keys in the right-hand thread detail pane never switch threads
    // and discard unsent reply drafts.
    let split_body = view()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_row()
        .child(
            view()
                .h_full()
                .w(move || {
                    if is_compact.get() {
                        Length::from(relative(1.0))
                    } else {
                        Length::from(px(master_w.get()))
                    }
                })
                .border_r_1()
                .border_color(move || {
                    if is_compact.get() {
                        P::transparent()
                    } else {
                        P::line()
                    }
                })
                .on_key_down(move |ev: &KeyEvent| {
                    if is_compact.get_untracked()
                        || search_focused.get_untracked()
                        || search_composing.get_untracked()
                        || ev.modifiers.cmd
                        || ev.modifiers.ctrl
                        || ev.modifiers.alt
                        || ev.modifiers.shift
                    {
                        return;
                    }
                    if ev.key != "ArrowDown" && ev.key != "ArrowUp" {
                        return;
                    }
                    let vis = visible_memo.get_untracked();
                    if vis.is_empty() {
                        return;
                    }
                    let cur = store.active_thread_root_id.get_untracked();
                    let cur_idx = cur.and_then(|id| vis.iter().position(|t| t.parent.id == id));
                    let next_idx = if ev.key == "ArrowDown" {
                        cur_idx.map_or(0, |i| (i + 1).min(vis.len() - 1))
                    } else {
                        cur_idx.map_or(0, |i| i.saturating_sub(1))
                    };
                    let target = vis[next_idx].parent.id;
                    if Some(target) != cur {
                        store.open_thread_in_threads_pane(target);
                    }
                })
                .child(master_col),
        )
        .child(when(
            move || !is_compact.get(),
            move || {
                view()
                    .test_id("threads-detail-column")
                    .flex_1()
                    .h_full()
                    .min_w(px(0.0))
                    .bg(P::surface())
                    .child(dynamic(move || {
                        let _loc = store.locale.get();
                        if store.active_thread_root_id.get().is_some() {
                            crate::panels::embedded_thread_detail_panel(store)
                        } else {
                            desktop_empty_detail_placeholder(store)
                        }
                    }))
            },
        ));

    root.child(split_body)
}

/// Mobile root Threads tab mirroring Flutter `ThreadsPane(mobileTab: true)`.
pub fn mobile_threads_tab_view(store: ClientStore) -> View {
    let committed_query = signal(store.threads_search_query.get_untracked());
    effect(move || {
        if store.threads_search_query.with(String::is_empty)
            && !committed_query.with_untracked(String::is_empty)
        {
            committed_query.set(String::new());
        }
    });

    let all_memo = computed(move || {
        let _loc = store.locale.get();
        Arc::new(collect_all_threads(store))
    });
    let visible_memo = computed(move || {
        let all = all_memo.get();
        let filter = store.threads_filter.get();
        let ch_f = store.threads_channel_filter.get();
        let q = committed_query.get();
        Arc::new(filter_threads(&all, filter, ch_f, &q))
    });

    let top_hdr = dynamic(move || {
        let _loc = store.locale.get();
        let all = all_memo.get();
        let has_items = !all.is_empty();
        let unread_cnt = all.iter().filter(|t| t.unread_reply_count > 0).count();
        let can_mark_all = unread_cnt > 0 || all.len() >= 100;
        let marking = store.threads_marking_all_read.get();
        let search_open = store.threads_mobile_search_open.get();

        let ttl = tb(store.tr("threadsTitle"), T::DISPLAY, P::ink())
            .min_w(px(0.0))
            .truncate();
        let mut actions = ui_row(8.0).flex_shrink_0();
        if has_items {
            if can_mark_all {
                let pill_vis = ui_row(5.0)
                    .min_h(px(36.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .max_w(px(150.0))
                    .overflow_hidden()
                    .child(tide_icon(I::CheckCircle, 14.0, P::ink2()))
                    .child(
                        tsb(store.tr("threadsMarkAllRead"), 12.0, P::ink2())
                            .min_w(px(0.0))
                            .truncate(),
                    );
                let mark_btn = center_v(
                    ui_pressable("threads-mark-all-read", move || {
                        if !marking {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            store.overlay.set(Some(Ov::ConfirmMarkAllThreadsRead));
                        }
                    })
                    .flex_shrink_0()
                    .min_h(px(44.0))
                    .rounded(px(R::FULL))
                    .opacity(if marking { 0.5 } else { 1.0 }),
                )
                .child(pill_vis);
                actions = actions.child(mark_btn);
            }
            let srch_btn = center_v(with_icon_btn_feedback_store(
                ui_pressable("threads-mobile-search-toggle", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    let next = !store.threads_mobile_search_open.get_untracked();
                    store.threads_mobile_search_open.set(next);
                    if !next {
                        store.threads_search_query.set(String::new());
                        committed_query.set(String::new());
                    }
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border_1()
                .border_color(if search_open {
                    P::accent_border()
                } else {
                    P::line()
                }),
                store,
            ))
            .tooltip(oarchat_tooltip(store.t("threadsSearchHint")))
            .child(tide_icon(
                if search_open { I::Close } else { I::Search },
                18.0,
                if search_open { P::accent() } else { P::ink2() },
            ));
            actions = actions.child(srch_btn);
        }

        view()
            .test_id("mobile-threads-header")
            .w_full()
            .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
            .pt(move || {
                let t = store.viewport_chrome_memo.get().safe_top;
                px(if t > 0.0 { t + 6.0 } else { 16.0 })
            })
            .pb(px(10.0))
            .child(
                ui_row(8.0)
                    .w_full()
                    .min_h(px(K_MOBILE_TOP_BAR_HEIGHT))
                    .justify_between()
                    .overflow_hidden()
                    .child(
                        ui_row(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .child(ttl)
                            .child(crate::workspace_chrome::render_header_connection_pill(
                                store,
                                "mobile-threads-connection-pill",
                                false,
                            )),
                    )
                    .child(actions),
            )
    });

    let search_slot = when(
        move || store.threads_mobile_search_open.get() && !all_memo.with(|a| a.is_empty()),
        move || {
            view()
                .w_full()
                .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
                .pb(px(10.0))
                .child(build_threads_search_box(store, committed_query, true, None))
        },
    );

    let seg_slot = dynamic(move || {
        let _loc = store.locale.get();
        let all = all_memo.get();
        if all.is_empty() {
            return view();
        }
        let unread_cnt = all.iter().filter(|t| t.unread_reply_count > 0).count();
        view()
            .w_full()
            .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
            .pb(px(8.0))
            .child(filter_segmented_control(store, unread_cnt, true))
    });

    let chips_slot = dynamic(move || {
        let _loc = store.locale.get();
        let all = all_memo.get();
        if all.is_empty() {
            return view();
        }
        let bar = channel_chips_bar(store, &all, true, 16.0);
        if all
            .iter()
            .map(|t| t.parent.channel_id)
            .collect::<HashSet<_>>()
            .len()
            > 1
        {
            view().w_full().pb(px(4.0)).child(bar)
        } else {
            view()
        }
    });

    let threads_scroll_ref = element_ref();
    crate::workspace_chrome::bind_mobile_tab_scroll_top(store, 2, threads_scroll_ref);
    let body = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .pl(move || px(store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(store.viewport_chrome_memo.get().safe_right))
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let _vp_flags = store.viewport_flags_memo.get();
            let vp = store.viewport.get_untracked();
            let all = all_memo.get();
            let vis = visible_memo.get();
            let loading = store.threads_loading.get();
            grouped_thread_list(
                store,
                &vis,
                !all.is_empty(),
                loading,
                true,
                false,
                vp,
                None,
                Some(threads_scroll_ref),
            )
        }));

    view()
        .test_id("mobile-threads-tab-view")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(top_hdr)
        .child(search_slot)
        .child(seg_slot)
        .child(chips_slot)
        .child(body)
}
