//! 1:1 Quiet Precision v5.0 (Tide Slate) Saved view for Desktop & Mobile.
//! Mirrors Flutter `_SavedPane` with `OarChatPageHeader`, `OarChatTriageListSkeleton`,
//! `_EmptyPageState`, `_PaneItemHeader` (`saved_at` relative day + `#channel` / DM name),
//! Markdown-stripped 2-line preview, per-item unsave (`×`) button, desktop right-click menu,
//! and mobile long-press bottom action sheet.

use crate::mentions_view::{
    copy_clip, format_relative_day, format_triage_channel_label, render_sender_avatar,
    render_triage_attachment_chip, resolve_sender_display, triage_loading_skeleton_with_id,
    triage_message_preview,
};
use crate::message_stream::{format_edited_tooltip, render_compact_edited_tag};
use crate::state::{ActiveOverlay as Ov, ChatMessageItem, ClientStore, RailView as RV};
use crate::{with_icon_btn_feedback, with_icon_btn_feedback_store, with_row_press_feedback};
use chrono::{DateTime, Utc};
use nsh_core::element::ElementRef;
use nsh_core::prelude::*;
use oarchat_theme::{TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, K_MOBILE_TOP_BAR_HEIGHT,
    K_VERTICAL_FEED_FADE_PT, OarChatScrollExt, PopoverAnimGuard, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, oarchat_bottom_sheet_overlay,
    oarchat_context_menu_card, oarchat_tooltip, tide_icon, ui_col, ui_divider, ui_pressable,
    ui_row, ui_txt, vertical_feed_fade,
};
use std::sync::Arc;
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::MEDIUM, c)
}

fn tb(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::BOLD, c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    text(s).text_size(px(sz)).text_color(c)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn open_saved_item(store: ClientStore, channel_id: Uuid, message_id: Uuid) {
    store.trigger_haptic(nsh_core::Haptic::Selection);
    store.overlay.set(None);
    store.jump_to_message(channel_id, message_id);
}

fn collect_saved_items(store: ClientStore) -> Vec<ChatMessageItem> {
    let _meta_watch = store.saved_meta.get();
    let _chs_watch = store.channels.get();
    let items = store.saved_items.get();
    if !items.is_empty() {
        return items;
    }
    store.saved_ids.with(|ids| {
        if ids.is_empty() {
            return Vec::new();
        }
        store.messages.with(|ms| {
            ms.iter()
                .filter(|m| m.saved || ids.contains(&m.id))
                .cloned()
                .collect()
        })
    })
}

fn empty_saved_state(store: ClientStore) -> View {
    center_v(
        view()
            .test_id("saved-pane-empty")
            .w_full()
            .flex_1()
            .px(px(24.0))
            .py(px(40.0)),
    )
    .child(
        ui_col(0.0)
            .max_w(px(280.0))
            .items_center()
            .child(tide_icon(I::Saved, 30.0, P::ink4()))
            .child(
                view().pt(px(10.0)).child(
                    tc(store.tr("noSavedItems"), 12.0, P::ink3())
                        .text_center()
                        .line_height(px(18.0)),
                ),
            )
            .child(
                view().pt(px(4.0)).child(
                    tc(store.tr("savedHint"), 11.0, P::ink4())
                        .text_center()
                        .line_height(px(16.0)),
                ),
            ),
    )
}

fn desktop_saved_context_menu(
    store: ClientStore,
    anchor: &ElementRef,
    msg: ChatMessageItem,
    skip_enter: bool,
    close: impl Fn() + Copy + 'static,
) -> Overlay {
    let (mid, cid) = (msg.id, msg.channel_id);
    let copy_val = msg.body.clone();
    let free_val = msg.body;
    let spec = ContextMenuSpec::new(format!("saved-ctx-menu-{mid}"), 224.0)
        .group(ContextMenuGroup::unnamed(vec![
            ContextMenuRow::action(
                format!("saved-ctx-copy-{mid}"),
                I::Copy,
                store.tr("copyText"),
                move || {
                    close();
                    copy_clip(store, copy_val.clone());
                },
            )
            .with_shortcut("\u{2318}C"),
            ContextMenuRow::action(
                format!("saved-ctx-free-copy-{mid}"),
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
                format!("saved-ctx-jump-{mid}"),
                I::ArrowUpRight,
                store.tr("jumpToMessage"),
                move || {
                    close();
                    open_saved_item(store, cid, mid);
                },
            ),
        ]))
        .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
            format!("saved-ctx-remove-{mid}"),
            I::Close,
            store.tr("unsaveMessage"),
            move || {
                close();
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.remove_saved(mid);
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

fn render_saved_item_content(
    store: ClientStore,
    msg: &ChatMessageItem,
    now: DateTime<Utc>,
    compact: bool,
) -> View {
    let meta = store.saved_meta_for(msg.id);
    let ch_label = format_triage_channel_label(
        store,
        msg.channel_id,
        meta.as_ref().map(|m| m.channel_name.as_str()),
    );
    let saved_at = meta.map_or(msg.created_at, |m| m.saved_at);
    let time_s = format_relative_day(store, saved_at, now);
    let (sender, av_url) = resolve_sender_display(store, msg);
    let preview = triage_message_preview(store, msg);
    let av = render_sender_avatar(
        store,
        msg,
        &sender,
        av_url.as_deref(),
        if compact { 32.0 } else { 28.0 },
    );

    let vp = store.viewport.get_untracked();
    let ts = vp.text_scale;
    let sender_sz = T::scaled(12.0, ts);
    let sender_lh = T::scaled_line_height(16.0, ts);
    let meta_sz = T::scaled(11.0, ts);
    let meta_lh = T::scaled_line_height(15.0, ts);
    let mut left_hdr = view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_center()
        .gap(px(6.0))
        .overflow_hidden()
        .child(
            tb(sender, sender_sz, P::ink())
                .line_height(px(sender_lh))
                .min_w(px(0.0))
                .truncate(),
        );
    if !ch_label.is_empty() {
        left_hdr = left_hdr.child(
            tc(ch_label, meta_sz, P::accent())
                .line_height(px(meta_lh))
                .min_w(px(0.0))
                .truncate(),
        );
    }

    let time_el = tc(time_s, meta_sz, P::ink4())
        .line_height(px(meta_lh))
        .tabular_nums()
        .flex_shrink_0();
    let right_hdr: View = if msg.edited {
        ui_row(5.0)
            .flex_shrink_0()
            .child(render_compact_edited_tag(
                store,
                &format!("saved-edited-{}", msg.id),
                msg.edited_at,
                ts,
                vp.is_touch,
            ))
            .child(time_el)
    } else {
        view().flex_shrink_0().child(time_el)
    };
    let hdr_row = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(left_hdr)
        .child(right_hdr);

    let body_sz: f32 = if compact { 13.0 } else { 12.0 };
    let body_lh: f32 = body_sz * 1.55;
    let att_chip = render_triage_attachment_chip(store, msg, "saved-att-chip");
    let mut center_col = ui_col(4.0).flex_1().min_w(px(0.0)).child(hdr_row);
    if !preview.is_empty() {
        center_col = center_col.child(
            view()
                .w_full()
                .max_h(px((body_lh * 2.0).ceil()))
                .overflow_hidden()
                .child(tc(preview, body_sz, P::ink2()).line_height(px(body_lh))),
        );
    }
    if let Some(chip) = att_chip {
        center_col = center_col.child(chip);
    }

    view()
        .flex_1()
        .min_w(px(0.0))
        .flex_row()
        .items_start()
        .gap(px(9.0))
        .child(av)
        .child(center_col)
}

fn render_desktop_saved_row(
    store: ClientStore,
    msg: ChatMessageItem,
    open_ctx: Signal<Option<Uuid>>,
    ctx_anim: PopoverAnimGuard<Uuid>,
    now: DateTime<Utc>,
) -> View {
    let (mid, cid) = (msg.id, msg.channel_id);
    let content = render_saved_item_content(store, &msg, now, false);

    let row_ref = element_ref();
    let row_anch = row_ref;
    let msg_ctx = msg.clone();
    let ctx_pop = when(
        move || open_ctx.get() == Some(mid),
        move || {
            desktop_saved_context_menu(
                store,
                &row_anch,
                msg_ctx.clone(),
                ctx_anim.skip_enter(mid),
                move || {
                    if open_ctx.get_untracked() == Some(mid) {
                        open_ctx.set(None);
                    }
                },
            )
        },
    );

    let open_area = ui_pressable(&format!("saved-row-{mid}"), move || {
        open_ctx.set(None);
        open_saved_item(store, cid, mid);
    })
    .flex_1()
    .min_w(px(0.0))
    .pl(px(8.0))
    .pr(px(4.0))
    .py(px(12.0))
    .rounded(px(6.0))
    .on_context_menu(move |_: &ContextMenuEvent| {
        open_ctx.set(Some(mid));
    })
    .flex_row()
    .items_start()
    .child(content);

    let remove_btn = center_v(with_icon_btn_feedback(
        ui_pressable(&format!("saved-remove-{mid}"), move || {
            open_ctx.set(None);
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.remove_saved(mid);
        })
        .flex_shrink_0()
        .mt(px(8.0))
        .mr(px(4.0))
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(R::SM)),
        false,
    ))
    .tooltip(oarchat_tooltip(store.t("unsaveMessage")))
    .child(tide_icon(I::Close, 14.0, P::ink3()));

    view()
        .element_ref(&row_ref)
        .w_full()
        .rounded(px(6.0))
        .bg(P::transparent())
        .hover(|s| s.bg(P::subtle()))
        .flex_row()
        .items_start()
        .gap(px(4.0))
        .child(open_area)
        .child(remove_btn)
        .child(ctx_pop)
}

fn render_mobile_saved_card(store: ClientStore, msg: ChatMessageItem, now: DateTime<Utc>) -> View {
    let (mid, cid) = (msg.id, msg.channel_id);
    let content = render_saved_item_content(store, &msg, now, true);

    let open_area = with_row_press_feedback(
        ui_pressable(&format!("saved-card-open-{mid}"), move || {
            open_saved_item(store, cid, mid);
        })
        .w_full()
        .pl(px(13.0))
        .pr(px(52.0))
        .py(px(12.0)),
        store,
    )
    .on_long_press(move |_: &()| {
        store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
        store.overlay.set(Some(Ov::SavedActionSheet(mid)));
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::SavedActionSheet(mid)));
    })
    .flex_row()
    .items_start()
    .child(content);

    let remove_btn = center_v(with_icon_btn_feedback_store(
        ui_pressable(&format!("saved-remove-{mid}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.remove_saved(mid);
        })
        .absolute()
        .top(px(4.0))
        .right(px(4.0))
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::FULL)),
        store,
    ))
    .tooltip(oarchat_tooltip(store.t("unsaveMessage")))
    .child(tide_icon(I::Close, 16.0, P::ink3()));

    view()
        .test_id(&format!("saved-card-{mid}"))
        .relative()
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(open_area)
        .child(remove_btn)
}

/// Mobile bottom `OarChatModalSheet` for a Saved item (`copyText`, `nshCtxFreeCopy`,
/// `jumpToMessage`, and danger-isolated `unsaveMessage`).
pub(crate) fn overlay_saved_action_sheet(store: ClientStore, message_id: Uuid) -> View {
    let vp = store.viewport.get_untracked();
    let close = move || store.overlay.set(None);
    let msg_opt = store
        .saved_items
        .with_untracked(|list| list.iter().find(|m| m.id == message_id).cloned())
        .or_else(|| {
            store
                .messages
                .with_untracked(|list| list.iter().find(|m| m.id == message_id).cloned())
        });
    let Some(msg) = msg_opt else {
        if store.overlay.get_untracked() == Some(Ov::SavedActionSheet(message_id)) {
            store.overlay.set(None);
        }
        return view();
    };
    let cid = msg.channel_id;
    let is_edited = msg.edited;
    let edited_at = msg.edited_at;
    let copy_val = msg.body.clone();
    let free_val = msg.body;

    let mut spec = BottomSheetSpec::new("saved-action-sheet")
        .group(vec![
            SheetRow::action(
                "saved-sheet-copy-text",
                I::Copy,
                store.tr("copyText"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    copy_clip(store, copy_val.clone());
                },
            ),
            SheetRow::action(
                "saved-sheet-free-copy",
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
            SheetRow::action(
                "saved-sheet-jump",
                I::ArrowUpRight,
                store.tr("jumpToMessage"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    open_saved_item(store, cid, message_id);
                },
            ),
        ])
        .group(vec![SheetRow::danger(
            "saved-sheet-remove",
            I::Close,
            store.tr("unsaveMessage"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                store.remove_saved(message_id);
            },
        )]);
    if is_edited {
        spec = spec.footnote(format_edited_tooltip(store, edited_at));
    }

    oarchat_bottom_sheet_overlay(
        Some("saved-action-sheet-backdrop"),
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

/// Unified Desktop & Mobile Saved view mirroring Flutter `_SavedPane`.
pub fn saved_pane_view(store: ClientStore) -> View {
    let open_ctx: Signal<Option<Uuid>> = signal(None);
    let ctx_anim = PopoverAnimGuard::new(open_ctx);

    let data_memo = computed(move || {
        let _loc = store.locale.get();
        let loading = store.saved_loading.get();
        let items = collect_saved_items(store);
        (Arc::new(items), loading)
    });

    let hdr = dynamic(move || {
        let _loc = store.locale.get();
        let vf = store.viewport_flags_memo.get();
        let compact = vf.is_compact_shell;
        let (items, _) = data_memo.get();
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
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Saved, 17.0, P::ink3()))
        };
        let title_group = ui_row(7.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                tb(
                    store.tr("savedTitle"),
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
                        .test_id("saved-header-count")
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

        let mut right = ui_row(4.0).flex_shrink_0();
        if !compact {
            let close_btn = center_v(with_icon_btn_feedback(
                ui_pressable("rail-pane-close", move || store.rail_view.set(RV::Home))
                    .flex_shrink_0()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::SM)),
                false,
            ))
            .tooltip(oarchat_tooltip(store.t("close")))
            .child(tide_icon(I::Close, 16.0, P::ink3()));
            right = right.child(close_btn);
        }

        let bar = ui_row(if compact { 4.0 } else { 8.0 })
            .test_id("saved-page-header")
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
            let (items, loading) = data_memo.get();
            if loading && items.is_empty() {
                return scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .child(triage_loading_skeleton_with_id(
                        compact,
                        "saved-loading-skeleton",
                    ))
                    .into_element();
            }
            if items.is_empty() {
                return empty_saved_state(store).into_element();
            }
            let now = Utc::now();
            if compact {
                let mut stack = ui_col(10.0)
                    .test_id("saved-mobile-list")
                    .w_full()
                    .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
                    .pt(px(12.0))
                    .pb(move || px(16.0 + store.viewport_chrome_memo.get().safe_bottom));
                for item in items.iter() {
                    stack = stack.child(render_mobile_saved_card(store, item.clone(), now));
                }
                return scroll()
                    .key("saved-mobile-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .child(stack)
                    .into_element();
            }
            let items_c = items.clone();
            if items.len() > 24 {
                let items_k = items.clone();
                let lst = list(items.len(), move |pos: Position| {
                    let i = pos.index();
                    items_c.get(i).cloned().map_or_else(view, |m| {
                        let mut cell = ui_col(0.0).w_full().px(px(16.0));
                        if i == 0 {
                            cell = cell.pt(px(8.0));
                        } else {
                            cell = cell.child(ui_divider());
                        }
                        cell.child(render_desktop_saved_row(store, m, open_ctx, ctx_anim, now))
                    })
                })
                .key_at(move |i| items_k.get(i).map_or_else(Uuid::nil, |m| m.id))
                .estimated_item_size(px(66.0))
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                .size_full();
                view()
                    .test_id("saved-desktop-list")
                    .size_full()
                    .child(lst)
                    .into_element()
            } else {
                let mut stack = ui_col(0.0)
                    .test_id("saved-desktop-list")
                    .w_full()
                    .px(px(16.0))
                    .py(px(8.0));
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        stack = stack.child(ui_divider());
                    }
                    stack = stack.child(render_desktop_saved_row(
                        store,
                        item.clone(),
                        open_ctx,
                        ctx_anim,
                        now,
                    ));
                }
                scroll()
                    .key("saved-desktop-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
                    .child(stack)
                    .into_element()
            }
        }));

    view()
        .test_id("saved-pane-root")
        .flex_1()
        .size_full()
        .flex_col()
        .bg(P::surface())
        .child(hdr)
        .child(body)
}
