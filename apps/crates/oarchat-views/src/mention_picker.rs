//! Unified Quiet Precision v5.0 (Tide Slate) Searchable `@` Mention Picker.
//!
//! - **Desktop (`>= 900pt`)**: 356pt ceramic floating popover anchored above the composer
//!   with embedded search input (bidirectional with inline `@query`), Mandarin Pinyin /
//!   initials / role / email ranking, `All / Online` micro-filter, full scrollable roster,
//!   outside-channel grouping, serene empty state, and `↑↓ · ↵ · Esc` keyboard footer.
//! - **Mobile (`< 900pt`)**: Touch-native `OarChatModalSheet` bottom sheet when tapping `@`
//!   (44pt search capsule, 54pt touch rows, `All / Online` pills, optional multi-select mode
//!   with selected chips tray + single primary Tide Slate insert CTA) plus a compact inline
//!   quick-strip when typing `@` directly in the keyboard with one-tap expand to full sheet.

use crate::composer::{
    MentionChoice, apply_mention_choices, escape_markdown_mention_label, wrap_idx,
};
use crate::state::{ActiveOverlay, ClientStore, MemberItem};
use nsh_core::element::{LinkedSignal, input};
use nsh_core::geometry::relative;
use nsh_core::prelude::*;
use oarchat_theme::TideRadius as R;
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_modal_sheet,
    enter_popover, fade_backdrop, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
};
use std::collections::HashSet;
use std::rc::Rc;
use uuid::Uuid;

pub const MENTION_ALL_KEY: &str = "__all__";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionEntry {
    pub choice: MentionChoice,
    pub is_me: bool,
    pub is_online: bool,
    pub email: String,
    pub pinyin_match: Option<String>,
    pub outside_channel: bool,
}

impl MentionEntry {
    pub fn key(&self) -> String {
        match &self.choice {
            MentionChoice::BroadcastAll { .. } => MENTION_ALL_KEY.to_string(),
            MentionChoice::Member { id, .. } => id.to_string(),
        }
    }
    pub fn display_label(&self) -> &str {
        match &self.choice {
            MentionChoice::BroadcastAll { label, .. } => label.as_str(),
            MentionChoice::Member { display_name, .. } => display_name.as_str(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionQueryResult {
    pub total_channel_members: usize,
    pub online_channel_members: usize,
    pub broadcast_all: Option<MentionEntry>,
    pub in_channel: Vec<MentionEntry>,
    pub outside_channel: Vec<MentionEntry>,
    pub flat: Vec<MentionEntry>,
}

impl MentionQueryResult {
    pub fn is_empty(&self) -> bool {
        self.flat.is_empty()
    }
    pub fn choices_only(&self) -> Vec<MentionChoice> {
        self.flat.iter().map(|e| e.choice.clone()).collect()
    }
    pub fn broadcast_before_channel(&self) -> bool {
        self.broadcast_all.is_some()
            && self
                .flat
                .first()
                .is_some_and(|e| matches!(e.choice, MentionChoice::BroadcastAll { .. }))
    }
}

fn format_member_status(m: &MemberItem) -> Option<String> {
    m.active_status().map(|(em, tx)| {
        if !em.is_empty() && !tx.is_empty() {
            format!("{em} {tx}")
        } else if !em.is_empty() {
            em
        } else {
            tx
        }
    })
}

fn score_member(
    m: &MemberItem,
    ql: &str,
    in_channel: bool,
    online: bool,
) -> Option<(u16, Option<String>)> {
    if ql.is_empty() {
        return in_channel.then_some((100 + u16::from(online) * 10, None));
    }
    let nl = m.display_name.to_lowercase();
    let tl = m.title.to_lowercase();
    let el = m.email.to_lowercase();
    let (base, py_hit): (u16, Option<String>) = if nl.starts_with(ql) {
        (120, None)
    } else if nl.contains(ql) {
        (105, None)
    } else if let Some((rank, full_py)) = oarchat_i18n::pinyin::match_pinyin(&m.display_name, ql) {
        (rank as u16, Some(full_py))
    } else if tl.starts_with(ql) {
        (80, None)
    } else if tl.contains(ql) {
        (76, None)
    } else if let Some((rank, _)) = oarchat_i18n::pinyin::match_pinyin(&m.title, ql) {
        ((rank.saturating_sub(18)) as u16, None)
    } else if el.contains(ql) {
        (70, None)
    } else {
        return None;
    };
    let bonus = u16::from(in_channel) * 20 + u16::from(online) * 6;
    Some((base + bonus, py_hit))
}

/// Resolves the target channel ID for mention scoping: when replying inside a
/// Thread (including from `RailView::Threads` where `active_channel_id` points
/// elsewhere), uses the active thread root's `channel_id` rather than
/// `active_channel_id` (S5A2-1).
pub(crate) fn resolve_mention_channel_id(store: ClientStore, for_thread: bool) -> Uuid {
    if for_thread && let Some(root_id) = store.active_thread_root_id.get() {
        if let Some(cid) = store
            .threads_list
            .with(|list| list.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
        {
            return cid;
        }
        if let Some(cid) = store
            .messages
            .with(|list| list.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
        {
            return cid;
        }
        for sig in [
            store.mentions_list,
            store.saved_items,
            store.later_items,
            store.pinned_items,
        ] {
            if let Some(cid) =
                sig.with(|list| list.iter().find(|m| m.id == root_id).map(|m| m.channel_id))
            {
                return cid;
            }
        }
    }
    store.active_channel_id.get()
}

/// Collects ranked, grouped mention matches supporting Chinese names, Mandarin Pinyin
/// full spellings & initials (e.g. `xxf`, `gt`), role titles, emails, online filtering,
/// and non-channel workspace member discovery.
pub fn collect_mention_results(
    store: ClientStore,
    raw_query: &str,
    online_only: bool,
) -> MentionQueryResult {
    collect_mention_results_for_target(store, raw_query, online_only, false)
}

pub fn collect_mention_results_for_target(
    store: ClientStore,
    raw_query: &str,
    online_only: bool,
    for_thread: bool,
) -> MentionQueryResult {
    let ch_id = resolve_mention_channel_id(store, for_thread);
    collect_mention_results_for_channel(store, raw_query, online_only, ch_id)
}

pub fn collect_mention_results_for_channel(
    store: ClientStore,
    raw_query: &str,
    online_only: bool,
    ch_id: Uuid,
) -> MentionQueryResult {
    let ql = raw_query.trim().to_lowercase();
    let (is_dm, is_group_dm, is_private, participant_ids): (bool, bool, bool, HashSet<Uuid>) =
        store.channels.with(|list| {
            list.iter()
                .find(|c| c.id == ch_id)
                .map(|ch| {
                    let dm = ch.kind == "dm" || ch.kind == "direct";
                    let group = ch.is_group_direct();
                    let priv_ch = ch.kind == "private";
                    let ids: HashSet<Uuid> = ch.participants.iter().map(|p| p.id).collect();
                    (dm, group, priv_ch, ids)
                })
                .unwrap_or_else(|| (false, false, false, HashSet::new()))
        });

    let me_id = store.effective_current_user_id();
    let is_scoped_channel = is_dm || is_private || !participant_ids.is_empty();

    let mut total_channel_members = 0usize;
    let mut online_channel_members = 0usize;
    let mut in_scored: Vec<(u16, String, MentionEntry)> = Vec::new();
    let mut out_scored: Vec<(u16, String, MentionEntry)> = Vec::new();

    store.members.with(|list| {
        store.online_user_ids.with(|on| {
            for m in list.iter().filter(|m| !m.deactivated) {
                let in_ch = if is_scoped_channel {
                    !participant_ids.is_empty() && participant_ids.contains(&m.id)
                } else {
                    // Public channel without an explicit participant roster: regular
                    // workspace members are in-channel; channel-scoped Guests are never
                    // classified as "In this channel" unless explicitly listed.
                    !m.role.eq_ignore_ascii_case("guest")
                };
                let is_online = on.contains(&m.id);
                if in_ch {
                    total_channel_members += 1;
                    if is_online {
                        online_channel_members += 1;
                    }
                }
                if online_only && !is_online {
                    continue;
                }
                let Some((score, py_hit)) = score_member(m, &ql, in_ch, is_online) else {
                    continue;
                };
                let entry = MentionEntry {
                    choice: MentionChoice::Member {
                        id: m.id,
                        display_name: m.display_name.clone(),
                        title: m.title.clone(),
                        status_label: format_member_status(m),
                        avatar_url: m.avatar_url.clone(),
                    },
                    is_me: me_id == Some(m.id),
                    is_online,
                    email: m.email.clone(),
                    pinyin_match: py_hit,
                    outside_channel: !in_ch,
                };
                let sort_name = m.display_name.to_lowercase();
                if in_ch {
                    in_scored.push((score, sort_name, entry));
                } else {
                    out_scored.push((score, sort_name, entry));
                }
            }
        });
    });

    let cmp = |a: &(u16, String, MentionEntry), b: &(u16, String, MentionEntry)| {
        b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
    };
    in_scored.sort_by(cmp);
    out_scored.sort_by(cmp);

    let in_channel: Vec<MentionEntry> = in_scored.into_iter().map(|(_, _, e)| e).collect();
    let outside_channel: Vec<MentionEntry> = out_scored.into_iter().map(|(_, _, e)| e).collect();

    const BROADCAST_ALIASES: [&str; 5] = ["all", "everyone", "channel", "suoyouren", "syr"];
    let allow_broadcast = !is_dm || is_group_dm;
    let mut is_exact_broadcast = false;
    let broadcast_all = if allow_broadcast && !online_only {
        let lbl = store.tr("mentionAllLabel");
        let lbl_low = lbl.to_lowercase();
        is_exact_broadcast =
            !ql.is_empty() && (BROADCAST_ALIASES.iter().any(|&a| a == ql) || lbl_low == ql);
        let all_match = ql.is_empty()
            || BROADCAST_ALIASES.iter().any(|a| a.starts_with(&ql))
            || lbl_low.starts_with(&ql)
            || oarchat_i18n::pinyin::match_pinyin(&lbl, &ql).is_some_and(|(rank, _)| rank >= 94);
        if all_match {
            let sub = if is_group_dm {
                store.tr("mentionAllGroupSubtitle")
            } else if total_channel_members > 0 {
                store.tr_args(
                    "mentionAllCountSubtitle",
                    &[("count", &total_channel_members.to_string())],
                )
            } else {
                store.tr("mentionAllSubtitle")
            };
            Some(MentionEntry {
                choice: MentionChoice::BroadcastAll {
                    label: lbl,
                    subtitle: sub,
                },
                is_me: false,
                is_online: true,
                email: String::new(),
                pinyin_match: None,
                outside_channel: false,
            })
        } else {
            None
        }
    } else {
        None
    };

    let has_direct_channel_match = !ql.is_empty()
        && in_channel.iter().any(|e| {
            let name = e.display_label();
            name.to_lowercase().starts_with(&ql)
                || oarchat_i18n::pinyin::match_pinyin(name, &ql).is_some_and(|(rank, _)| rank >= 94)
        });
    let demote_broadcast = !ql.is_empty() && !is_exact_broadcast && has_direct_channel_match;

    let mut flat = Vec::with_capacity(
        usize::from(broadcast_all.is_some()) + in_channel.len() + outside_channel.len(),
    );
    if demote_broadcast {
        flat.extend(in_channel.iter().cloned());
        if let Some(ref b) = broadcast_all {
            flat.push(b.clone());
        }
    } else {
        if let Some(ref b) = broadcast_all {
            flat.push(b.clone());
        }
        flat.extend(in_channel.iter().cloned());
    }
    flat.extend(outside_channel.iter().cloned());

    MentionQueryResult {
        total_channel_members,
        online_channel_members,
        broadcast_all,
        in_channel,
        outside_channel,
        flat,
    }
}

/// Applies one or more mention choices to either the Main Composer or Thread Reply Composer.
pub fn apply_mention_choices_to_target(
    store: ClientStore,
    choices: &[MentionChoice],
    for_thread: bool,
) {
    if choices.is_empty() {
        return;
    }
    if !for_thread {
        apply_mention_choices(store, choices);
        return;
    }
    store.trigger_haptic(nsh_core::Haptic::Selection);
    if crate::composer_editor::try_apply_thread_mentions_at_caret(store.thread_reply_draft, choices)
    {
        return;
    }
    let mut cur = store.thread_reply_draft.get_untracked();
    let end_u16 = cur.encode_utf16().count();
    let mut tokens = Vec::with_capacity(choices.len());
    for ch in choices {
        let lbl = match ch {
            MentionChoice::BroadcastAll { label, .. } => label.as_str(),
            MentionChoice::Member { display_name, .. } => display_name.as_str(),
        };
        tokens.push(format!("@{}", escape_markdown_mention_label(lbl)));
    }
    let joined = format!("{} ", tokens.join(" "));
    if let Some((at, caret_b, _)) =
        crate::composer::active_mention_query_at_caret(&cur, (end_u16, end_u16))
    {
        cur = format!("{}{joined}{}", &cur[..at], &cur[caret_b..]);
    } else {
        let needs_sp = cur
            .chars()
            .next_back()
            .is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[' | ',' | '\u{FF0C}'));
        if needs_sp {
            cur.push(' ');
        }
        cur.push_str(&joined);
    }
    store.thread_reply_draft.set(cur);
}

pub fn open_mobile_mention_sheet(store: ClientStore, for_thread: bool, initial_query: String) {
    batch(|| {
        store.composer_emoji_open.set(false);
        store.thread_emoji_open.set(false);
        store.dismiss_anchored_reaction_picker();
        store.composer_plus_menu_open.set(false);
        store.composer_mention_manual_open.set(false);
        store.thread_mention_manual_open.set(false);
        store.mention_picker_for_thread.set(for_thread);
        store.mention_picker_query.set(initial_query);
        store.mention_picker_online_only.set(false);
        store.mention_picker_multi_select.set(false);
        store.mention_picker_selected_ids.set(Vec::new());
        store.overlay.set(Some(ActiveOverlay::MentionPicker));
    });
}

#[derive(Clone, Copy)]
pub struct DesktopMentionIds {
    pub popup_id: &'static str,
    pub all_id: &'static str,
    pub member_prefix: &'static str,
    pub max_width: f32,
}

impl DesktopMentionIds {
    pub const MAIN: Self = Self {
        popup_id: "composer-mention-popup",
        all_id: "mention-pick-all",
        member_prefix: "mention-pick-",
        max_width: 356.0,
    };
    pub const COMPACT: Self = Self {
        popup_id: "compact-mention-popup",
        all_id: "compact-mention-pick-all",
        member_prefix: "compact-mention-pick-",
        max_width: 320.0,
    };
}

fn section_header_row(label: String, count: usize) -> View {
    ui_row(6.0)
        .w_full()
        .px(px(8.0))
        .pt(px(7.0))
        .pb(px(3.0))
        .justify_between()
        .child(ui_txt(label, 11.0, FontWeight::SEMIBOLD, P::ink3()))
        .child(ui_txt(count.to_string(), 11.0, FontWeight::MEDIUM, P::ink3()).tabular_nums())
}

fn broadcast_icon_tile(sz: f32, radius: f32, icon_sz: f32) -> View {
    view()
        .flex_shrink_0()
        .w(px(sz))
        .h(px(sz))
        .rounded(px(radius))
        .bg(P::accent_soft())
        .border_1()
        .border_color(P::accent_border())
        .items_center()
        .justify_center()
        .child(tide_icon(I::Users, icon_sz, P::accent()))
}

/// Renders the Quiet Precision v5.0 Desktop Searchable Mention Popover (anchored above composer).
#[allow(clippy::too_many_arguments)]
pub fn desktop_mention_popover_surface(
    store: ClientStore,
    profile: ViewportProfile,
    ids: DesktopMentionIds,
    for_thread: bool,
    query_sig: Signal<String>,
    online_only_sig: Signal<bool>,
    sel_idx: LinkedSignal<usize>,
    on_pick: Rc<dyn Fn(&MentionChoice)>,
    on_dismiss: Rc<dyn Fn()>,
) -> View {
    let w = ids.max_width.min((profile.width - 24.0).max(256.0));
    let touch = profile.is_touch;
    let res_memo = computed(move || {
        let q = query_sig.get();
        let online_only = online_only_sig.get();
        collect_mention_results_for_target(store, &q, online_only, for_thread)
    });

    // Header: title + count pill + All / Online micro-filter
    let count_badge = view()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .child(
            ui_txt(
                move || {
                    let q_nonempty = query_sig.with(|q| !q.trim().is_empty());
                    res_memo.with(|r| {
                        if q_nonempty {
                            store.tr_args(
                                "mentionPickerMatchCount",
                                &[("count", &r.flat.len().to_string())],
                            )
                        } else {
                            store.tr_args(
                                "mentionPickerCountMembers",
                                &[("count", &r.total_channel_members.to_string())],
                            )
                        }
                    })
                },
                11.0,
                FontWeight::MEDIUM,
                P::ink3(),
            )
            .tabular_nums(),
        );

    let filter_btn = |tid: &'static str, key: &'static str, target_online: bool| {
        ui_pressable(tid, move || {
            online_only_sig.set(target_online);
            sel_idx.set(0);
        })
        .px(px(7.0))
        .py(px(2.5))
        .rounded(px(5.0))
        .bg(move || {
            [P::transparent(), P::surface()][(online_only_sig.get() == target_online) as usize]
        })
        .items_center()
        .justify_center()
        .child(
            ui_txt(move || store.t(key), 11.0, FontWeight::MEDIUM, P::ink3()).text_color(
                move || [P::ink3(), P::ink()][(online_only_sig.get() == target_online) as usize],
            ),
        )
    };
    let filter_group = ui_row(1.0)
        .p(px(2.0))
        .rounded(px(7.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(filter_btn(
            "mention-filter-all",
            "mentionPickerFilterAll",
            false,
        ))
        .child(filter_btn(
            "mention-filter-online",
            "mentionPickerFilterOnline",
            true,
        ));

    let hdr = ui_row(8.0)
        .w_full()
        .px(px(12.0))
        .pt(px(10.0))
        .pb(px(7.0))
        .justify_between()
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .child(ui_txt(
                    move || store.t("mentionMember"),
                    12.0,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(count_badge),
        )
        .child(filter_group);

    // Embedded Search Box with full keyboard navigation (↑ / ↓ / Enter / Tab / Esc)
    let search_comp = signal(false);
    let pick_for_submit = on_pick.clone();
    let confirm_top = Rc::new(move || {
        if search_comp.get_untracked() {
            return;
        }
        let chosen = res_memo.with_untracked(|r| {
            if r.flat.is_empty() {
                None
            } else {
                let i = sel_idx.get_untracked().min(r.flat.len() - 1);
                Some(r.flat[i].choice.clone())
            }
        });
        if let Some(ch) = chosen {
            sel_idx.set(0);
            pick_for_submit(&ch);
        }
    });
    let confirm_submit = confirm_top.clone();
    let confirm_tab = confirm_top;
    let dismiss_key = on_dismiss.clone();
    let search_in = input()
        .test_id("mention-search-input")
        .auto_correct(false)
        .flex_1()
        .min_w(px(0.0))
        .h(px(30.0))
        .bg(P::transparent())
        .text_color(P::ink())
        .text_size(px(13.0))
        .value(move || query_sig.get())
        .placeholder(move || store.t("mentionPickerSearchPlaceholder").to_string())
        .on_composition_change(move |c: &Composition| search_comp.set(c.composing))
        .on_change(move |v: &str| {
            query_sig.set(v.to_string());
            sel_idx.set(0);
        })
        .on_submit(move |_: &str| confirm_submit())
        .on_key_down(move |ev: &KeyEvent| {
            if search_comp.get_untracked() {
                return;
            }
            match ev.key.as_str() {
                "ArrowDown" => {
                    let len = res_memo.with_untracked(|r| r.flat.len());
                    if len > 0 {
                        sel_idx.set(wrap_idx(sel_idx.get_untracked(), len, 1));
                    }
                }
                "ArrowUp" => {
                    let len = res_memo.with_untracked(|r| r.flat.len());
                    if len > 0 {
                        sel_idx.set(wrap_idx(sel_idx.get_untracked(), len, -1));
                    }
                }
                "Tab" => confirm_tab(),
                "Escape" => {
                    store.mark_escape_consumed();
                    dismiss_key();
                }
                _ => {}
            }
        });

    let clr_btn = when(
        move || !query_sig.get().is_empty(),
        move || {
            ui_pressable("mention-search-clear", move || {
                query_sig.set(String::new());
                sel_idx.set(0);
            })
            .w(px(22.0))
            .h(px(22.0))
            .rounded(px(R::XS))
            .hover(|st| st.bg(P::well()))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 13.0, P::ink3()))
        },
    );

    let search_wrap = view().w_full().px(px(10.0)).pb(px(8.0)).child(
        ui_row(7.0)
            .w_full()
            .h(px(34.0))
            .pl(px(10.0))
            .pr(px(6.0))
            .rounded(px(9.0))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .focus_within(|st| st.bg(P::surface()).border_color(P::accent_border()))
            .child(
                view()
                    .flex_shrink_0()
                    .child(tide_icon(I::Search, 14.0, P::ink3())),
            )
            .child(search_in)
            .child(clr_btn),
    );

    // Scrollable grouped rows
    let pick_list = on_pick;
    let body = view().w_full().child(dynamic(move || {
        let res = res_memo.get();
        if res.is_empty() {
            let empty_icon = view()
                .w(px(36.0))
                .h(px(36.0))
                .rounded(px(10.0))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .items_center()
                .justify_center()
                .child(tide_icon(I::Search, 16.0, P::ink3()));
            let reset_btn = ui_pressable("mention-empty-reset", move || {
                batch(|| {
                    query_sig.set(String::new());
                    online_only_sig.set(false);
                    sel_idx.set(0);
                });
            })
            .mt(px(4.0))
            .px(px(12.0))
            .py(px(5.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .hover(|st| st.bg(P::subtle()))
            .items_center()
            .justify_center()
            .child(ui_txt(
                move || store.t("mentionSearchClear"),
                12.0,
                FontWeight::MEDIUM,
                P::ink2(),
            ));
            return ui_col(6.0)
                .key("mention-desktop-empty")
                .w_full()
                .py(px(24.0))
                .px(px(16.0))
                .items_center()
                .justify_center()
                .child(empty_icon)
                .child(ui_txt(
                    move || store.t("mentionSearchEmpty"),
                    13.0,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                ))
                .child(
                    text(move || store.t("mentionPickerEmptySub"))
                        .text_size(px(11.0))
                        .text_color(P::ink3())
                        .text_center(),
                )
                .child(reset_btn);
        }

        let tot = res.flat.len();
        let mut flat_idx = 0usize;
        let mut col = ui_col(2.0).w_full().px(px(6.0)).pb(px(6.0));

        let build_row = |idx: usize,
                         entry: &MentionEntry,
                         pick_cb: Rc<dyn Fn(&MentionChoice)>|
         -> View {
            let choice = entry.choice.clone();
            let row_key = format!("mention-row-{}", entry.key());
            let tid = match &choice {
                MentionChoice::BroadcastAll { .. } => ids.all_id.to_string(),
                MentionChoice::Member { id, .. } => format!("{}{id}", ids.member_prefix),
            };
            let is_sel = move || sel_idx.get().min(tot.saturating_sub(1)) == idx;
            let enter_badge = when(is_sel, move || {
                view()
                    .flex_shrink_0()
                    .w(px(20.0))
                    .h(px(18.0))
                    .rounded(px(5.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::CornerDownLeft, 10.5, P::ink3()))
            });

            let (lead, mid, trail_extra) = match &choice {
                MentionChoice::BroadcastAll { label, subtitle } => {
                    let mid = ui_col(1.5)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(format!("@{label}"), 13.0, FontWeight::SEMIBOLD, P::accent())
                                .truncate(),
                        )
                        .child(
                            text(subtitle.clone())
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(P::ink3()),
                        );
                    (broadcast_icon_tile(30.0, R::SM, 15.0), mid, view())
                }
                MentionChoice::Member {
                    id,
                    display_name,
                    title,
                    status_label,
                    avatar_url,
                } => {
                    let av = view().flex_shrink_0().child(crate::state::reactive_avatar(
                        store,
                        display_name,
                        avatar_url.as_deref(),
                        30.0,
                        false,
                        Some(*id),
                    ));
                    let mut top_row = ui_row(5.0).w_full().child(
                        ui_txt(display_name.clone(), 13.0, FontWeight::SEMIBOLD, P::ink())
                            .truncate(),
                    );
                    if !title.trim().is_empty() {
                        top_row = top_row.child(
                            view()
                                .flex_shrink_0()
                                .max_w(px(108.0))
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line())
                                .child(
                                    ui_txt(title.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                        .truncate(),
                                ),
                        );
                    }
                    let sub_text = if entry.outside_channel {
                        Some(store.tr("mentionPickerOutsideSub"))
                    } else if let Some(ref py) = entry.pinyin_match {
                        Some(store.tr_args("mentionPickerPinyinHint", &[("pinyin", py)]))
                    } else if let Some(st) = status_label {
                        Some(st.clone())
                    } else if !entry.email.is_empty() {
                        Some(entry.email.clone())
                    } else {
                        None
                    };
                    let mut mid = ui_col(1.5).flex_1().min_w(px(0.0)).child(top_row);
                    if let Some(sub) = sub_text {
                        mid = mid.child(
                            text(sub)
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(P::ink3()),
                        );
                    }
                    let extra = if entry.outside_channel {
                        view()
                            .flex_shrink_0()
                            .px(px(6.0))
                            .py(px(1.5))
                            .rounded(px(5.0))
                            .bg(P::well())
                            .child(ui_txt(
                                move || store.t("mentionPickerOutsideBadge"),
                                11.0,
                                FontWeight::MEDIUM,
                                P::ink3(),
                            ))
                    } else if entry.is_me {
                        view().flex_shrink_0().child(ui_txt(
                            move || store.t("mentionSelfTag"),
                            11.0,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        ))
                    } else {
                        view()
                    };
                    (av, mid, extra)
                }
            };

            ui_pressable(&tid, move || {
                sel_idx.set(0);
                pick_cb(&choice);
            })
            .key(row_key)
            .w_full()
            .min_h(px([44.0, 48.0][touch as usize]))
            .px(px(8.0))
            .py(px(6.0))
            .rounded(px(R::SM))
            .bg(move || [P::transparent(), P::subtle()][is_sel() as usize])
            .hover(|st| st.bg(P::subtle()))
            .flex_row()
            .items_center()
            .gap(px(9.0))
            .on_mouse_enter(move |_: &MouseEvent| {
                if sel_idx.get_untracked() != idx {
                    sel_idx.set(idx);
                }
            })
            .child(lead)
            .child(mid)
            .child(
                ui_row(5.0)
                    .flex_shrink_0()
                    .child(trail_extra)
                    .child(enter_badge),
            )
        };

        let broadcast_first = res.broadcast_before_channel();
        if broadcast_first && let Some(ref b) = res.broadcast_all {
            col = col.child(build_row(flat_idx, b, pick_list.clone()));
            flat_idx += 1;
        }
        if !res.in_channel.is_empty() {
            col = col.child(
                section_header_row(
                    store.tr("mentionPickerSectionChannel"),
                    res.in_channel.len(),
                )
                .key("mention-sec-channel"),
            );
            for entry in &res.in_channel {
                col = col.child(build_row(flat_idx, entry, pick_list.clone()));
                flat_idx += 1;
            }
        }
        if !broadcast_first && let Some(ref b) = res.broadcast_all {
            col = col.child(build_row(flat_idx, b, pick_list.clone()));
            flat_idx += 1;
        }
        if !res.outside_channel.is_empty() {
            col = col.child(
                section_header_row(
                    store.tr("mentionPickerSectionWorkspace"),
                    res.outside_channel.len(),
                )
                .key("mention-sec-workspace"),
            );
            for entry in &res.outside_channel {
                col = col.child(build_row(flat_idx, entry, pick_list.clone()));
                flat_idx += 1;
            }
        }

        view().key("mention-desktop-list").w_full().child(
            scroll()
                .w_full()
                .max_h(px(268.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(col),
        )
    }));

    let footer = view()
        .w_full()
        .px(px(12.0))
        .py(px(7.0))
        .bg(P::sheet_bg())
        .border_t_1()
        .border_color(P::line())
        .child(ui_txt(
            move || store.t("mentionPickerFooterKeys"),
            11.0,
            FontWeight::MEDIUM,
            P::ink3(),
        ));

    let pop = view()
        .test_id(ids.popup_id)
        .w(px(w))
        .rounded(px(13.0))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .child(hdr)
        .child(search_wrap)
        .child(body)
        .child(footer);

    enter_popover(pop, profile.reduce_motion)
}

/// Renders the compact docked Mobile Inline Quick Strip when the user types `@` directly
/// in the mobile keyboard, with a one-tap button to expand the full searchable bottom sheet.
#[allow(clippy::too_many_arguments)]
pub fn mobile_inline_mention_strip(
    store: ClientStore,
    profile: ViewportProfile,
    ids: DesktopMentionIds,
    query_memo: Memo<Option<(String, MentionQueryResult)>>,
    for_thread: bool,
    on_pick: Rc<dyn Fn(&MentionChoice)>,
    on_expand: Rc<dyn Fn(String)>,
) -> View {
    let w = (profile.width - 20.0).clamp(240.0, 380.0);
    let inner = view().w_full().child(dynamic(move || {
        let Some((q, res)) = query_memo.get() else {
            return view().key("mention-inline-empty");
        };
        if res.is_empty() {
            return view().key("mention-inline-empty");
        }
        let q_expand = q.clone();
        let expand_cb = on_expand.clone();
        let expand_pill = view()
            .px(px(9.0))
            .py(px(5.0))
            .rounded(px(R::FULL))
            .bg(P::accent_soft())
            .border_1()
            .border_color(P::accent_border())
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tide_icon(I::Search, 11.5, P::accent()))
            .child(ui_txt(
                move || store.t("mentionPickerExpandSearch"),
                11.0,
                FontWeight::SEMIBOLD,
                P::accent(),
            ));
        let expand_btn = ui_pressable("mention-inline-expand", move || {
            expand_cb(q_expand.clone());
        })
        .min_h(px(44.0))
        .min_w(px(44.0))
        .items_center()
        .justify_center()
        .child(expand_pill);

        let status_txt = if q.trim().is_empty() {
            store.tr_args(
                "mentionPickerCountMembers",
                &[("count", &res.total_channel_members.to_string())],
            )
        } else {
            store.tr_args(
                "mentionPickerMatchCount",
                &[("count", &res.flat.len().to_string())],
            )
        };
        let hdr = ui_row(8.0)
            .w_full()
            .px(px(10.0))
            .py(px(2.0))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .overflow_hidden()
            .child(
                ui_txt(status_txt, 11.0, FontWeight::MEDIUM, P::ink3())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(expand_btn);

        let mut rows = ui_col(2.0).w_full().p(px(5.0));
        for entry in res.flat.iter().take(5) {
            let choice = entry.choice.clone();
            let row_key = format!("mention-inline-row-{}", entry.key());
            let pick_cb = on_pick.clone();
            let tid = match &choice {
                MentionChoice::BroadcastAll { .. } => ids.all_id.to_string(),
                MentionChoice::Member { id, .. } => format!("{}{id}", ids.member_prefix),
            };
            let (lead, mid) = match &choice {
                MentionChoice::BroadcastAll { label, subtitle } => (
                    broadcast_icon_tile(28.0, R::SM, 14.0),
                    ui_col(1.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(format!("@{label}"), 13.0, FontWeight::SEMIBOLD, P::accent())
                                .truncate(),
                        )
                        .child(
                            text(subtitle.clone())
                                .truncate()
                                .text_size(px(11.0))
                                .text_color(P::ink3()),
                        ),
                ),
                MentionChoice::Member {
                    id,
                    display_name,
                    title,
                    avatar_url,
                    ..
                } => {
                    let av = view().flex_shrink_0().child(crate::state::reactive_avatar(
                        store,
                        display_name,
                        avatar_url.as_deref(),
                        28.0,
                        false,
                        Some(*id),
                    ));
                    let mut top = ui_row(5.0).child(
                        ui_txt(display_name.clone(), 13.0, FontWeight::SEMIBOLD, P::ink())
                            .truncate(),
                    );
                    if !title.trim().is_empty() {
                        top = top.child(
                            view()
                                .flex_shrink_0()
                                .max_w(px(96.0))
                                .px(px(5.0))
                                .py(px(1.0))
                                .rounded(px(4.0))
                                .bg(P::subtle())
                                .child(
                                    ui_txt(title.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                        .truncate(),
                                ),
                        );
                    }
                    (av, ui_col(1.0).flex_1().min_w(px(0.0)).child(top))
                }
            };
            rows = rows.child(
                ui_pressable(&tid, move || {
                    let _ = for_thread;
                    pick_cb(&choice);
                })
                .key(row_key)
                .w_full()
                .min_h(px(44.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(R::SM))
                .hover(|st| st.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(9.0))
                .child(lead)
                .child(mid),
            );
        }

        view()
            .key("mention-inline-card")
            .test_id(ids.popup_id)
            .w(px(w))
            .rounded(px(12.0))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .overflow_hidden()
            .flex_col()
            .child(hdr)
            .child(
                scroll()
                    .w_full()
                    .max_h(px(212.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(rows),
            )
    }));

    enter_popover(inner, profile.reduce_motion)
}

/// Renders the Mobile Touch-Native Searchable Mention Bottom Sheet (`OarChatModalSheet`).
/// Carries `test_id("composer-mention-popup")` (or `"compact-mention-popup"` for thread)
/// with 44pt search capsule, `All / Online` pills, 54pt touch rows, and optional multi-select.
pub fn mobile_mention_picker_sheet(store: ClientStore, profile: ViewportProfile) -> View {
    let sb = profile.chrome.safe_bottom;
    let for_thread = store.mention_picker_for_thread.get_untracked();
    let ids = if for_thread {
        DesktopMentionIds::COMPACT
    } else {
        DesktopMentionIds::MAIN
    };

    let res_memo = computed(move || {
        let q = store.mention_picker_query.get();
        let online_only = store.mention_picker_online_only.get();
        collect_mention_results_for_target(store, &q, online_only, for_thread)
    });

    let grab = view()
        .w_full()
        .pt(px(9.0))
        .pb(px(5.0))
        .items_center()
        .justify_center()
        .child(
            view()
                .w(px(36.0))
                .h(px(4.0))
                .rounded(px(R::FULL))
                .bg(P::line_strong()),
        );

    let multi_pill = view()
        .h(px(34.0))
        .px(px(11.0))
        .rounded(px(R::FULL))
        .bg(move || {
            [P::surface(), P::accent_soft()][store.mention_picker_multi_select.get() as usize]
        })
        .border_1()
        .border_color(move || {
            [P::line_strong(), P::accent_border()][store.mention_picker_multi_select.get() as usize]
        })
        .items_center()
        .justify_center()
        .child(
            ui_txt(
                move || {
                    store.t(if store.mention_picker_multi_select.get() {
                        "mentionPickerMultiDone"
                    } else {
                        "mentionPickerMultiSelect"
                    })
                },
                12.0,
                FontWeight::SEMIBOLD,
                P::ink2(),
            )
            .text_color(move || {
                [P::ink2(), P::accent()][store.mention_picker_multi_select.get() as usize]
            }),
        );
    let multi_btn = ui_pressable("mention-multi-toggle", move || {
        let next = !store.mention_picker_multi_select.get_untracked();
        batch(|| {
            store.mention_picker_multi_select.set(next);
            if !next {
                store.mention_picker_selected_ids.set(Vec::new());
            }
        });
    })
    .min_h(px(44.0))
    .min_w(px(44.0))
    .items_center()
    .justify_center()
    .child(multi_pill);

    let close_btn = ui_pressable("mention-sheet-close", move || {
        store.dismiss_mention_picker();
    })
    .w(px(44.0))
    .h(px(44.0))
    .items_center()
    .justify_center()
    .child(
        view()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(R::FULL))
            .bg(P::well())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 15.0, P::ink2())),
    );

    let header = ui_row(8.0)
        .w_full()
        .pl(px(14.0))
        .pr(px(9.0))
        .pt(px(0.0))
        .pb(px(6.0))
        .justify_between()
        .child(ui_txt(
            move || store.t("mentionMember"),
            16.0,
            FontWeight::BOLD,
            P::ink(),
        ))
        .child(ui_row(2.0).child(multi_btn).child(close_btn));

    // 44pt Touch-Native Search Capsule (15px font avoids iOS auto-zoom)
    let search_in = input()
        .test_id("mention-search-input")
        .auto_correct(false)
        .flex_1()
        .min_w(px(0.0))
        .h(px(40.0))
        .bg(P::transparent())
        .text_color(P::ink())
        .text_size(px(15.0))
        .value(move || store.mention_picker_query.get())
        .placeholder(move || store.t("mentionPickerSearchPlaceholder").to_string())
        .on_change(move |v: &str| store.mention_picker_query.set(v.to_string()))
        .on_key_down(move |ev: &KeyEvent| {
            if ev.key == "Escape" {
                store.mark_escape_consumed();
                store.dismiss_mention_picker();
            }
        });

    let clr = when(
        move || !store.mention_picker_query.get().is_empty(),
        move || {
            ui_pressable("mention-search-clear", move || {
                store.mention_picker_query.set(String::new());
            })
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 15.0, P::ink3()))
        },
    );

    let search_box = ui_row(8.0)
        .w_full()
        .min_h(px(44.0))
        .pl(px(12.0))
        .pr(px(2.0))
        .rounded(px(11.0))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .focus_within(|st| st.border_color(P::accent_border()))
        .child(
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Search, 16.0, P::ink3())),
        )
        .child(search_in)
        .child(clr);

    let pill_btn = |tid: &'static str, target_online: bool| {
        let pill = view()
            .h(px(32.0))
            .px(px(11.0))
            .rounded(px(R::FULL))
            .bg(move || {
                [P::surface(), P::accent_soft()]
                    [(store.mention_picker_online_only.get() == target_online) as usize]
            })
            .border_1()
            .border_color(move || {
                [P::line(), P::accent_border()]
                    [(store.mention_picker_online_only.get() == target_online) as usize]
            })
            .items_center()
            .justify_center()
            .child(
                ui_txt(
                    move || {
                        res_memo.with(|r| {
                            if target_online {
                                store.tr_args(
                                    "mentionPickerFilterOnlineOnly",
                                    &[("count", &r.online_channel_members.to_string())],
                                )
                            } else {
                                store.tr_args(
                                    "mentionPickerFilterAllCount",
                                    &[("count", &r.total_channel_members.to_string())],
                                )
                            }
                        })
                    },
                    12.0,
                    FontWeight::MEDIUM,
                    P::ink2(),
                )
                .text_color(move || {
                    [P::ink2(), P::accent()]
                        [(store.mention_picker_online_only.get() == target_online) as usize]
                })
                .tabular_nums(),
            );
        ui_pressable(tid, move || {
            store.mention_picker_online_only.set(target_online);
        })
        .min_h(px(44.0))
        .min_w(px(44.0))
        .items_center()
        .justify_center()
        .child(pill)
    };

    let filter_row = ui_row(6.0)
        .w_full()
        .child(pill_btn("mention-filter-all", false))
        .child(pill_btn("mention-filter-online", true));

    // Selected Chips Strip in multi-select mode
    let selected_tray = when(
        move || {
            store.mention_picker_multi_select.get()
                && store.mention_picker_selected_ids.with(|v| !v.is_empty())
        },
        move || {
            view().w_full().px(px(14.0)).pb(px(4.0)).child(
                scroll()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
                    .child(dynamic(move || {
                        let keys = store.mention_picker_selected_ids.get();
                        let all_lbl = store.tr("mentionAllLabel");
                        let mut row = ui_row(6.0);
                        for key in keys {
                            let lbl = if key == MENTION_ALL_KEY {
                                all_lbl.clone()
                            } else {
                                store.members.with_untracked(|ms| {
                                    ms.iter()
                                        .find(|m| m.id.to_string() == key)
                                        .map_or_else(|| key.clone(), |m| m.display_name.clone())
                                })
                            };
                            let k_rm = key.clone();
                            let chip = view()
                                .px(px(10.0))
                                .py(px(5.0))
                                .rounded(px(R::FULL))
                                .bg(P::accent_soft())
                                .border_1()
                                .border_color(P::accent_border())
                                .flex_row()
                                .items_center()
                                .gap(px(5.0))
                                .child(ui_txt(
                                    format!("@{lbl}"),
                                    12.0,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                ))
                                .child(tide_icon(I::Close, 12.0, P::accent()));
                            row = row.child(
                                ui_pressable(&format!("mention-chip-rm-{key}"), move || {
                                    store.mention_picker_selected_ids.update(|v| {
                                        v.retain(|x| x != &k_rm);
                                    });
                                })
                                .key(format!("mention-chip-{key}"))
                                .min_h(px(44.0))
                                .min_w(px(44.0))
                                .items_center()
                                .justify_center()
                                .child(chip),
                            );
                        }
                        row
                    })),
            )
        },
    );

    // Grouped Member List
    let list_body = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .child(dynamic(move || {
            let res = res_memo.get();
            let multi = store.mention_picker_multi_select.get();
            if res.is_empty() {
                let reset_btn = ui_pressable("mention-empty-reset", move || {
                    batch(|| {
                        store.mention_picker_query.set(String::new());
                        store.mention_picker_online_only.set(false);
                    });
                })
                .mt(px(6.0))
                .min_h(px(44.0))
                .min_w(px(44.0))
                .px(px(16.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .items_center()
                .justify_center()
                .child(ui_txt(
                    move || store.t("mentionSearchClear"),
                    13.0,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ));
                return ui_col(6.0)
                    .key("mention-mobile-empty")
                    .w_full()
                    .py(px(32.0))
                    .px(px(20.0))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Search, 20.0, P::ink3()))
                    .child(ui_txt(
                        move || store.t("mentionSearchEmpty"),
                        14.0,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    ))
                    .child(
                        text(move || store.t("mentionPickerEmptySub"))
                            .text_size(px(12.0))
                            .text_color(P::ink3())
                            .text_center(),
                    )
                    .child(reset_btn);
            }

            let build_mobile_row = |entry: &MentionEntry, is_last: bool| -> View {
                let choice = entry.choice.clone();
                let entry_key = entry.key();
                let tid = match &choice {
                    MentionChoice::BroadcastAll { .. } => ids.all_id.to_string(),
                    MentionChoice::Member { id, .. } => format!("{}{id}", ids.member_prefix),
                };
                let key_chk = entry_key.clone();
                let trail = if multi {
                    let is_checked = computed(move || {
                        store
                            .mention_picker_selected_ids
                            .with(|v| v.iter().any(|k| k == &key_chk))
                    });
                    view()
                        .flex_shrink_0()
                        .w(px(22.0))
                        .h(px(22.0))
                        .rounded(px(R::FULL))
                        .bg(move || {
                            [P::transparent(), P::brand_surface()][is_checked.get() as usize]
                        })
                        .border_1()
                        .border_color(move || {
                            [P::line_strong(), P::brand_surface()][is_checked.get() as usize]
                        })
                        .items_center()
                        .justify_center()
                        .child(when(
                            move || is_checked.get(),
                            move || tide_icon(I::Check, 12.5, P::on_brand()),
                        ))
                } else if entry.outside_channel {
                    view()
                        .flex_shrink_0()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(5.0))
                        .bg(P::well())
                        .child(ui_txt(
                            move || store.t("mentionPickerOutsideBadge"),
                            11.0,
                            FontWeight::MEDIUM,
                            P::ink3(),
                        ))
                } else if entry.is_me {
                    view().flex_shrink_0().child(ui_txt(
                        move || store.t("mentionSelfTag"),
                        12.0,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    ))
                } else {
                    view()
                };

                let (lead, mid) = match &choice {
                    MentionChoice::BroadcastAll { label, subtitle } => (
                        broadcast_icon_tile(36.0, R::MD, 17.0),
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                ui_txt(
                                    format!("@{label}"),
                                    15.0,
                                    FontWeight::SEMIBOLD,
                                    P::accent(),
                                )
                                .truncate(),
                            )
                            .child(
                                text(subtitle.clone())
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(P::ink3()),
                            ),
                    ),
                    MentionChoice::Member {
                        id,
                        display_name,
                        title,
                        status_label,
                        avatar_url,
                    } => {
                        let av = view().flex_shrink_0().child(crate::state::reactive_avatar(
                            store,
                            display_name,
                            avatar_url.as_deref(),
                            36.0,
                            false,
                            Some(*id),
                        ));
                        let mut top = ui_row(6.0).w_full().child(
                            ui_txt(display_name.clone(), 15.0, FontWeight::SEMIBOLD, P::ink())
                                .truncate(),
                        );
                        if !title.trim().is_empty() {
                            top = top.child(
                                view()
                                    .flex_shrink_0()
                                    .max_w(px(110.0))
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded(px(5.0))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line())
                                    .child(
                                        ui_txt(title.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                            .truncate(),
                                    ),
                            );
                        }
                        let sub_text = if entry.outside_channel {
                            Some(store.tr("mentionPickerOutsideSub"))
                        } else if let Some(ref py) = entry.pinyin_match {
                            Some(store.tr_args("mentionPickerPinyinHint", &[("pinyin", py)]))
                        } else if let Some(st) = status_label {
                            Some(st.clone())
                        } else if !entry.email.is_empty() {
                            Some(entry.email.clone())
                        } else {
                            None
                        };
                        let mut mid = ui_col(2.0).flex_1().min_w(px(0.0)).child(top);
                        if let Some(sub) = sub_text {
                            mid = mid.child(
                                text(sub)
                                    .truncate()
                                    .text_size(px(12.0))
                                    .text_color(P::ink3()),
                            );
                        }
                        (av, mid)
                    }
                };

                let key_row = format!("mention-m-row-{entry_key}");
                let key_click = entry_key;
                let row = ui_pressable(&tid, move || {
                    if store.mention_picker_multi_select.get_untracked() {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.mention_picker_selected_ids.update(|v| {
                            if let Some(pos) = v.iter().position(|k| k == &key_click) {
                                v.remove(pos);
                            } else {
                                v.push(key_click.clone());
                            }
                        });
                    } else {
                        apply_mention_choices_to_target(
                            store,
                            std::slice::from_ref(&choice),
                            for_thread,
                        );
                        store.dismiss_mention_picker();
                    }
                })
                .w_full()
                .min_h(px(54.0))
                .px(px(12.0))
                .py(px(8.0))
                .hover(|st| st.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(11.0))
                .child(lead)
                .child(mid)
                .child(trail);

                if is_last {
                    row.key(key_row)
                } else {
                    ui_col(0.0)
                        .key(key_row)
                        .w_full()
                        .child(row)
                        .child(ui_divider())
                }
            };

            let broadcast_first = res.broadcast_before_channel();
            let mut stack_col = ui_col(8.0).w_full().px(px(12.0)).pb(px(16.0));
            if broadcast_first && let Some(ref b) = res.broadcast_all {
                let card = view()
                    .key("mention-m-card-broadcast")
                    .w_full()
                    .rounded(px(12.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(build_mobile_row(b, true));
                stack_col = stack_col.child(card);
            }
            if !res.in_channel.is_empty() {
                let n = res.in_channel.len();
                let mut card = ui_col(0.0)
                    .key("mention-m-card-channel")
                    .w_full()
                    .rounded(px(12.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden();
                for (i, entry) in res.in_channel.iter().enumerate() {
                    card = card.child(build_mobile_row(entry, i + 1 == n));
                }
                stack_col = stack_col
                    .child(
                        section_header_row(store.tr("mentionPickerSectionChannel"), n)
                            .key("mention-m-sec-channel"),
                    )
                    .child(card);
            }
            if !broadcast_first && let Some(ref b) = res.broadcast_all {
                let card = view()
                    .key("mention-m-card-broadcast")
                    .w_full()
                    .rounded(px(12.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(build_mobile_row(b, true));
                stack_col = stack_col.child(card);
            }
            if !res.outside_channel.is_empty() {
                let n = res.outside_channel.len();
                let mut card = ui_col(0.0)
                    .key("mention-m-card-workspace")
                    .w_full()
                    .rounded(px(12.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden();
                for (i, entry) in res.outside_channel.iter().enumerate() {
                    card = card.child(build_mobile_row(entry, i + 1 == n));
                }
                stack_col = stack_col
                    .child(
                        section_header_row(store.tr("mentionPickerSectionWorkspace"), n)
                            .key("mention-m-sec-workspace"),
                    )
                    .child(card);
            }

            view().key("mention-mobile-list").size_full().child(
                scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .child(stack_col),
            )
        }));

    // Sticky Primary CTA bar in multi-select mode
    let multi_cta = when(
        move || store.mention_picker_multi_select.get(),
        move || {
            let has_sel = move || store.mention_picker_selected_ids.with(|v| !v.is_empty());
            let btn = ui_pressable("mention-insert-multi-btn", move || {
                let keys = store.mention_picker_selected_ids.get_untracked();
                if keys.is_empty() {
                    return;
                }
                let all_lbl = store.tr("mentionAllLabel");
                let all_sub = store.tr("mentionAllSubtitle");
                let mut choices = Vec::with_capacity(keys.len());
                for k in keys {
                    if k == MENTION_ALL_KEY {
                        choices.push(MentionChoice::BroadcastAll {
                            label: all_lbl.clone(),
                            subtitle: all_sub.clone(),
                        });
                    } else if let Some(m) = store
                        .members
                        .with_untracked(|ms| ms.iter().find(|m| m.id.to_string() == k).cloned())
                    {
                        choices.push(MentionChoice::Member {
                            id: m.id,
                            display_name: m.display_name,
                            title: m.title,
                            status_label: None,
                            avatar_url: m.avatar_url,
                        });
                    }
                }
                apply_mention_choices_to_target(store, &choices, for_thread);
                store.dismiss_mention_picker();
            })
            .w_full()
            .h(px(46.0))
            .rounded(px(11.0))
            .bg(move || [P::well(), P::brand_surface()][has_sel() as usize])
            .hover(move |st| {
                st.bg(move || [P::well(), P::brand_surface_deep()][has_sel() as usize])
            })
            .items_center()
            .justify_center()
            .child(
                ui_txt(
                    move || {
                        let cnt = store.mention_picker_selected_ids.with(Vec::len);
                        if cnt > 0 {
                            store
                                .tr_args("mentionPickerInsertMulti", &[("count", &cnt.to_string())])
                        } else {
                            store.tr("mentionPickerSelectPrompt")
                        }
                    },
                    15.0,
                    FontWeight::SEMIBOLD,
                    P::on_brand(),
                )
                .text_color(move || [P::ink3(), P::on_brand()][has_sel() as usize]),
            );

            view()
                .w_full()
                .px(px(14.0))
                .pt(px(10.0))
                .pb(px(12.0))
                .bg(P::surface())
                .border_t_1()
                .border_color(P::line())
                .child(btn)
        },
    );

    let search_zone = ui_col(4.0)
        .w_full()
        .px(px(14.0))
        .pb(px(4.0))
        .child(search_box)
        .child(filter_row);

    let sh = view()
        .test_id(ids.popup_id)
        .relative()
        .w_full()
        .h(move || {
            let kb = keyboard_height().0.max(0.0);
            px(if kb > 0.0 { 360.0 } else { 490.0 + sb })
        })
        .max_h(relative(0.84))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            px(if kb > 0.0 { 0.0 } else { sb })
        })
        .rounded_tl(px(20.0))
        .rounded_tr(px(20.0))
        .bg(P::sheet_bg())
        .border_t_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .overflow_hidden()
        .flex_col()
        .child(grab)
        .child(header)
        .child(search_zone)
        .child(selected_tray)
        .child(list_body)
        .child(multi_cta);

    let sc = fade_backdrop(
        view()
            .test_id("mention-picker-scrim")
            .absolute()
            .inset_0()
            .bg(P::backdrop())
            .on_press(move |_: &()| store.dismiss_mention_picker()),
        profile.reduce_motion,
    );

    view()
        .absolute()
        .inset_0()
        .pt(move || px(store.viewport_chrome_memo.get().safe_top + 12.0))
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .justify_end()
        .child(sc)
        .child(enter_modal_sheet(sh, profile.reduce_motion))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    fn test_member(name: &str) -> MemberItem {
        MemberItem {
            id: Uuid::new_v4(),
            display_name: name.to_string(),
            email: format!("{}@example.com", name.to_lowercase().replace(' ', ".")),
            role: "member".to_string(),
            title: String::new(),
            status_emoji: None,
            status_text: None,
            status_expires_at: None,
            avatar_url: None,
            online: true,
            last_active: String::new(),
            last_active_at: None,
            deactivated: false,
        }
    }

    #[test]
    fn u1_broadcast_uses_prefix_matching_and_demotes_behind_channel_member_prefix_matches() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn U1MentionRankingFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            store.locale.set(oarchat_i18n::Locale::En);
            let alice = test_member("Alice");
            let hannah = test_member("Hannah");
            let ren = test_member("Renee");
            let ryan = test_member("Ryan");
            let ned = test_member("Ned");
            store.members.set(vec![alice, hannah, ren, ryan, ned]);

            // Substring queries must NEVER match @channel / @everyone / @All
            for bad_q in ["han", "ren", "ry", "ne"] {
                let res = collect_mention_results(store, bad_q, false);
                assert!(
                    res.broadcast_all.is_none(),
                    "substring query {bad_q:?} must not match broadcast_all, got {:?}",
                    res.broadcast_all
                );
                assert!(
                    !res.flat
                        .iter()
                        .any(|e| matches!(e.choice, MentionChoice::BroadcastAll { .. })),
                    "substring query {bad_q:?} must not include BroadcastAll in flat results"
                );
            }

            // Prefix query "al" matches both Alice and @All, but @All is NOT exact -> Alice MUST occupy index 0
            let res_al = collect_mention_results(store, "al", false);
            assert!(res_al.broadcast_all.is_some());
            assert!(!res_al.broadcast_before_channel());
            assert_eq!(res_al.flat[0].display_label(), "Alice");
            assert!(matches!(
                res_al.flat[1].choice,
                MentionChoice::BroadcastAll { .. }
            ));

            // Exact broadcast query "all" keeps @All at index 0
            let res_all = collect_mention_results(store, "all", false);
            assert!(res_all.broadcast_before_channel());
            assert!(matches!(
                res_all.flat[0].choice,
                MentionChoice::BroadcastAll { .. }
            ));

            // Empty query keeps @All at index 0
            let res_empty = collect_mention_results(store, "", false);
            assert!(res_empty.broadcast_before_channel());
            assert!(matches!(
                res_empty.flat[0].choice,
                MentionChoice::BroadcastAll { .. }
            ));

            // ZH-CN locale: "ren" / "yr" must NOT match \u{6240}\u{6709}\u{4EBA} (suoyouren),
            // while exact \u{6240}\u{6709}\u{4EBA} / "syr" matches at index 0,
            // and prefix "su" with channel member \u{82CF}\u{7720} (sumian) places \u{82CF}\u{7720} before broadcast.
            store.locale.set(oarchat_i18n::Locale::ZhCn);
            store
                .members
                .set(vec![test_member("\u{82CF}\u{7720}"), test_member("Ren")]);
            assert!(
                collect_mention_results(store, "ren", false)
                    .broadcast_all
                    .is_none()
            );
            assert!(
                collect_mention_results(store, "yr", false)
                    .broadcast_all
                    .is_none()
            );

            let res_su = collect_mention_results(store, "su", false);
            assert!(res_su.broadcast_all.is_some());
            assert!(!res_su.broadcast_before_channel());
            assert_eq!(res_su.flat[0].display_label(), "\u{82CF}\u{7720}");

            let res_exact_zh = collect_mention_results(store, "\u{6240}\u{6709}\u{4EBA}", false);
            assert!(res_exact_zh.broadcast_before_channel());
            assert!(matches!(
                res_exact_zh.flat[0].choice,
                MentionChoice::BroadcastAll { .. }
            ));

            view().child(text("u1-mention-ranking-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<U1MentionRankingFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start U1MentionRankingFixture");
        app.wait_for("text:u1-mention-ranking-ok")
            .expect("U1 mention ranking assertions must pass");
    }

    #[test]
    fn s5a2_1_private_channel_scoping_and_thread_channel_resolution() {
        use nsh_engine::EngineConfig;
        use nsh_testing::{Headless, windowed_root};

        #[component]
        fn S5a21ScopeFixture() -> impl IntoElement {
            let store = ClientStore::init_with_fixture(Some("chat_light"));
            let ch_pub = store.active_channel_id.get_untracked();
            let ch_priv = uuid::Uuid::new_v4();
            let alice = test_member("Alice");
            let bob_outside = test_member("BobOutside");
            let mut guest_outside = test_member("GuestExternal");
            guest_outside.role = "guest".to_string();
            let alice_id = alice.id;
            let bob_id = bob_outside.id;
            let guest_id = guest_outside.id;
            store.members.set(vec![alice, bob_outside, guest_outside]);

            let mut priv_ch =
                crate::state::ChannelItem::new_basic(ch_priv, "secret-ops", "", "private");
            priv_ch.participants = vec![crate::state::ChannelParticipantItem {
                id: alice_id,
                display_name: "Alice".into(),
                online: true,
                avatar_url: None,
                title: None,
                status_emoji: None,
                status_text: None,
                status_expires_at: None,
            }];
            store.channels.update(|chs| chs.push(priv_ch));

            // Private channel scoped results: with empty query, ONLY Alice is in_channel
            // (Bob and external Guest are excluded from in_channel).
            let res = collect_mention_results_for_channel(store, "", false, ch_priv);
            let in_ids: Vec<uuid::Uuid> = res
                .in_channel
                .iter()
                .filter_map(|e| match e.choice {
                    MentionChoice::Member { id, .. } => Some(id),
                    _ => None,
                })
                .collect();
            assert_eq!(in_ids, vec![alice_id]);

            // Searching for non-member Bob or external Guest classifies them as outside_channel.
            let res_bob = collect_mention_results_for_channel(store, "bob", false, ch_priv);
            assert!(res_bob.in_channel.is_empty());
            assert!(res_bob.outside_channel.iter().any(|e| matches!(
                e.choice,
                MentionChoice::Member { id, .. } if id == bob_id
            )));
            let res_guest = collect_mention_results_for_channel(store, "guest", false, ch_priv);
            assert!(res_guest.in_channel.is_empty());
            assert!(res_guest.outside_channel.iter().any(|e| matches!(
                e.choice,
                MentionChoice::Member { id, .. } if id == guest_id
            )));

            // Thread reply in RailView::Threads uses thread's actual channel_id (ch_priv), not active_channel_id (ch_pub).
            let thread_root_id = uuid::Uuid::new_v4();
            store.rail_view.set(crate::state::RailView::Threads);
            store.active_channel_id.set(ch_pub);
            store.active_thread_root_id.set(Some(thread_root_id));
            store
                .threads_list
                .set(vec![crate::state::ChatMessageItem::new_base(
                    thread_root_id,
                    ch_priv,
                    None,
                    "Alice",
                    "Private thread",
                    chrono::Utc::now(),
                    "now",
                )]);
            assert_eq!(
                resolve_mention_channel_id(store, true),
                ch_priv,
                "S5A2-1: thread mention target must resolve thread's own channel_id"
            );
            let thr_res = collect_mention_results_for_target(store, "", false, true);
            assert_eq!(thr_res.in_channel.len(), 1);
            assert!(matches!(
                thr_res.in_channel[0].choice,
                MentionChoice::Member { id, .. } if id == alice_id
            ));

            view().child(text("s5a21-scope-ok"))
        }

        let mut cfg = EngineConfig::new(windowed_root::<S5a21ScopeFixture>());
        cfg.viewport = Size::new(Points(400.0), Points(200.0));
        let mut app = Headless::start(cfg).expect("start S5a21ScopeFixture");
        app.wait_for("text:s5a21-scope-ok")
            .expect("S5A2-1 private channel & thread mention scoping must pass");
    }
}
