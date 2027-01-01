//! Quiet Precision v5.0 (Tide Slate) Pinned Messages view for Desktop & Mobile.
//!
//! - **Desktop (`>= 900pt`)**: Docked `364pt` right inspector drawer (`P::sheet_bg()`)
//!   housing ceramic (`P::surface()`) pinned message cards, background-parsed rich
//!   Markdown previews (inline code pills, `@self`/`@other` mention chips, compact
//!   3-line syntax-highlighted code snippets), real attachment chips / image media
//!   strips, thread reply badges, hover-revealed ceramic action pill (kept mounted
//!   while its popup menu is open), and right-click context menu.
//! - **Mobile (`< 900pt`)**: Native `NavStack` Level-2 push page with full-bleed
//!   `P::surface()` top bar (`←` + title + count + subtle channel tag; zero `×`/`↻`),
//!   `P::canvas()` page surface lifting ceramic `P::surface()` cards, hidden mobile
//!   scrollbar, `⋯` (`>= 44×44pt`) button + long-press opening a grouped bottom
//!   `OarChatModalSheet` with context header and danger-isolated Unpin action.

use crate::attachments as att;
use crate::mentions_view::{
    copy_clip, format_relative_day, format_triage_channel_label, render_sender_avatar,
    resolve_sender_display, triage_message_preview,
};
use crate::message_stream::{
    format_edited_tooltip, render_compact_edited_tag, render_pinned_markdown_preview,
    render_sender_title_badge, schedule_markdown_parse,
};
use crate::state::{
    ActiveOverlay as Ov, AttachmentItem, ChatMessageItem, ClientStore, MediaVariant,
    RightPanel as RP,
};
use crate::{with_icon_btn_feedback, with_icon_btn_feedback_store, with_row_press_feedback};
use chrono::Utc;
use nsh_core::ScrollbarSetting;
use nsh_core::element::{ElementRef, ImageSrc};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_chat_time;
use oarchat_theme::{TideMotion as M, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, ContextMenuGroup, ContextMenuRow, ContextMenuSpec, K_COMPACT_VERTICAL_FADE_PT,
    K_MOBILE_TOP_BAR_HEIGHT, OarChatScrollExt, PopoverAnimGuard, SheetHeader, SheetRow,
    TideAdaptivePalette as P, TideIcon as I, oarchat_bottom_sheet_overlay,
    oarchat_context_menu_card, oarchat_tooltip, skeleton_pulse, tide_icon, ui_col, ui_pressable,
    ui_row, ui_txt, vertical_feed_fade,
};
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

/// Closes the Pinned panel BEFORE jumping so jumping to a pinned thread reply
/// can open `RightPanel::Thread` without being immediately clobbered.
fn open_pinned_item(store: ClientStore, channel_id: Uuid, message_id: Uuid) {
    store.trigger_haptic(nsh_core::Haptic::Selection);
    store.overlay.set(None);
    store.right_panel.set(RP::None);
    store.jump_to_message(channel_id, message_id);
}

fn copyable_pinned_text(store: ClientStore, msg: &ChatMessageItem) -> String {
    let raw = msg.body.trim();
    if !raw.is_empty() {
        raw.to_string()
    } else if let Some(first) = msg.attachments.first()
        && !first.name.trim().is_empty()
    {
        first.name.clone()
    } else {
        triage_message_preview(store, msg)
    }
}

pub(crate) fn resolve_pinned_sender_title(
    store: ClientStore,
    msg: &ChatMessageItem,
) -> Option<String> {
    if msg.is_webhook {
        return None;
    }
    let unset = store.t("settingsAccountTitleUnset");
    let is_me = msg.sender_id.is_some() && msg.sender_id == store.current_user_id.get_untracked();
    let from_member = store.member_index_memo.with_untracked(|idx| {
        idx.resolve(msg.sender_id, &msg.sender_name).and_then(|m| {
            let t = m.title.trim();
            (!t.is_empty() && t != unset).then(|| t.to_string())
        })
    });
    from_member
        .or_else(|| {
            is_me.then(|| {
                store.current_user_title.with_untracked(|mt| {
                    let t = mt.trim();
                    (!t.is_empty() && t != unset).then(|| t.to_string())
                })
            })?
        })
        .or_else(|| {
            msg.sender_title
                .as_deref()
                .map(str::trim)
                .filter(|t| !t.is_empty() && *t != unset)
                .map(ToOwned::to_owned)
        })
}

pub(crate) fn render_att_thumb(
    store: ClientStore,
    item: &AttachmentItem,
    sz: f32,
    rad: f32,
) -> View {
    let is_img = att::is_raster_image_attachment(&item.name, &item.mime);
    let is_vid = !is_img && att::is_video_attachment(&item.name, &item.mime);
    if is_img || is_vid {
        let fid = item.id;
        let req_mime = if is_vid {
            att::effective_video_mime(&item.name, &item.mime).to_string()
        } else {
            item.mime.clone()
        };
        if store.is_live_connected_untracked() {
            crate::live_api::resolve_file_media_url(store, fid, "thumbnail", &req_mime);
        }
        let m_src = computed(move || {
            let resolved = if is_vid {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Thumbnail))
            } else {
                store
                    .resolved_file_urls
                    .watch((fid, MediaVariant::Original))
                    .or_else(|| {
                        store
                            .resolved_file_urls
                            .watch((fid, MediaVariant::Thumbnail))
                    })
            };
            resolved
                .map(ImageSrc::from)
                .or_else(|| store.thumbhash_srcs.watch(fid))
        });
        let has_src = computed(move || m_src.with(Option::is_some));
        let bg = if is_vid {
            P::video_poster_bg()
        } else {
            P::brand_surface()
        };
        let play_circle_sz = (sz * 0.52).clamp(13.0, 22.0);
        let play_ic_sz = (play_circle_sz * 0.52).clamp(7.0, 11.0);
        let mut tile = view()
            .relative()
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(rad))
            .bg(bg)
            .overflow_hidden()
            .child(dynamic(move || {
                if has_src.get() {
                    image(move || m_src.get().unwrap_or_else(|| ImageSrc::from("")))
                        .size_full()
                        .object_fit(ResizeMode::Cover)
                        .into_element()
                } else {
                    center_v(view().size_full())
                        .child(tide_icon(
                            if is_vid { I::Play } else { I::Image },
                            (sz * 0.46).clamp(10.0, 19.0),
                            if is_vid {
                                P::lightbox_ink()
                            } else {
                                P::on_brand()
                            },
                        ))
                        .into_element()
                }
            }));
        if is_vid {
            tile = tile.child(when(
                move || has_src.get(),
                move || {
                    center_v(
                        view()
                            .absolute()
                            .inset_0()
                            .pointer_events(PointerEvents::None),
                    )
                    .child(
                        center_v(
                            view()
                                .w(px(play_circle_sz))
                                .h(px(play_circle_sz))
                                .rounded(px(R::FULL))
                                .bg(P::media_play_circle_bg())
                                .border_1()
                                .border_color(P::media_play_circle_border())
                                .pl(px(1.0)),
                        )
                        .child(tide_icon(
                            I::Play,
                            play_ic_sz,
                            P::lightbox_ink(),
                        )),
                    )
                },
            ));
        }
        return tile;
    }
    let st = att::file_badge_style(&item.name, &item.mime);
    center_v(
        view()
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(rad))
            .bg(st.bg)
            .border_1()
            .border_color(st.border),
    )
    .child(tide_icon(st.icon, (sz * 0.52).clamp(12.0, 18.0), st.fg))
}

fn render_attachment_only_strip(
    store: ClientStore,
    mid: Uuid,
    attachments: &[AttachmentItem],
    text_scale: f32,
) -> View {
    let Some(first) = attachments.first() else {
        return view();
    };
    let is_img = att::is_raster_image_attachment(&first.name, &first.mime);
    let is_vid = !is_img && att::is_video_attachment(&first.name, &first.mime);
    let thumb = render_att_thumb(
        store,
        first,
        if is_img || is_vid { 44.0 } else { 38.0 },
        7.0,
    );
    let title_str = if first.name.trim().is_empty() {
        store.tr("attachmentOnly")
    } else {
        first.name.clone()
    };
    let size_str = att::format_file_size(first.size_bytes);
    let sub_str = if is_img {
        let badge = store.tr("pinnedImageAttachmentBadge");
        match (first.width, first.height) {
            (Some(w), Some(h)) if w > 0 && h > 0 => {
                format!("{w} \u{00D7} {h} \u{00B7} {size_str} \u{00B7} {badge}")
            }
            _ => format!("{size_str} \u{00B7} {badge}"),
        }
    } else {
        let st = att::file_badge_style(&first.name, &first.mime);
        if st.short_label.is_empty() {
            size_str
        } else {
            format!("{} \u{00B7} {size_str}", st.short_label)
        }
    };
    let title_sz = T::scaled(12.5, text_scale);
    let sub_sz = T::scaled(11.0, text_scale);
    let mut row = ui_row(10.0)
        .test_id(&format!(
            "{}-{mid}",
            if is_img {
                "pinned-media-strip"
            } else {
                "pinned-file-strip"
            }
        ))
        .w_full()
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(thumb)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    tsb(title_str, title_sz, P::ink())
                        .line_height(px(T::scaled_line_height(16.0, text_scale)))
                        .truncate(),
                )
                .child(
                    tc(sub_str, sub_sz, P::ink3())
                        .line_height(px(T::scaled_line_height(15.0, text_scale)))
                        .tabular_nums()
                        .truncate(),
                ),
        );
    if attachments.len() > 1 {
        let extra = format!("+{}", attachments.len() - 1);
        row = row.child(
            center_v(
                view()
                    .flex_shrink_0()
                    .h(px(20.0))
                    .px(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tsb(extra, 11.0, P::ink3()).tabular_nums()),
        );
    }
    row
}

fn render_inline_attachment_chip(
    store: ClientStore,
    mid: Uuid,
    attachments: &[AttachmentItem],
    compact: bool,
) -> View {
    let Some(first) = attachments.first() else {
        return view();
    };
    let thumb = render_att_thumb(store, first, 22.0, 4.0);
    let name_str = if first.name.trim().is_empty() {
        store.tr_plural("attachmentCount", attachments.len() as i64, &[])
    } else {
        first.name.clone()
    };
    let size_str = att::format_file_size(first.size_bytes);
    let mut chip = ui_row(6.0)
        .test_id(&format!("pinned-att-chip-{mid}"))
        .max_w(px(if compact { 230.0 } else { 220.0 }))
        .pl(px(4.0))
        .pr(px(8.0))
        .py(px(3.5))
        .rounded(px(7.0))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(thumb)
        .child(
            tm(name_str, 11.0, P::ink())
                .line_height(px(15.0))
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(
            tc(size_str, 11.0, P::ink3())
                .line_height(px(15.0))
                .flex_shrink_0()
                .tabular_nums(),
        );
    if attachments.len() > 1 {
        let extra = format!("+{}", attachments.len() - 1);
        chip = chip.child(
            tsb(extra, 11.0, P::accent())
                .line_height(px(15.0))
                .flex_shrink_0()
                .tabular_nums(),
        );
    }
    chip
}

fn pinned_loading_skeleton(compact: bool, reduce_motion: bool) -> View {
    let col = (0..3).fold(
        ui_col(10.0)
            .test_id("pinned-loading-skeleton")
            .w_full()
            .pt(px(if compact { 12.0 } else { 10.0 }))
            .pb(px(16.0)),
        |col, idx| {
            let mut card = ui_col(9.0)
                .w_full()
                .p(px(if compact { 13.0 } else { 12.0 }))
                .rounded(px(if compact { R::LG } else { R::MD }))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .child(
                    ui_row(9.0)
                        .w_full()
                        .child(
                            view()
                                .flex_shrink_0()
                                .w(px(if compact { 32.0 } else { 28.0 }))
                                .h(px(if compact { 32.0 } else { 28.0 }))
                                .rounded(px(if compact { 9.0 } else { 8.0 }))
                                .bg(P::well()),
                        )
                        .child(
                            ui_col(5.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(
                                    view()
                                        .w(relative(match idx {
                                            0 => 0.46,
                                            1 => 0.58,
                                            _ => 0.42,
                                        }))
                                        .h(px(11.0))
                                        .rounded(px(5.0))
                                        .bg(P::well()),
                                )
                                .child(
                                    view()
                                        .w(relative(0.32))
                                        .h(px(9.0))
                                        .rounded(px(4.0))
                                        .bg(P::subtle()),
                                ),
                        ),
                )
                .child(
                    view()
                        .w(relative(0.94))
                        .h(px(11.0))
                        .rounded(px(5.0))
                        .bg(P::well()),
                )
                .child(
                    view()
                        .w(relative(if idx == 1 { 0.80 } else { 0.68 }))
                        .h(px(11.0))
                        .rounded(px(5.0))
                        .bg(P::well()),
                );
            if idx == 0 {
                card = card.child(
                    view()
                        .w_full()
                        .h(px(44.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line()),
                );
            }
            col.child(card)
        },
    );
    skeleton_pulse(col, reduce_motion)
}

fn empty_pinned_state(store: ClientStore, compact: bool) -> View {
    center_v(
        view()
            .test_id("pinned-pane-empty")
            .w_full()
            .flex_1()
            .pl(move || {
                px(24.0
                    + if compact {
                        store.viewport_chrome_memo.get().safe_left
                    } else {
                        0.0
                    })
            })
            .pr(move || {
                px(24.0
                    + if compact {
                        store.viewport_chrome_memo.get().safe_right
                    } else {
                        0.0
                    })
            })
            .pt(px(44.0))
            .pb(move || {
                px(44.0
                    + if compact {
                        store.viewport_chrome_memo.get().safe_bottom
                    } else {
                        0.0
                    })
            }),
    )
    .child(
        ui_col(0.0)
            .max_w(px(260.0))
            .items_center()
            .child(
                center_v(
                    view()
                        .w(px(48.0))
                        .h(px(48.0))
                        .rounded(px(14.0))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tide_icon(I::Pin, 22.0, P::ink3())),
            )
            .child(
                view().pt(px(12.0)).child(
                    tsb(store.tr("noPinnedItems"), 14.0, P::ink())
                        .text_center()
                        .line_height(px(20.0)),
                ),
            )
            .child(
                view().pt(px(5.0)).child(
                    tc(store.tr("pinnedHint"), 12.0, P::ink3())
                        .text_center()
                        .line_height(px(18.0)),
                ),
            ),
    )
}

fn desktop_pinned_context_menu(
    store: ClientStore,
    anchor: &ElementRef,
    msg: ChatMessageItem,
    skip_enter: bool,
    close: impl Fn() + Copy + 'static,
) -> Overlay {
    let (mid, cid) = (msg.id, msg.channel_id);
    let copy_val = copyable_pinned_text(store, &msg);
    let free_val = copy_val.clone();
    let spec = ContextMenuSpec::new(format!("pinned-ctx-menu-{mid}"), 224.0)
        .group(ContextMenuGroup::unnamed(vec![
            ContextMenuRow::action(
                format!("pinned-ctx-jump-{mid}"),
                I::ArrowUpRight,
                store.tr("jumpToMessage"),
                move || {
                    close();
                    open_pinned_item(store, cid, mid);
                },
            ),
            ContextMenuRow::action(
                format!("pinned-ctx-copy-{mid}"),
                I::Copy,
                store.tr("copyText"),
                move || {
                    close();
                    copy_clip(store, copy_val.clone());
                },
            )
            .with_shortcut("\u{2318}C"),
            ContextMenuRow::action(
                format!("pinned-ctx-free-copy-{mid}"),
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
        ]))
        .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
            format!("pinned-ctx-unpin-{mid}"),
            I::PinOff,
            store.tr("unpinMessage"),
            move || {
                close();
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.unpin_message(mid);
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

fn render_pinned_card_inner(
    store: ClientStore,
    msg: &ChatMessageItem,
    compact: bool,
    text_scale: f32,
    desktop_hovered: Option<Signal<bool>>,
) -> View {
    let mid = msg.id;
    let meta = store.pinned_meta_for(mid);
    let active_cid = store.active_channel_id.get_untracked();
    let ch_label = if msg.channel_id != active_cid {
        format_triage_channel_label(
            store,
            msg.channel_id,
            meta.as_ref().map(|m| m.channel_name.as_str()),
        )
    } else {
        String::new()
    };
    let (sender, av_url) = resolve_sender_display(store, msg);
    let title_opt = resolve_pinned_sender_title(store, msg);
    let av = render_sender_avatar(
        store,
        msg,
        &sender,
        av_url.as_deref(),
        if compact { 32.0 } else { 28.0 },
    );
    let time_str = format_chat_time(msg.created_at);
    let pinned_dt = meta.as_ref().map_or(msg.created_at, |m| m.pinned_at);
    let rel_day = format_relative_day(store, pinned_dt, Utc::now());
    let mut submeta_str = store.tr_args("pinnedAtMeta", &[("time", &rel_day)]);
    if !ch_label.is_empty() {
        submeta_str.push_str(" \u{00B7} ");
        submeta_str.push_str(&ch_label);
    }

    let sender_sz = T::scaled(if compact { 14.0 } else { 13.0 }, text_scale);
    let sender_lh = T::scaled_line_height(if compact { 19.0 } else { 17.0 }, text_scale);
    let time_sz = T::scaled(11.0, text_scale);
    let time_lh = T::scaled_line_height(15.0, text_scale);

    let is_touch = store.viewport.get_untracked().is_touch;
    let mut author_line = ui_row(5.0).w_full().min_w(px(0.0)).flex_wrap().child(
        tsb(sender, sender_sz, P::ink())
            .line_height(px(sender_lh))
            .min_w(px(0.0))
            .truncate(),
    );
    if title_opt.is_some() {
        author_line = author_line.child(render_sender_title_badge(
            msg.sender_id,
            title_opt.as_deref(),
        ));
    }
    author_line = author_line.child(
        tc(time_str, time_sz, P::ink3())
            .line_height(px(time_lh))
            .flex_shrink_0()
            .tabular_nums(),
    );
    if msg.edited {
        author_line = author_line.child(render_compact_edited_tag(
            store,
            &format!("pinned-edited-{mid}"),
            msg.edited_at,
            text_scale,
            is_touch,
        ));
    }

    let submeta_line = ui_row(4.0)
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .child(tide_icon(I::Pin, 11.0, P::ink3()))
        .child(
            tc(submeta_str, time_sz, P::ink3())
                .line_height(px(time_lh))
                .min_w(px(0.0))
                .truncate(),
        );

    let hdr_row = ui_row(9.0)
        .w_full()
        .min_w(px(0.0))
        .pr(px(if compact { 36.0 } else { 0.0 }))
        .child(av)
        .child(
            ui_col(1.5)
                .flex_1()
                .min_w(px(0.0))
                .child(author_line)
                .child(submeta_line),
        );

    let body_sz = T::scaled(if compact { 14.5 } else { 13.0 }, text_scale);
    let body_lh = T::scaled_line_height(if compact { 21.5 } else { 19.5 }, text_scale);
    let has_text = !msg.body.trim().is_empty();
    let has_atts = !msg.attachments.is_empty();

    let mut card_col = ui_col(if compact { 9.0 } else { 8.0 })
        .w_full()
        .min_w(px(0.0))
        .child(hdr_row);

    if has_text {
        card_col = card_col.child(render_pinned_markdown_preview(
            store,
            mid,
            msg.body.clone(),
            body_sz,
            body_lh,
        ));
    } else if has_atts {
        card_col = card_col.child(render_attachment_only_strip(
            store,
            mid,
            &msg.attachments,
            text_scale,
        ));
    }

    let show_inline_att = has_text && has_atts;
    let show_replies = msg.reply_count > 0;
    let show_footer = show_inline_att || show_replies || !compact;
    if show_footer {
        let mut chips = ui_row(6.0).flex_1().min_w(px(0.0)).flex_wrap();
        if show_inline_att {
            chips = chips.child(render_inline_attachment_chip(
                store,
                mid,
                &msg.attachments,
                compact,
            ));
        }
        if show_replies {
            let reply_lbl = store.tr_plural("replyCount", msg.reply_count as i64, &[]);
            chips = chips.child(
                ui_row(4.0)
                    .test_id(&format!("pinned-reply-chip-{mid}"))
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(7.0))
                    .bg(P::accent_soft())
                    .child(tide_icon(I::Threads, 12.0, P::accent()))
                    .child(
                        tsb(reply_lbl, 11.0, P::accent())
                            .line_height(px(15.0))
                            .tabular_nums(),
                    ),
            );
        }
        let mut footer = ui_row(8.0)
            .w_full()
            .pt(px(2.0))
            .justify_between()
            .child(chips);
        if !compact {
            let hint_fg = move || {
                if desktop_hovered.is_some_and(|h| h.get()) {
                    P::accent()
                } else {
                    P::ink3()
                }
            };
            footer = footer.child(
                ui_row(3.0)
                    .flex_shrink_0()
                    .child(
                        tm(store.tr("pinnedViewOriginal"), 11.0, P::ink3())
                            .text_color(hint_fg)
                            .line_height(px(15.0)),
                    )
                    .child(tide_icon(I::ArrowUpRight, 12.0, hint_fg)),
            );
        }
        card_col = card_col.child(footer);
    }

    card_col
}

fn render_desktop_pinned_card(
    store: ClientStore,
    msg: ChatMessageItem,
    open_ctx: Signal<Option<Uuid>>,
    ctx_anim: PopoverAnimGuard<Uuid>,
    text_scale: f32,
    hover_gate: crate::message_stream::StreamHoverGate,
) -> View {
    let (mid, cid) = (msg.id, msg.channel_id);
    let hovered = signal(false);
    let content = render_pinned_card_inner(store, &msg, false, text_scale, Some(hovered));

    let more_ref = element_ref();
    let more_anch = more_ref;
    let msg_ctx = msg;
    let ctx_pop = when(
        move || open_ctx.get() == Some(mid),
        move || {
            desktop_pinned_context_menu(
                store,
                &more_anch,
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

    let open_area = ui_pressable(&format!("pinned-item-{mid}"), move || {
        open_ctx.set(None);
        open_pinned_item(store, cid, mid);
    })
    .w_full()
    .px(px(13.0))
    .py(px(12.0))
    .on_context_menu(move |_: &ContextMenuEvent| {
        open_ctx.set(Some(mid));
    })
    .child(content);

    let jump_btn = ui_pressable(&format!("pinned-jump-{mid}"), move || {
        open_ctx.set(None);
        open_pinned_item(store, cid, mid);
    })
    .h(px(26.0))
    .px(px(7.0))
    .rounded(px(R::XS))
    .hover(|s| s.bg(P::subtle()))
    .flex_row()
    .items_center()
    .gap(px(3.5))
    .tooltip(oarchat_tooltip(store.t("jumpToMessage")))
    .child(tide_icon(I::ArrowUpRight, 13.0, P::ink2()))
    .child(tm(store.tr("pinnedJumpShort"), 11.0, P::ink2()).line_height(px(14.0)));

    let unpin_btn = center_v(
        ui_pressable(&format!("pinned-unpin-{mid}"), move || {
            open_ctx.set(None);
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.unpin_message(mid);
        })
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(R::XS))
        .hover(|s| s.bg(P::red_soft())),
    )
    .tooltip(oarchat_tooltip(store.t("unpinMessage")))
    .child(tide_icon(I::PinOff, 13.0, P::ink2()));

    let more_btn = center_v(with_icon_btn_feedback(
        ui_pressable(&format!("pinned-more-{mid}"), move || {
            if open_ctx.get_untracked() == Some(mid) {
                open_ctx.set(None);
            } else {
                open_ctx.set(Some(mid));
            }
        })
        .element_ref(&more_ref)
        .w(px(26.0))
        .h(px(26.0))
        .rounded(px(R::XS)),
        false,
    ))
    .tooltip(oarchat_tooltip(store.t("settingsMembersMoreActions")))
    .child(tide_icon(I::MoreHoriz, 14.0, P::ink2()));

    // Keep hover bar mounted & visible while its popup menu is open (`AGENTS.md`).
    let hover_bar = ui_row(2.0)
        .test_id(&format!("pinned-hover-bar-{mid}"))
        .absolute()
        .top(px(8.0))
        .right(px(8.0))
        .p(px(2.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .shadow_sm()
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
        .child(jump_btn)
        .child(unpin_btn)
        .child(more_btn);

    #[allow(unused_mut)]
    let mut card = view()
        .test_id(&format!("pinned-card-{mid}"))
        .relative()
        .w_full()
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if hovered.get() || open_ctx.get() == Some(mid) {
                P::line_strong()
            } else {
                P::line()
            }
        })
        .overflow_hidden()
        .on_mouse_enter(move |_: &MouseEvent| hover_gate.enter_item(mid, hovered))
        .on_mouse_leave(move |_: &MouseEvent| hover_gate.leave_item(mid, hovered))
        .child(open_area)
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

fn render_mobile_pinned_card(store: ClientStore, msg: ChatMessageItem, text_scale: f32) -> View {
    let (mid, cid) = (msg.id, msg.channel_id);
    let content = render_pinned_card_inner(store, &msg, true, text_scale, None);

    let open_area = with_row_press_feedback(
        ui_pressable(&format!("pinned-item-{mid}"), move || {
            open_pinned_item(store, cid, mid);
        })
        .w_full()
        .px(px(14.0))
        .pt(px(13.0))
        .pb(px(12.0)),
        store,
    )
    .on_long_press(move |_: &()| {
        store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
        store.overlay.set(Some(Ov::PinnedActionSheet(mid)));
    })
    .on_context_menu(move |_: &ContextMenuEvent| {
        store.overlay.set(Some(Ov::PinnedActionSheet(mid)));
    })
    .child(content);

    // Quiet `⋯` button (`>= 44×44pt` hit area) opening the grouped bottom action sheet
    // instead of exposing a naked `×` unpin button that is easy to mis-tap while scrolling.
    let more_btn = center_v(with_icon_btn_feedback_store(
        ui_pressable(&format!("pinned-more-{mid}"), move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::PinnedActionSheet(mid)));
        })
        .absolute()
        .top(px(4.0))
        .right(px(4.0))
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::MD)),
        store,
    ))
    .tooltip(oarchat_tooltip(store.t("settingsMembersMoreActions")))
    .child(tide_icon(I::MoreHoriz, 18.0, P::ink3()));

    view()
        .test_id(&format!("pinned-card-{mid}"))
        .relative()
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(open_area)
        .child(more_btn)
}

/// Mobile bottom `OarChatModalSheet` for a Pinned item (`jumpToMessage`,
/// `copyText`, `nshCtxFreeCopy`, and a visually isolated danger `unpinMessage` group).
pub(crate) fn overlay_pinned_action_sheet(store: ClientStore, message_id: Uuid) -> View {
    let vp = store.viewport.get_untracked();
    let close = move || store.overlay.set(None);
    let msg_opt = store
        .pinned_items
        .with_untracked(|list| list.iter().find(|m| m.id == message_id).cloned())
        .or_else(|| {
            store
                .messages
                .with_untracked(|list| list.iter().find(|m| m.id == message_id).cloned())
        });
    let Some(msg) = msg_opt else {
        if store.overlay.get_untracked()
            == Some(crate::state::ActiveOverlay::PinnedActionSheet(message_id))
        {
            store.overlay.set(None);
        }
        return view();
    };
    let cid = msg.channel_id;
    let copy_val = copyable_pinned_text(store, &msg);
    let free_val = copy_val.clone();
    let (sender, av_url) = resolve_sender_display(store, &msg);
    let time_str = format_chat_time(msg.created_at);
    let ctx_av = render_sender_avatar(store, &msg, &sender, av_url.as_deref(), 36.0);
    let ctx_lbl = store.tr_args(
        "pinnedSheetContext",
        &[("sender", &sender), ("time", &time_str)],
    );

    let mut spec = BottomSheetSpec::new("pinned-action-sheet")
        .header(SheetHeader::with_thumb(
            ctx_av,
            sender,
            Some(ctx_lbl),
            Some("pinned-action-sheet-close".to_string()),
            store.tr("close"),
        ))
        .group(vec![
            SheetRow::action(
                "pinned-sheet-jump",
                I::ArrowUpRight,
                store.tr("jumpToMessage"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    open_pinned_item(store, cid, message_id);
                },
            ),
            SheetRow::action(
                "pinned-sheet-copy-text",
                I::Copy,
                store.tr("copyText"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    close();
                    copy_clip(store, copy_val.clone());
                },
            ),
            SheetRow::action(
                "pinned-sheet-free-copy",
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
        .group(vec![SheetRow::danger(
            "pinned-sheet-unpin",
            I::PinOff,
            store.tr("unpinMessage"),
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                close();
                store.unpin_message(message_id);
            },
        )]);
    if msg.edited {
        spec = spec.footnote(format_edited_tooltip(store, msg.edited_at));
    }

    oarchat_bottom_sheet_overlay(
        Some("pinned-action-sheet-backdrop"),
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

/// Unified Desktop & Mobile Pinned Messages pane implementing the approved
/// Quiet Precision v5.0 pinned-messages panel design.
pub fn pinned_pane_view(store: ClientStore) -> View {
    let open_ctx: Signal<Option<Uuid>> = signal(None);
    let ctx_anim = PopoverAnimGuard::new(open_ctx);

    let data_memo = computed(move || {
        let _loc = store.locale.get();
        let _meta_watch = store.pinned_meta.get();
        let _chs_watch = store.channels.get();
        let cid = store.active_channel_id.get();
        let loading = store.pinned_loading.get();
        let items = store.merged_pinned_for_channel(cid);
        (Arc::new(items), loading, cid)
    });

    // Offload Markdown AST parsing & image thumbnail resolution to background threads
    // so the Engine/UI thread never blocks while rendering rich pinned cards.
    effect(move || {
        let (items, _, _) = data_memo.get();
        let live = store.is_live_connected_untracked();
        let mut unparsed = Vec::new();
        let mut media = Vec::new();
        let mut ths = Vec::new();
        for m in items.iter() {
            if !m.body.trim().is_empty() {
                let k = ClientStore::markdown_content_key(&m.body);
                if !store.parsed_markdown_cache.contains_key_untracked(&k) {
                    unparsed.push((k, m.body.clone()));
                }
            }
            if live {
                for a in m.attachments.iter().take(2) {
                    if att::is_raster_image_attachment(&a.name, &a.mime) {
                        media.push((a.id, "thumbnail", a.mime.clone()));
                    } else if att::is_video_attachment(&a.name, &a.mime) {
                        media.push((
                            a.id,
                            "thumbnail",
                            att::effective_video_mime(&a.name, &a.mime).to_string(),
                        ));
                    }
                    if let Some(ref th) = a.thumbhash
                        && !th.is_empty()
                    {
                        ths.push((a.id, th.clone()));
                    }
                }
            }
        }
        schedule_markdown_parse(store, unparsed);
        for (id, var, mime) in media {
            crate::live_api::resolve_file_media_url(store, id, var, &mime);
        }
        for (id, th) in ths {
            crate::live_api::decode_thumbhash_async(store, id, th);
        }
    });

    let hdr = dynamic(move || {
        let _loc = store.locale.get();
        let compact = store.viewport_flags_memo.get().is_compact_shell;
        let (items, _, cid) = data_memo.get();
        let count_s = items.len().to_string();

        let leading = if compact {
            center_v(with_icon_btn_feedback_store(
                ui_pressable("right-panel-close", move || {
                    store.pop_mobile_screen(move || store.right_panel.set(RP::None));
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
                store,
            ))
            .tooltip(oarchat_tooltip(store.t("back")))
            .child(tide_icon(I::ArrowLeft, 20.0, P::ink2()))
        } else {
            view()
                .flex_shrink_0()
                .child(tide_icon(I::Pin, 15.0, P::ink3()))
        };

        let title_group = ui_row(7.0)
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(
                tb(
                    store.tr("pinnedTitle"),
                    if compact { 16.0 } else { 14.0 },
                    P::ink(),
                )
                .line_height(px(if compact { 20.0 } else { 18.0 }))
                .min_w(px(0.0))
                .truncate(),
            )
            .child(
                center_v(
                    view()
                        .test_id("pinned-header-count")
                        .flex_shrink_0()
                        .min_w(px(20.0))
                        .h(px(20.0))
                        .px(px(6.5))
                        .rounded(px(R::FULL))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tsb(count_s, 11.0, P::ink3()).tabular_nums()),
            );

        let left = ui_row(if compact { 2.0 } else { 7.0 })
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(leading)
            .child(title_group);

        let right = if compact {
            let ch_lbl = format_triage_channel_label(store, cid, None);
            if ch_lbl.is_empty() {
                view()
            } else {
                view()
                    .test_id("pinned-mobile-channel-tag")
                    .flex_shrink_0()
                    .max_w(px(120.0))
                    .pr(px(8.0))
                    .child(tc(ch_lbl, 12.0, P::ink3()).line_height(px(16.0)).truncate())
            }
        } else {
            center_v(with_icon_btn_feedback(
                ui_pressable("right-panel-close", move || {
                    store.right_panel.set(RP::None);
                })
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::SM)),
                false,
            ))
            .tooltip(oarchat_tooltip(store.t("close")))
            .child(tide_icon(I::Close, 16.0, P::ink3()))
        };

        let bar = ui_row(if compact { 4.0 } else { 8.0 })
            .test_id("right-inspector-header")
            .flex_shrink_0()
            .w_full()
            .bg(if compact { P::surface() } else { P::sheet_bg() })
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
            bar.h(px(52.0)).px(px(14.0)).window_drag(true)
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
                P::sheet_bg()
            }
        })
        .child(dynamic(move || {
            let _loc = store.locale.get();
            let vf = store.viewport_flags_memo.get();
            let compact = vf.is_compact_shell;
            let text_scale = (vf.text_scale_pct as f32) / 100.0;
            let (items, loading, _) = data_memo.get();
            if loading && items.is_empty() {
                let skel =
                    pinned_loading_skeleton(compact, store.viewport.get_untracked().reduce_motion);
                let wrapped = if compact {
                    view()
                        .w_full()
                        .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
                        .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
                        .pb(move || px(store.viewport_chrome_memo.get().safe_bottom))
                        .child(skel)
                } else {
                    view().w_full().px(px(12.0)).child(skel)
                };
                return scroll()
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(compact)
                    .scrollbar(if compact {
                        ScrollbarSetting::Hidden
                    } else {
                        ScrollbarSetting::Shown
                    })
                    .child(wrapped)
                    .into_element();
            }
            if items.is_empty() {
                return empty_pinned_state(store, compact).into_element();
            }
            if compact {
                if items.len() > 24 {
                    let items_c = items.clone();
                    let items_k = items.clone();
                    let total = items.len();
                    let lst = list(total, move |pos: Position| {
                        let i = pos.index();
                        items_c.get(i).cloned().map_or_else(view, |m| {
                            let is_first = i == 0;
                            let is_last = i + 1 == total;
                            view()
                                .w_full()
                                .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
                                .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
                                .pt(px(if is_first { 12.0 } else { 0.0 }))
                                .pb(move || {
                                    px(if is_last {
                                        20.0 + store.viewport_chrome_memo.get().safe_bottom
                                    } else {
                                        10.0
                                    })
                                })
                                .child(render_mobile_pinned_card(store, m, text_scale))
                        })
                    })
                    .key_at(move |i| items_k.get(i).map_or_else(Uuid::nil, |m| m.id))
                    .estimated_item_size(px(128.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .scrollbar(false)
                    .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                    .size_full();
                    return view()
                        .test_id("pinned-mobile-list")
                        .size_full()
                        .child(lst)
                        .into_element();
                }
                let mut stack = ui_col(10.0)
                    .test_id("pinned-mobile-list")
                    .w_full()
                    .pl(move || px(14.0 + store.viewport_chrome_memo.get().safe_left))
                    .pr(move || px(14.0 + store.viewport_chrome_memo.get().safe_right))
                    .pt(px(12.0))
                    .pb(move || px(20.0 + store.viewport_chrome_memo.get().safe_bottom));
                for item in items.iter() {
                    stack = stack.child(render_mobile_pinned_card(store, item.clone(), text_scale));
                }
                return scroll()
                    .key("pinned-mobile-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(true)
                    .scrollbar(ScrollbarSetting::Hidden)
                    .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                    .child(stack)
                    .into_element();
            }
            let hover_gate =
                crate::message_stream::StreamHoverGate::new(nsh_core::prelude::Owner::current());
            if items.len() > 24 {
                let items_c = items.clone();
                let items_k = items.clone();
                let total = items.len();
                let lst = list(total, move |pos: Position| {
                    let i = pos.index();
                    items_c.get(i).cloned().map_or_else(view, |m| {
                        let is_first = i == 0;
                        let is_last = i + 1 == total;
                        view()
                            .w_full()
                            .px(px(12.0))
                            .pt(px(if is_first { 12.0 } else { 0.0 }))
                            .pb(px(if is_last { 18.0 } else { 10.0 }))
                            .child(render_desktop_pinned_card(
                                store, m, open_ctx, ctx_anim, text_scale, hover_gate,
                            ))
                    })
                })
                .key_at(move |i| items_k.get(i).map_or_else(Uuid::nil, |m| m.id))
                .estimated_item_size(px(116.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                .on_scroll(move |ev: &ScrollEvent| {
                    hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .size_full();
                view()
                    .test_id("pinned-desktop-list")
                    .size_full()
                    .child(lst)
                    .into_element()
            } else {
                let mut stack = ui_col(10.0)
                    .test_id("pinned-desktop-list")
                    .w_full()
                    .px(px(12.0))
                    .pt(px(12.0))
                    .pb(px(18.0));
                for item in items.iter() {
                    stack = stack.child(render_desktop_pinned_card(
                        store,
                        item.clone(),
                        open_ctx,
                        ctx_anim,
                        text_scale,
                        hover_gate,
                    ));
                }
                scroll()
                    .key("pinned-desktop-scroll")
                    .size_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                    .on_scroll(move |ev: &ScrollEvent| {
                        hover_gate.on_scroll_offset(ev.offset.y.0);
                    })
                    .child(stack)
                    .into_element()
            }
        }));

    view()
        .test_id("right-inspector-panel")
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .flex_col()
        .bg(move || {
            if store.viewport_flags_memo.get().is_compact_shell {
                P::canvas()
            } else {
                P::sheet_bg()
            }
        })
        .child(hdr)
        .child(body)
}
