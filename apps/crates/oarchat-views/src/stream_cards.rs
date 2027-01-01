//! Pure-Rust NSH rendering for OarChat V1.0–V1.2 stream enhancements:
//! - Minimal 4-template Structured Cards (`kv_summary`, `status_alert`, `kpi_metric`, `action_card`)
//! - Email-to-Channel clean email card + expandable inline Reply-by-Email composer
//! - Internal `/note` visibility badge (`Only visible to team members`)
//! - Dismissible Ephemeral message dock (`Only visible to you`, in-memory only)
//! - Channel scheduled-messages quiet banner strip

use crate::integrations_api;
use crate::state::{ActiveOverlay, ClientStore, EphemeralMessageItem};
use nsh_core::element::SubmitBehavior;
use nsh_core::prelude::*;
use oarchat_protocol::{
    CARD_TEMPLATE_ACTION_CARD, CARD_TEMPLATE_KPI_METRIC, CARD_TEMPLATE_KV_SUMMARY,
    CARD_TEMPLATE_STATUS_ALERT, EmailMessageMetaDto, StructuredCardDto,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    oarchat_button, oarchat_textarea, tide_icon, ui_col, ui_pressable, ui_row, ui_txt,
};
use uuid::Uuid;

fn tone_accent_color(tone: Option<&str>) -> AdaptiveColor {
    match tone.unwrap_or("neutral") {
        "success" | "green" => P::green(),
        "warning" | "amber" => P::amber(),
        "danger" | "red" => P::red(),
        "accent" => P::accent(),
        _ => P::line_strong(),
    }
}

fn tone_badge_colors(tone: Option<&str>) -> (AdaptiveColor, AdaptiveColor, AdaptiveColor) {
    match tone.unwrap_or("neutral") {
        "success" | "green" => (P::green_soft(), P::green_border(), P::green_text()),
        "warning" | "amber" => (P::amber_soft(), P::amber_border(), P::amber_text()),
        "danger" | "red" => (P::red_soft(), P::red(), P::red()),
        "accent" => (P::accent_soft(), P::accent_border(), P::accent()),
        _ => (P::subtle(), P::line(), P::ink2()),
    }
}

pub(crate) fn render_structured_card_view(
    store: ClientStore,
    message_id: Option<Uuid>,
    card: &StructuredCardDto,
    touch: bool,
) -> View {
    let profile = store.viewport.get_untracked();
    let accent = tone_accent_color(card.tone.as_deref());
    let (bg_b, bd_b, fg_b) = tone_badge_colors(card.tone.as_deref());
    let test_id = match message_id {
        Some(mid) => format!("structured-card-{mid}"),
        None => "structured-card-ephemeral".to_string(),
    };

    let mut hdr = ui_row(8.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            ui_txt(
                card.title.clone(),
                T::SUBHEAD,
                FontWeight::SEMIBOLD,
                P::ink(),
            )
            .line_height(px(20.0)),
        );
    if let Some(ref b) = card.badge
        && !b.trim().is_empty()
    {
        hdr = hdr.child(
            view()
                .px(px(6.0))
                .py(px(2.0))
                .rounded(px(R::XS))
                .bg(bg_b)
                .border_1()
                .border_color(bd_b)
                .child(
                    ui_txt(b.clone(), 11.0, FontWeight::SEMIBOLD, fg_b)
                        .font_family(F::MONO)
                        .line_height(px(14.0)),
                ),
        );
    }

    let mut body_col = ui_col(8.0).flex_1().min_w(px(0.0)).child(hdr);
    if let Some(ref sub) = card.subtitle
        && !sub.trim().is_empty()
    {
        body_col = body_col.child(
            text(sub.clone())
                .text_size(px(T::CAPTION))
                .line_height(px(18.0))
                .text_color(P::ink2()),
        );
    }

    match card.template.as_str() {
        CARD_TEMPLATE_KV_SUMMARY => {
            if !card.fields.is_empty() {
                let mut grid = view().w_full().flex_row().flex_wrap().gap(px(10.0));
                for f in &card.fields {
                    let cell = ui_col(2.0)
                        .min_w(px(110.0))
                        .flex_1()
                        .child(
                            ui_txt(f.label.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                .line_height(px(15.0)),
                        )
                        .child(
                            ui_txt(f.value.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                                .line_height(px(18.0)),
                        );
                    grid = grid.child(cell);
                }
                body_col = body_col.child(grid);
            }
        }
        CARD_TEMPLATE_STATUS_ALERT => {
            if !card.status_items.is_empty() {
                let mut list = ui_col(6.0).w_full();
                for item in &card.status_items {
                    let (sbg, sbd, sfg) = tone_badge_colors(Some(item.tone.as_str()));
                    let dot_color = tone_accent_color(Some(item.tone.as_str()));
                    let row = ui_row(8.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .child(
                            ui_row(7.0)
                                .items_center()
                                .child(
                                    view()
                                        .w(px(7.0))
                                        .h(px(7.0))
                                        .rounded(px(R::FULL))
                                        .bg(dot_color),
                                )
                                .child(
                                    ui_txt(
                                        item.label.clone(),
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    )
                                    .line_height(px(18.0)),
                                ),
                        )
                        .child(
                            view()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded(px(R::XS))
                                .bg(sbg)
                                .border_1()
                                .border_color(sbd)
                                .child(
                                    ui_txt(item.value.clone(), 11.0, FontWeight::SEMIBOLD, sfg)
                                        .font_family(F::MONO)
                                        .line_height(px(15.0)),
                                ),
                        );
                    list = list.child(row);
                }
                body_col = body_col.child(list);
            }
        }
        CARD_TEMPLATE_KPI_METRIC => {
            if !card.kpis.is_empty() {
                let mut grid = view().w_full().flex_row().flex_wrap().gap(px(8.0));
                for k in &card.kpis {
                    let mut tile = ui_col(3.0)
                        .min_w(px(110.0))
                        .flex_1()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(
                            ui_txt(k.label.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                .line_height(px(15.0)),
                        )
                        .child(
                            ui_txt(k.value.clone(), 18.0, FontWeight::BOLD, P::ink())
                                .tabular_nums()
                                .line_height(px(23.0)),
                        );
                    if let Some(ref d) = k.delta
                        && !d.trim().is_empty()
                    {
                        let d_tone = match k.delta_tone.as_deref() {
                            Some("positive") => P::green_text(),
                            Some("negative") => P::red(),
                            _ => P::ink3(),
                        };
                        tile = tile.child(
                            ui_txt(d.clone(), 11.0, FontWeight::SEMIBOLD, d_tone)
                                .tabular_nums()
                                .line_height(px(15.0)),
                        );
                    }
                    grid = grid.child(tile);
                }
                body_col = body_col.child(grid);
            }
        }
        CARD_TEMPLATE_ACTION_CARD => {
            if !card.fields.is_empty() {
                let mut grid = view().w_full().flex_row().flex_wrap().gap(px(10.0));
                for f in &card.fields {
                    let cell = ui_col(2.0)
                        .min_w(px(110.0))
                        .flex_1()
                        .child(
                            ui_txt(f.label.clone(), 11.0, FontWeight::MEDIUM, P::ink3())
                                .line_height(px(15.0)),
                        )
                        .child(
                            ui_txt(f.value.clone(), T::CAPTION, FontWeight::SEMIBOLD, P::ink())
                                .line_height(px(18.0)),
                        );
                    grid = grid.child(cell);
                }
                body_col = body_col.child(grid);
            }
            if let Some(ref resolved) = card.resolved {
                let summary = resolved.status_text.clone().unwrap_or_else(|| {
                    store.tr_args(
                        "cardActionResolvedBy",
                        &[
                            ("label", &resolved.action_label),
                            ("actor", &resolved.actor_name),
                        ],
                    )
                });
                body_col = body_col.child(
                    ui_row(6.0)
                        .test_id("card-action-resolved-pill")
                        .w_full()
                        .px(px(10.0))
                        .py(px(6.0))
                        .rounded(px(R::SM))
                        .bg(P::green_soft())
                        .border_1()
                        .border_color(P::green_border())
                        .items_center()
                        .child(tide_icon(I::CheckCircle, 14.0, P::green_text()))
                        .child(
                            ui_txt(summary, T::CAPTION, FontWeight::SEMIBOLD, P::green_text())
                                .line_height(px(18.0)),
                        ),
                );
            } else if message_id.is_some() && !card.actions.is_empty() {
                let mut btn_row = view()
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(8.0))
                    .pt(px(2.0));
                let mid_opt = message_id;
                let inflight = mid_opt
                    .is_some_and(|mid| store.card_action_inflight.with(|s| s.contains(&mid)));
                // Quiet Precision UI (H3-9): in-feed message stream cards can repeat across
                // messages, so never render solid `V::Primary` inside the scrolling feed.
                for btn in card.actions.iter().take(2) {
                    let variant = match btn.style.as_str() {
                        "primary" => V::Soft,
                        "danger" => V::Danger,
                        _ => V::Secondary,
                    };
                    let aid = btn.id.clone();
                    let label = if inflight {
                        store.tr("cardActionSubmitting")
                    } else {
                        btn.label.clone()
                    };
                    let bid = format!(
                        "card-action-btn-{}-{}",
                        mid_opt
                            .map(|u| u.to_string())
                            .unwrap_or_else(|| "eph".into()),
                        btn.id
                    );
                    let mut el = oarchat_button(&bid, label, variant, profile, move || {
                        if let Some(mid) = mid_opt {
                            integrations_api::invoke_card_action(store, mid, aid.clone());
                        }
                    });
                    if touch {
                        el = el.min_h(px(44.0));
                    }
                    btn_row = btn_row.child(el);
                }
                body_col = body_col.child(btn_row);
            }
        }
        _ => {}
    }

    let safe_card_url = card
        .url
        .as_deref()
        .map(str::trim)
        .filter(|u| is_safe_http_card_url(u))
        .map(ToString::to_string);

    if card.footer.is_some() || safe_card_url.is_some() {
        let mut frow = ui_row(8.0)
            .w_full()
            .flex_wrap()
            .items_center()
            .justify_between()
            .pt(px(4.0))
            .border_t_1()
            .border_color(P::line());
        if let Some(ref f) = card.footer {
            frow = frow.child(
                text(f.clone())
                    .text_size(px(11.0))
                    .line_height(px(15.0))
                    .text_color(P::ink3()),
            );
        }
        if let Some(url_open) = safe_card_url {
            frow = frow.child(
                ui_pressable("card-open-url-btn", move || {
                    store.open_safe_external_url(&url_open);
                })
                .min_h(px([24.0, 44.0][touch as usize]))
                .px(px(6.0))
                .rounded(px(R::XS))
                .hover(|s| s.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(4.0))
                .child(ui_txt(
                    store.t("cardOpenLink"),
                    11.0,
                    FontWeight::MEDIUM,
                    P::accent(),
                ))
                .child(tide_icon(I::ExternalLink, 11.5, P::accent())),
            );
        }
        body_col = body_col.child(frow);
    }

    let stripe = view()
        .w(px(3.0))
        .self_stretch()
        .flex_shrink_0()
        .rounded(px(R::FULL))
        .bg(accent);

    view()
        .test_id(&test_id)
        .mt(px(6.0))
        .w_full()
        .max_w(px(520.0))
        .p(px(12.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .flex_row()
        .gap(px(10.0))
        .child(stripe)
        .child(body_col)
}

pub(crate) fn render_structured_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> impl IntoElement {
    when(
        move || {
            store.has_any_structured_cards_memo.get()
                && store.structured_cards.with(|m| m.contains_key(&stable_key))
        },
        move || {
            dynamic(move || {
                let card = store.structured_cards.with(|m| m.get(&stable_key).cloned());
                match card {
                    Some(ref c) => render_structured_card_view(store, Some(stable_key), c, touch),
                    None => view(),
                }
            })
        },
    )
}

fn render_email_card_view(
    store: ClientStore,
    stable_key: Uuid,
    channel_id: Uuid,
    meta: &EmailMessageMetaDto,
    touch: bool,
) -> View {
    let profile = store.viewport.get_untracked();
    let from_line = if meta.from_name.trim().is_empty() {
        meta.from_email.clone()
    } else {
        format!("{} <{}>", meta.from_name.trim(), meta.from_email)
    };
    let to_line = store.tr_args("emailCardToPrefix", &[("addr", &meta.to_address)]);
    let can_reply = meta.can_reply;
    let reply_to_email = meta.from_email.clone();

    let hdr = ui_row(6.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            ui_row(6.0)
                .items_center()
                .child(
                    ui_row(4.0)
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(R::XS))
                        .bg(P::accent_soft())
                        .border_1()
                        .border_color(P::accent_border())
                        .items_center()
                        .child(tide_icon(I::Mail, 11.0, P::accent()))
                        .child(
                            ui_txt(store.t("emailBadge"), 11.0, FontWeight::BOLD, P::accent())
                                .font_family(F::MONO),
                        ),
                )
                .child(
                    ui_txt(
                        meta.subject.clone(),
                        T::SUBHEAD,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )
                    .line_height(px(20.0)),
                ),
        );

    let meta_col = ui_col(2.0)
        .w_full()
        .child(
            text(from_line)
                .text_size(px(12.0))
                .line_height(px(16.0))
                .text_color(P::ink2()),
        )
        .child(
            text(to_line)
                .text_size(px(11.0))
                .line_height(px(15.0))
                .text_color(P::ink3())
                .font_family(F::MONO),
        );

    let mut card = ui_col(8.0)
        .test_id(&format!("email-card-{stable_key}"))
        .mt(px(4.0))
        .mb(px(4.0))
        .w_full()
        .max_w(px(540.0))
        .p(px(12.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(hdr)
        .child(meta_col);

    if can_reply {
        let email_for_ph = reply_to_email.clone();
        let email_for_send = reply_to_email.clone();
        let reply_btn = ui_pressable(&format!("email-reply-toggle-{stable_key}"), move || {
            if store.email_reply_open_msg.get_untracked() == Some(stable_key) {
                store.email_reply_open_msg.set(None);
            } else {
                store.email_reply_draft.set(String::new());
                store.email_reply_open_msg.set(Some(stable_key));
            }
        })
        .min_h(px([30.0, 44.0][touch as usize]))
        .px(px(10.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.border_color(P::accent_border()))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(tide_icon(I::Reply, 13.0, P::accent()))
        .child(ui_txt(
            store.t("emailCardReplyAction"),
            12.0,
            FontWeight::MEDIUM,
            P::ink(),
        ));

        // Mount inline reply composer statically inside `when(...)` so input focus & CJK IME never reset on typing.
        let inline_composer = when(
            move || store.email_reply_open_msg.get() == Some(stable_key),
            move || {
                let ph = store.tr_args("emailCardReplyPlaceholder", &[("email", &email_for_ph)]);
                let to_send = email_for_send.clone();
                let to_send2 = email_for_send.clone();
                let reply_ref = element_ref();
                let reply_ref_submit = reply_ref;
                let reply_ref_btn = reply_ref;
                let reply_composing = signal(false);
                let inp = oarchat_textarea(
                    &format!("email-reply-input-{stable_key}"),
                    store.email_reply_draft,
                    &ph,
                    profile,
                    64.0,
                    160.0,
                )
                .w_full()
                .submit_behavior(move || {
                    if !profile.is_touch && store.enter_to_send.get() {
                        SubmitBehavior::Submit
                    } else {
                        SubmitBehavior::Newline
                    }
                })
                .element_ref(&reply_ref)
                .on_composition_change(move |c: &Composition| reply_composing.set(c.composing))
                .on_submit(move |_: &str| {
                    if reply_composing.get_untracked()
                        || profile.is_touch
                        || !store.enter_to_send.get_untracked()
                    {
                        return;
                    }
                    reply_ref_submit.commit_composition();
                    reply_composing.set(false);
                    let draft = store.email_reply_draft.get_untracked();
                    integrations_api::send_email_reply(
                        store,
                        channel_id,
                        stable_key,
                        to_send2.clone(),
                        draft,
                    );
                });
                let send_btn = dynamic(move || {
                    let to_send_btn = to_send.clone();
                    let send_var = if store.overlay.get().is_some()
                        || store.inline_editing_message_id.get().is_some()
                    {
                        V::Secondary
                    } else {
                        V::Primary
                    };
                    oarchat_button(
                        &format!("email-reply-send-{stable_key}"),
                        store.t("emailCardReplySend"),
                        send_var,
                        profile,
                        move || {
                            reply_ref_btn.commit_composition();
                            reply_composing.set(false);
                            let draft = store.email_reply_draft.get_untracked();
                            integrations_api::send_email_reply(
                                store,
                                channel_id,
                                stable_key,
                                to_send_btn.clone(),
                                draft,
                            );
                        },
                    )
                });
                let cancel_btn = oarchat_button(
                    &format!("email-reply-cancel-{stable_key}"),
                    store.t("cancel"),
                    V::Ghost,
                    profile,
                    move || store.email_reply_open_msg.set(None),
                );
                ui_col(8.0)
                    .w_full()
                    .pt(px(6.0))
                    .border_t_1()
                    .border_color(P::line())
                    .child(inp)
                    .child(ui_row(8.0).justify_end().child(cancel_btn).child(send_btn))
            },
        );
        card = card
            .child(ui_row(8.0).child(reply_btn))
            .child(inline_composer);
    }
    card
}

pub(crate) fn render_email_card_el(
    store: ClientStore,
    stable_key: Uuid,
    channel_id: Uuid,
    touch: bool,
) -> impl IntoElement {
    when(
        move || {
            store.has_any_email_metas_memo.get()
                && store.email_metas.with(|m| m.contains_key(&stable_key))
        },
        move || {
            dynamic(move || {
                let meta = store.email_metas.with(|m| m.get(&stable_key).cloned());
                match meta {
                    Some(ref em) => {
                        render_email_card_view(store, stable_key, channel_id, em, touch)
                    }
                    None => view(),
                }
            })
        },
    )
}

pub(crate) fn render_internal_note_badge_el(
    store: ClientStore,
    stable_key: Uuid,
) -> impl IntoElement {
    when(
        move || {
            store
                .internal_only_msg_ids
                .with(|s| s.contains(&stable_key))
        },
        move || {
            ui_row(4.0)
                .test_id(&format!("msg-internal-note-badge-{stable_key}"))
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(4.0))
                .bg(P::amber_soft())
                .border_1()
                .border_color(P::amber_border())
                .items_center()
                .child(tide_icon(I::Lock, 10.0, P::amber_text()))
                .child(
                    ui_txt(
                        store.t("internalNoteBadge"),
                        10.0,
                        FontWeight::SEMIBOLD,
                        P::amber_text(),
                    )
                    .line_height(px(13.0)),
                )
        },
    )
}

/// Renders quiet channel-level scheduled-messages banner above the message stream when pending schedules exist.
pub(crate) fn render_channel_scheduled_banner(store: ClientStore) -> impl IntoElement {
    when(
        move || {
            let cid = store.active_channel_id.get();
            !cid.is_nil()
                && store.scheduled_messages.with(|list| {
                    list.iter().any(|s| {
                        s.channel_id == cid && matches!(s.status.as_str(), "pending" | "paused")
                    })
                })
        },
        move || {
            dynamic(move || {
                let cid = store.active_channel_id.get();
                let count = store.scheduled_messages.with(|list| {
                    list.iter()
                        .filter(|s| {
                            s.channel_id == cid && matches!(s.status.as_str(), "pending" | "paused")
                        })
                        .count()
                });
                if count == 0 {
                    return view();
                }
                let touch = store.viewport_flags_memo.get().is_touch;
                let cnt_s = count.to_string();
                let label = store.tr_args("scheduleBannerText", &[("count", &cnt_s)]);
                ui_row(8.0)
                    .test_id("channel-scheduled-banner")
                    .w_full()
                    .px(px(16.0))
                    .py(px([7.0, 8.0][touch as usize]))
                    .bg(P::subtle())
                    .border_b_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .child(tide_icon(I::Clock, 13.5, P::accent()))
                            .child(
                                ui_txt(label, T::CAPTION, FontWeight::MEDIUM, P::ink2())
                                    .truncate()
                                    .line_height(px(18.0)),
                            ),
                    )
                    .child(
                        ui_pressable("channel-scheduled-manage-btn", move || {
                            integrations_api::load_scheduled_messages(store);
                            store.overlay.set(Some(ActiveOverlay::ScheduledMessages));
                        })
                        .flex_shrink_0()
                        .min_h(px([26.0, 44.0][touch as usize]))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .hover(|s| s.border_color(P::accent_border()))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(
                            store.t("scheduleBannerManage"),
                            12.0,
                            FontWeight::SEMIBOLD,
                            P::accent(),
                        )),
                    )
            })
        },
    )
}

/// Renders in-memory Ephemeral messages for the active channel above the composer (`Only visible to you`).
pub(crate) fn render_ephemeral_dock(store: ClientStore) -> impl IntoElement {
    when(
        move || {
            let cid = store.active_channel_id.get();
            store
                .ephemeral_messages
                .with(|list| list.iter().any(|e| e.channel_id == cid))
        },
        move || {
            dynamic(move || {
                let cid = store.active_channel_id.get();
                let touch = store.viewport_flags_memo.get().is_touch;
                let items: Vec<EphemeralMessageItem> = store.ephemeral_messages.with(|list| {
                    list.iter()
                        .filter(|e| e.channel_id == cid)
                        .cloned()
                        .collect()
                });
                if items.is_empty() {
                    return view();
                }
                let mut stack = ui_col(8.0)
                    .test_id("ephemeral-messages-dock")
                    .w_full()
                    .px(px([20.0, 12.0][touch as usize]))
                    .py(px(8.0));
                for item in items {
                    let eid = item.id;
                    let emoji = item.icon_emoji.clone().unwrap_or_else(|| "⚡".to_string());
                    let top = ui_row(8.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(text(emoji).text_size(px(14.0)).line_height(px(18.0)))
                                .child(ui_txt(
                                    item.sender_name.clone(),
                                    13.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(
                                    ui_row(4.0)
                                        .px(px(6.0))
                                        .py(px(1.5))
                                        .rounded(px(4.0))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(P::line())
                                        .items_center()
                                        .child(tide_icon(I::EyeOff, 10.5, P::ink3()))
                                        .child(ui_txt(
                                            store.t("ephemeralOnlyVisibleToYou"),
                                            11.0,
                                            FontWeight::MEDIUM,
                                            P::ink3(),
                                        )),
                                ),
                        )
                        .child(
                            ui_pressable(&format!("ephemeral-dismiss-{eid}"), move || {
                                store.dismiss_ephemeral(eid);
                            })
                            .min_h(px([24.0, 44.0][touch as usize]))
                            .px(px(8.0))
                            .rounded(px(R::XS))
                            .hover(|s| s.bg(P::well()))
                            .items_center()
                            .justify_center()
                            .child(ui_txt(
                                store.t("ephemeralDismiss"),
                                11.0,
                                FontWeight::MEDIUM,
                                P::ink2(),
                            )),
                        );

                    let mut box_col = ui_col(6.0)
                        .test_id(&format!("ephemeral-msg-{eid}"))
                        .w_full()
                        .p(px(11.0))
                        .rounded(px(R::LG))
                        .bg(P::subtle())
                        .border(px(1.5))
                        .border_color(P::accent_border())
                        .child(top);
                    if !item.text.trim().is_empty() {
                        box_col = box_col.child(
                            text(item.text.clone())
                                .text_size(px(13.0))
                                .line_height(px(20.0))
                                .text_color(P::ink()),
                        );
                    }
                    if let Some(ref c) = item.card {
                        box_col = box_col.child(render_structured_card_view(store, None, c, touch));
                    }
                    stack = stack.child(box_col);
                }
                view().w_full().child(
                    scroll()
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .w_full()
                        .max_h(px(260.0))
                        .child(stack),
                )
            })
        },
    )
}

/// Unified Option A Quiet Precision semantic tone shared across channel share cards
/// (Beacon, Pulse, E2EE Notebook, and Meeting invitations).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ShareCardTone {
    Accent,
    Success,
    Warning,
    Danger,
    Neutral,
}

#[derive(Clone, Copy)]
pub(crate) struct ShareCardPalette {
    pub stripe: AdaptiveColor,
    pub pill_fg: AdaptiveColor,
    pub pill_bg: AdaptiveColor,
    pub pill_bd: AdaptiveColor,
    pub link_fg: AdaptiveColor,
    pub link_hover_bg: AdaptiveColor,
}

pub(crate) fn share_card_palette(tone: ShareCardTone) -> ShareCardPalette {
    match tone {
        ShareCardTone::Accent => ShareCardPalette {
            stripe: P::accent(),
            pill_fg: P::accent(),
            pill_bg: P::accent_soft(),
            pill_bd: P::accent_border(),
            link_fg: P::accent(),
            link_hover_bg: P::accent_soft(),
        },
        ShareCardTone::Success => ShareCardPalette {
            stripe: P::green(),
            pill_fg: P::green_text(),
            pill_bg: P::green_soft(),
            pill_bd: P::green_border(),
            link_fg: P::green_text(),
            link_hover_bg: P::green_soft(),
        },
        ShareCardTone::Warning => ShareCardPalette {
            stripe: P::amber(),
            pill_fg: P::amber_text(),
            pill_bg: P::amber_soft(),
            pill_bd: P::amber_border(),
            link_fg: P::amber_text(),
            link_hover_bg: P::amber_soft(),
        },
        ShareCardTone::Danger => ShareCardPalette {
            stripe: P::red(),
            pill_fg: P::red_text(),
            pill_bg: P::red_soft(),
            pill_bd: P::danger_border(),
            link_fg: P::red_text(),
            link_hover_bg: P::red_soft(),
        },
        ShareCardTone::Neutral => ShareCardPalette {
            stripe: P::ink4(),
            pill_fg: P::ink2(),
            pill_bg: P::subtle(),
            pill_bd: P::line(),
            link_fg: P::ink2(),
            link_hover_bg: P::subtle(),
        },
    }
}

/// Option A Quiet Precision share-card container: 12px radius, 1px hairline neutral border,
/// crisp surface background, and a 3px rounded semantic left accent stripe.
pub(crate) fn share_card_shell(test_id: &str, tone: ShareCardTone, max_w: f32, body: View) -> View {
    let pal = share_card_palette(tone);
    let stripe = view()
        .test_id(&format!("{test_id}-stripe"))
        .w(px(3.0))
        .self_stretch()
        .flex_shrink_0()
        .rounded(px(R::FULL))
        .bg(pal.stripe);

    view()
        .test_id(test_id)
        .mt(px(6.0))
        .w_full()
        .max_w(px(max_w))
        .px(px(14.0))
        .py(px(12.0))
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.border_color(P::line_strong()))
        .flex_row()
        .gap(px(11.0))
        .child(stripe)
        .child(body.flex_1().min_w(px(0.0)))
}

/// Option A semantic status pill with either a leading 6px status dot or an inline micro icon.
pub(crate) fn share_card_status_pill(
    label: String,
    tone: ShareCardTone,
    icon_opt: Option<I>,
    show_dot: bool,
) -> View {
    let pal = share_card_palette(tone);
    let mut pill = ui_row(5.0)
        .flex_shrink_0()
        .items_center()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(pal.pill_bg)
        .border_1()
        .border_color(pal.pill_bd);
    if let Some(ic) = icon_opt {
        pill = pill.child(tide_icon(ic, 10.5, pal.pill_fg));
    } else if show_dot {
        pill = pill.child(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .flex_shrink_0()
                .rounded(px(R::FULL))
                .bg(pal.stripe),
        );
    }
    pill.child(ui_txt(label, 11.0, FontWeight::SEMIBOLD, pal.pill_fg).line_height(px(15.0)))
}

/// Option A subtle secondary pill tag next to a card title (e.g. period `7d` / `7天`).
pub(crate) fn share_card_subtag(label: String) -> View {
    view()
        .flex_shrink_0()
        .px(px(6.0))
        .py(px(1.5))
        .rounded(px(5.0))
        .bg(P::subtle())
        .child(
            ui_txt(label, 11.0, FontWeight::SEMIBOLD, P::ink3())
                .tabular_nums()
                .line_height(px(14.0)),
        )
}

/// Option A compact stat tile for Fleet / Pulse metric strips.
pub(crate) fn share_card_stat_tile(
    label: String,
    dot_opt: Option<AdaptiveColor>,
    value: String,
    val_color: AdaptiveColor,
    val_weight: FontWeight,
    min_w: f32,
) -> View {
    let mut lbl_row = ui_row(4.5).items_center();
    if let Some(dc) = dot_opt {
        lbl_row = lbl_row.child(
            view()
                .w(px(5.5))
                .h(px(5.5))
                .flex_shrink_0()
                .rounded(px(R::FULL))
                .bg(dc),
        );
    }
    lbl_row = lbl_row.child(
        ui_txt(label, 10.5, FontWeight::MEDIUM, P::ink3())
            .line_height(px(14.0))
            .truncate(),
    );

    ui_col(2.0)
        .flex_1()
        .min_w(px(min_w))
        .px(px(9.0))
        .py(px(7.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .child(lbl_row)
        .child(
            ui_txt(value, 14.5, val_weight, val_color)
                .tabular_nums()
                .line_height(px(19.0))
                .truncate(),
        )
}

/// Option A compact node telemetry tile with either a true 0..=100% 3px bar (CPU/RAM/Disk)
/// or a clean right-aligned unit sub-label (e.g. `Mbps` for inbound network throughput).
pub(crate) fn share_card_metric_bar_tile(
    label: String,
    value: String,
    pct_opt: Option<f64>,
    bar_color: AdaptiveColor,
    val_color: AdaptiveColor,
    unit_opt: Option<&str>,
) -> View {
    let top = ui_row(4.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(
            ui_txt(label, 10.5, FontWeight::MEDIUM, P::ink3())
                .line_height(px(14.0))
                .truncate(),
        )
        .child(
            ui_txt(value, 12.0, FontWeight::BOLD, val_color)
                .tabular_nums()
                .line_height(px(16.0)),
        );

    let mut tile = ui_col(4.0)
        .flex_1()
        .min_w(px(76.0))
        .px(px(8.0))
        .py(px(7.0))
        .rounded(px(R::SM))
        .bg(P::subtle())
        .child(top);

    if let Some(pct) = pct_opt {
        let frac = (pct / 100.0).clamp(0.0, 1.0) as f32;
        let track = view()
            .w_full()
            .h(px(3.0))
            .rounded(px(R::FULL))
            .bg(P::line())
            .overflow_hidden()
            .child(
                view()
                    .h_full()
                    .w(relative(frac))
                    .rounded(px(R::FULL))
                    .bg(bar_color),
            );
        tile = tile.child(track);
    } else if let Some(unit) = unit_opt {
        tile = tile.child(ui_row(0.0).w_full().justify_end().child(
            ui_txt(unit.to_string(), 9.5, FontWeight::MEDIUM, P::ink3()).line_height(px(11.0)),
        ));
    }
    tile
}

/// Option A balanced footer row: quiet muted metadata on the left, lightweight action on the right.
pub(crate) fn share_card_footer(meta: String, trailing: View) -> View {
    ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .pt(px(1.0))
        .child(
            ui_txt(meta, 11.5, FontWeight::NORMAL, P::ink3())
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(16.0))
                .truncate(),
        )
        .child(trailing)
}

/// Option A quiet semantic text link with `ArrowUpRight` (zero heavy solid-pill background;
/// touch targets enforce >= 44pt minimum hit height).
pub(crate) fn share_card_footer_link(
    test_id: &str,
    label: String,
    tone: ShareCardTone,
    touch: bool,
    on_click: impl Fn() + 'static,
) -> View {
    let pal = share_card_palette(tone);
    ui_pressable(test_id, on_click)
        .flex_shrink_0()
        .min_h(px(if touch { 44.0 } else { 24.0 }))
        .px(px(6.0))
        .rounded(px(R::XS))
        .hover(move |s| s.bg(pal.link_hover_bg))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(ui_txt(label, 12.0, FontWeight::SEMIBOLD, pal.link_fg).line_height(px(16.0)))
        .child(tide_icon(I::ArrowUpRight, 12.5, pal.link_fg))
}

/// Unified Zero-Peek / Guest redacted placeholder card shared by Beacon & Pulse.
pub(crate) fn share_card_redacted(test_id: &str, title: String, sub: String) -> View {
    let lock_tile = view()
        .w(px(30.0))
        .h(px(30.0))
        .flex_shrink_0()
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tide_icon(I::Lock, 14.0, P::ink3()));

    view()
        .test_id(test_id)
        .mt(px(6.0))
        .w_full()
        .max_w(px(440.0))
        .px(px(14.0))
        .py(px(11.0))
        .rounded(px(R::LG))
        .bg(P::subtle())
        .border_1()
        .border_dashed()
        .border_color(P::line_strong())
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(lock_tile)
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(ui_txt(title, 13.0, FontWeight::SEMIBOLD, P::ink2()).line_height(px(18.0)))
                .child(
                    text(sub)
                        .text_size(px(11.5))
                        .line_height(px(16.0))
                        .text_color(P::ink3()),
                ),
        )
}

/// Extracts clean host (e.g. `meet.google.com`) from an `https://` URL for quiet card metadata.
pub(crate) fn extract_https_url_host(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("HTTPS://"))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    let host = if host_port.starts_with('[') {
        host_port
            .find(']')
            .map(|i| &host_port[..=i])
            .filter(|s| s.len() > 2)?
            .to_string()
    } else {
        host_port.split(':').next()?.to_string()
    };
    let clean = host.trim();
    (!clean.is_empty()).then(|| clean.to_string())
}

/// Byte-safe HTTP/HTTPS URL filter for structured cards (never slices UTF-8 codepoint boundaries
/// on non-ASCII `mailto:` or internationalized URLs).
pub(crate) fn is_safe_http_card_url(u: &str) -> bool {
    !u.is_empty()
        && oarchat_markdown::is_safe_link_url(u)
        && (u
            .as_bytes()
            .get(..7)
            .is_some_and(|p| p.eq_ignore_ascii_case(b"http://"))
            || u.as_bytes()
                .get(..8)
                .is_some_and(|p| p.eq_ignore_ascii_case(b"https://")))
}

#[cfg(test)]
mod tests {
    use super::{extract_https_url_host, is_safe_http_card_url};
    use crate::live_api::extract_structured_card_from_body;
    use serde_json::json;

    #[test]
    fn extract_https_url_host_parses_clean_domain_without_path_or_port() {
        assert_eq!(
            extract_https_url_host("https://meet.google.com/abc-defg-hij?authuser=0"),
            Some("meet.google.com".to_string())
        );
        assert_eq!(
            extract_https_url_host("https://zoom.us:443/j/123456"),
            Some("zoom.us".to_string())
        );
        assert_eq!(
            extract_https_url_host("https://[2001:db8::1]:8443/room"),
            Some("[2001:db8::1]".to_string())
        );
        assert_eq!(extract_https_url_host("https://[2001:db8::1/room"), None);
        assert_eq!(extract_https_url_host("https://[]/room"), None);
        assert_eq!(extract_https_url_host("http://insecure.local/room"), None);
        assert_eq!(extract_https_url_host("javascript:alert(1)"), None);
    }

    #[test]
    fn card_url_filter_rejects_non_ascii_mailto_without_utf8_slice_panic() {
        // `"mailto:\u{4e2d}"` has byte length 10 where byte 8 falls inside a 3-byte UTF-8 char.
        assert!(!is_safe_http_card_url("mailto:\u{4e2d}"));
        assert!(!is_safe_http_card_url(
            "mailto:\u{4e2d}\u{6587}@example.com"
        ));
        assert!(!is_safe_http_card_url("javascript:alert(1)"));
        assert!(!is_safe_http_card_url(""));
        assert!(is_safe_http_card_url("https://example.com/status"));
        assert!(is_safe_http_card_url("HTTP://example.com/hook"));

        let from_card = extract_structured_card_from_body(&json!({
            "card": {
                "template": "kv_summary",
                "title": "Build",
                "url": "mailto:\u{4e2d}"
            }
        }))
        .expect("card should still parse");
        assert_eq!(from_card.url, None);

        let from_blocks = extract_structured_card_from_body(&json!({
            "blocks": [{
                "type": "card",
                "title": "Alert",
                "url": "mailto:\u{4e2d}\u{6587}@example.com"
            }]
        }))
        .expect("block card should still parse");
        assert_eq!(from_blocks.url, None);
    }
}
