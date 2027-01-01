//! 1:1 Quiet Precision v5.0 (Tide Slate) Workspace Members & Invites settings view.
//! Mirrors the reference Flutter `MembersPage` across desktop, tablet, mobile,
//! and ultra-compact (`320px @ 130%`) viewports while preserving single-primary-CTA
//! restraint (`AGENTS.md`).

use crate::state::{
    ActiveOverlay as Ov, ClientStore, MemberItem, WorkspaceInviteItem, reactive_avatar,
};
use crate::{
    icon_btn_press_wash, live_api, live_api_ext, row_hover_wash, with_icon_btn_feedback,
    with_icon_btn_feedback_store, with_row_press_feedback,
};
use nsh_core::PointerEvents;
use nsh_core::element::{Composition, ElementRef, input};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    BottomSheetSpec, OarChatButtonVariant as BVar, OarChatDialogBannerTone as BTone,
    OarChatScrollExt, PopoverAnimGuard, SheetHeader, SheetRow, TideAdaptivePalette as P,
    TideIcon as I, ViewportProfile, enter_popover, oarchat_action_button,
    oarchat_bottom_sheet_overlay, oarchat_dialog_banner, oarchat_icon_badge, oarchat_tooltip,
    skeleton_pulse, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, ui_txt,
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

pub(crate) fn role_label(store: ClientStore, role: &str) -> String {
    store.tr(match role.trim().to_ascii_lowercase().as_str() {
        "owner" => "settingsRoleOwner",
        "admin" => "settingsRoleAdmin",
        "guest" => "settingsRoleGuest",
        _ => "settingsRoleMember",
    })
}

pub(crate) fn effective_me_id(store: ClientStore) -> Option<Uuid> {
    store.current_user_id.get().or_else(|| {
        let email = store.current_user_email.get();
        let name = store.current_user_name.get();
        store.members.with(|ms| {
            ms.iter()
                .find(|m| {
                    (!email.is_empty() && m.email.eq_ignore_ascii_case(&email))
                        || (!name.is_empty() && m.display_name == name)
                })
                .map(|m| m.id)
        })
    })
}

pub(crate) fn effective_me_id_untracked(store: ClientStore) -> Option<Uuid> {
    store.current_user_id.get_untracked().or_else(|| {
        let email = store.current_user_email.get_untracked();
        let name = store.current_user_name.get_untracked();
        store.members.with_untracked(|ms| {
            ms.iter()
                .find(|m| {
                    (!email.is_empty() && m.email.eq_ignore_ascii_case(&email))
                        || (!name.is_empty() && m.display_name == name)
                })
                .map(|m| m.id)
        })
    })
}

pub(crate) fn member_permissions(my_role: &str, member_role: &str, is_me: bool) -> (bool, bool) {
    let can_change_role = match my_role {
        "owner" => !is_me && !matches!(member_role, "owner" | "guest"),
        "admin" => !is_me && member_role == "member",
        _ => false,
    };
    let can_remove = match my_role {
        "owner" => !is_me && member_role != "owner",
        "admin" => !is_me && matches!(member_role, "member" | "guest"),
        _ => false,
    };
    (can_change_role, can_remove)
}

fn my_ws_role(store: ClientStore) -> String {
    let by_me = effective_me_id(store).and_then(|id| {
        store
            .member_index_memo
            .with(|idx| idx.by_id(id).map(|m| m.role.clone()))
    });
    by_me
        .or_else(|| {
            let wid = store.active_workspace_id.get();
            store
                .workspaces
                .with(|ws| ws.iter().find(|w| w.id == wid).map(|w| w.role.clone()))
        })
        .unwrap_or_else(|| "member".to_string())
}

fn copy_clip(store: ClientStore, val: String, ok_key: &'static str) {
    store.copy_text_with_toast(val, store.tr(ok_key));
}

pub(crate) fn format_invite_code_spaced(code: &str) -> String {
    let trimmed = code.trim();
    let stripped: String = trimmed
        .chars()
        .filter(|ch| !ch.is_whitespace() && !matches!(ch, '-' | '\u{2013}' | '\u{2014}'))
        .collect::<String>()
        .to_ascii_uppercase();
    if stripped.is_ascii() {
        if stripped.len() == 8 {
            return format!("{}-{}", &stripped[..4], &stripped[4..]);
        }
        return stripped;
    }
    trimmed.to_ascii_uppercase()
}

fn build_share_text(store: ClientStore, ws_name: &str, code: &str, url: &str) -> String {
    let hdr = store.tr_args("inviteToWorkspace", &[("name", ws_name)]);
    let code_lbl = store.tr("settingsInvitesTitle");
    let link = if url.trim().is_empty() {
        format!("oarchat://invite/{code}")
    } else {
        url.trim().to_string()
    };
    format!(
        "{hdr}\n{link}\n{code_lbl}: {}",
        format_invite_code_spaced(code)
    )
}

fn members_content_width(vp: ViewportProfile, is_compact_shell: bool) -> f32 {
    if is_compact_shell {
        (vp.width - 32.0).max(200.0)
    } else {
        (vp.width - 228.0 - 96.0).clamp(240.0, 820.0)
    }
}

fn members_card_shell(narrow: bool, bg: AdaptiveColor, show_shadow: bool) -> View {
    let mut card = view()
        .w_full()
        .rounded(px(if narrow { R::LG } else { R::MD }))
        .bg(bg)
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col();
    if show_shadow {
        card = card.shadow_sm();
    }
    card
}

#[derive(Clone, Copy)]
enum PillTone {
    Green,
    Amber,
    Neutral,
    Danger,
}

fn status_pill(id: &str, label: impl IntoReactive<SharedString>, tone: PillTone) -> View {
    let (bg, fg, border) = match tone {
        PillTone::Green => (P::green_soft(), P::green(), None),
        PillTone::Amber => (P::amber_soft(), P::amber_text(), None),
        PillTone::Danger => (P::red_soft(), P::red(), None),
        PillTone::Neutral => (P::subtle(), P::ink3(), Some(P::line())),
    };
    let mut p = view()
        .flex_shrink_0()
        .px(px(7.5))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tsb(label, 11.0, fg).line_height(px(14.0)));
    if let Some(bc) = border {
        p = p.border_1().border_color(bc);
    }
    if !id.is_empty() {
        p = p.test_id(id);
    }
    p
}

fn meta_pill(label: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_shrink_0()
        .px(px(6.5))
        .py(px(2.0))
        .rounded(px(R::XS))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(tm(label, 11.0, P::ink3()).line_height(px(14.0)))
}

fn count_pill(label: impl IntoReactive<SharedString>) -> View {
    view()
        .flex_shrink_0()
        .px(px(7.0))
        .py(px(1.5))
        .rounded(px(R::FULL))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            tsb(label, 11.0, P::ink3())
                .line_height(px(14.0))
                .tabular_nums(),
        )
}

fn section_header(
    title: impl IntoReactive<SharedString>,
    count: Option<View>,
    narrow: bool,
    trailing: Option<View>,
) -> View {
    let mut left = ui_row(8.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tsb(title, 12.0, P::ink3()).line_height(px(16.0)).truncate());
    if let Some(c) = count {
        left = left.child(c);
    }
    let mut row = ui_row(8.0)
        .w_full()
        .px(px(if narrow { 4.0 } else { 0.0 }))
        .pb(px(8.0))
        .justify_between()
        .child(left);
    if let Some(tr) = trailing {
        row = row.child(view().flex_shrink_0().child(tr));
    }
    row
}

#[allow(clippy::too_many_arguments)]
fn anchored_popup(
    store: ClientStore,
    anchor: &ElementRef,
    width: f32,
    touch: bool,
    skip_enter: bool,
    tid: &str,
    close: impl Fn() + Copy + 'static,
    body: View,
) -> Overlay {
    let card = enter_popover(
        view()
            .test_id(tid)
            .w(px(width))
            .p(px(5.0))
            .rounded(px(if touch { R::LG } else { R::MD }))
            .bg(P::menu_surface())
            .border_1()
            .border_color(P::menu_border())
            .shadow_lg()
            .flex_col()
            .on_press(|_: &()| {})
            .child(
                scroll()
                    .w_full()
                    .max_h(px(320.0))
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .child(body),
            ),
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
        .child(card)
}

fn popup_action_row(
    id: &str,
    icon: I,
    label: String,
    selected: bool,
    danger: bool,
    touch: bool,
    cb: impl Fn() + 'static,
) -> View {
    let fg = if danger { P::red() } else { P::ink() };
    let ic_fg = if danger {
        P::red()
    } else if selected {
        P::accent()
    } else {
        P::ink2()
    };
    let hover_bg = if danger { P::red_soft() } else { P::subtle() };
    let left = ui_row(9.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tide_icon(icon, if touch { 17.0 } else { 15.0 }, ic_fg))
        .child(
            ui_txt(
                label,
                if touch { 14.0 } else { 13.0 },
                if selected {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                fg,
            )
            .truncate(),
        );
    let mut row = ui_pressable(id, cb)
        .w_full()
        .min_h(px(if touch { 44.0 } else { 34.0 }))
        .px(px(if touch { 11.0 } else { 9.0 }))
        .py(px(if touch { 8.0 } else { 5.0 }))
        .rounded(px(if touch { R::SM } else { R::XS }))
        .bg(P::transparent())
        .hover(move |s| s.bg(hover_bg))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(left);
    if selected {
        row = row.child(tide_icon(
            I::Check,
            if touch { 16.0 } else { 15.0 },
            P::ink(),
        ));
    }
    row
}

fn row_icon_action(
    id: &str,
    icon: I,
    tooltip_txt: &'static str,
    touch: bool,
    surface_on_touch: bool,
    cb: impl Fn() + 'static,
) -> View {
    if touch {
        let visual = center_v(
            view()
                .w(px(34.0))
                .h(px(34.0))
                .rounded(px(R::SM))
                .bg(if surface_on_touch {
                    P::surface()
                } else {
                    P::subtle()
                })
                .border_1()
                .border_color(if surface_on_touch {
                    P::line_strong()
                } else {
                    P::line()
                }),
        )
        .child(tide_icon(icon, 16.0, P::ink2()));
        center_v(with_icon_btn_feedback(
            ui_pressable(id, cb)
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
            true,
        ))
        .tooltip(oarchat_tooltip(tooltip_txt))
        .child(visual)
    } else {
        center_v(
            ui_pressable(id, cb)
                .flex_shrink_0()
                .w(px(32.0))
                .h(px(32.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .hover(|s| s.bg(row_hover_wash()).border_color(P::line_strong()))
                .active(|s| s.opacity(1.0).bg(icon_btn_press_wash())),
        )
        .tooltip(oarchat_tooltip(tooltip_txt))
        .child(tide_icon(icon, 15.5, P::ink2()))
    }
}

fn resolve_primary_active_link(invites: &[WorkspaceInviteItem]) -> Option<WorkspaceInviteItem> {
    invites
        .iter()
        .find(|inv| inv.is_link_invite() && inv.is_valid_now() && inv.has_code())
        .cloned()
}

fn format_invite_expiry(store: ClientStore, inv: &WorkspaceInviteItem) -> String {
    let locale = store.locale.get();
    let date = inv
        .expires_at_dt
        .map(|dt| format_local_short_datetime(locale, dt))
        .unwrap_or_else(|| inv.expires_at.clone());
    store.tr_args("settingsInvitesExpires", &[("date", &date)])
}

#[allow(clippy::too_many_arguments)]
fn build_quick_invite_section(
    store: ClientStore,
    vp: ViewportProfile,
    content_w: f32,
    narrow: bool,
    narrow_card: bool,
    touch_sized: bool,
    can_manage: bool,
    quick_menu_open: Signal<bool>,
    quick_anim: PopoverAnimGuard<()>,
) -> View {
    let invites = store.workspace_invites.get();
    let loading = store.invites_loading.get();
    let creating = store.invites_creating_quick.get();
    let btn_vp = ViewportProfile {
        is_touch: touch_sized,
        ..vp
    };

    if loading && invites.is_empty() {
        let sk = ui_col(12.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(10.0)
                    .w_full()
                    .child(oarchat_icon_badge(I::Link, 32.0))
                    .child(
                        ui_col(5.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tsb(store.tr("inviteQuickShareTitle"), 14.0, P::ink()).truncate(),
                            )
                            .child(
                                view()
                                    .w(relative(0.54))
                                    .h(px(10.0))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            ),
                    ),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .child(view().flex_1().h(px(36.0)).rounded(px(R::MD)).bg(P::well()))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(76.0))
                            .h(px(36.0))
                            .rounded(px(R::MD))
                            .bg(P::subtle()),
                    ),
            );
        return members_card_shell(narrow, P::surface(), narrow)
            .test_id("members-invites-loading")
            .child(skeleton_pulse(sk, vp.reduce_motion));
    }

    let Some(primary) = resolve_primary_active_link(&invites) else {
        let header_info = view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(12.0))
            .child(oarchat_icon_badge(I::Link, 34.0))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tsb(store.tr("inviteQuickShareTitle"), 14.0, P::ink())
                            .line_height(px(20.0)),
                    )
                    .child(
                        tc(store.tr("inviteQuickShareEmpty"), 12.0, P::ink3())
                            .line_height(px(18.0)),
                    ),
            );
        let gen_btn = oarchat_action_button(
            "quick-invite-generate",
            Some(I::Plus),
            store.t("inviteGenerateLink"),
            BVar::Soft,
            btn_vp,
            can_manage && !creating,
            narrow_card,
            false,
            move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                live_api::create_live_invite(store);
            },
        );
        let inner = if narrow_card {
            ui_col(14.0)
                .w_full()
                .p(px(16.0))
                .child(header_info)
                .child(gen_btn)
        } else {
            ui_row(16.0)
                .w_full()
                .p(px(16.0))
                .child(view().flex_1().min_w(px(0.0)).child(header_info))
                .child(view().flex_shrink_0().child(gen_btn))
        };
        return members_card_shell(narrow, P::surface(), narrow)
            .test_id("members-quick-invite-card")
            .child(inner);
    };

    let role_sum = store.tr_args(
        "inviteRoleSummary",
        &[("role", &role_label(store, &primary.role))],
    );
    let uses_sum = match primary.max_uses {
        Some(m) if m < 10_000 => {
            let rem = m.saturating_sub(primary.used_count).to_string();
            let ms = m.to_string();
            store.tr_args("inviteRemainingUses", &[("remaining", &rem), ("max", &ms)])
        }
        _ => store.tr("inviteMaxUsesUnlimited"),
    };
    let exp_sum = format_invite_expiry(store, &primary);
    let mut parts = vec![role_sum, uses_sum, exp_sum];
    if let Some(ref note) = primary.note
        && !note.trim().is_empty()
    {
        parts.push(note.trim().to_string());
    }
    let summary_text = parts.join(" · ");

    let ws_name = store
        .active_workspace()
        .map_or_else(|| store.tr("workspaceFallbackName"), |w| w.name);
    let (code_val, url_val, inv_id) = (
        primary.code.clone(),
        if primary.invite_url.trim().is_empty() {
            format!("oarchat://invite/{}", primary.code)
        } else {
            primary.invite_url.clone()
        },
        primary.id.clone(),
    );

    let copy_code_str = code_val.clone();
    let copy_link_str = url_val.clone();
    let qr_code = code_val.clone();
    let qr_url = url_val.clone();

    let active_dot = ui_row(4.0)
        .flex_shrink_0()
        .child(
            view()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(P::green_dot()),
        )
        .child(tm(store.tr("settingsInvitesStatusActive"), 11.0, P::green()).line_height(px(15.0)));

    let copy_link_btn = if narrow_card {
        let vis = ui_row(5.0)
            .h(px(34.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::line_strong())
            .child(tide_icon(I::Copy, 13.5, P::ink2()))
            .child(tsb(store.tr("inviteCopyLink"), 12.0, P::ink()).truncate());
        center_v(
            ui_pressable("quick-invite-copy", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                copy_clip(store, copy_link_str.clone(), "inviteLinkCopied");
            })
            .flex_shrink_0()
            .min_h(px(44.0))
            .rounded(px(R::SM)),
        )
        .child(vis)
    } else {
        oarchat_action_button(
            "quick-invite-copy",
            Some(I::Link),
            store.t("inviteCopyLink"),
            BVar::Secondary,
            btn_vp,
            true,
            false,
            false,
            move || copy_clip(store, copy_link_str.clone(), "inviteLinkCopied"),
        )
    };

    let qr_btn = row_icon_action(
        "quick-invite-qr",
        I::QrCode,
        store.t("inviteShowQr"),
        touch_sized,
        true,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.overlay.set(Some(Ov::InviteQrCode {
                code: qr_code.clone(),
                url: qr_url.clone(),
            }));
        },
    );

    let more_ref = element_ref();
    let m_code = code_val.clone();
    let m_share_code = code_val.clone();
    let m_share_url = url_val.clone();
    let m_ws = ws_name;
    let m_reset_id = inv_id.clone();
    let m_revoke_id = inv_id;
    let more_pop = when(
        move || quick_menu_open.get(),
        move || {
            let close = move || quick_menu_open.set(false);
            let (c1, c2, u2, w2) = (
                m_code.clone(),
                m_share_code.clone(),
                m_share_url.clone(),
                m_ws.clone(),
            );
            let (rid1, rid2) = (m_reset_id.clone(), m_revoke_id.clone());
            let mut body = ui_col(2.0)
                .w_full()
                .child(popup_action_row(
                    "quick-invite-act-copy-code",
                    I::Copy,
                    store.tr("inviteCopyCode"),
                    false,
                    false,
                    touch_sized,
                    move || {
                        close();
                        copy_clip(store, c1.clone(), "settingsInvitesCopied");
                    },
                ))
                .child(popup_action_row(
                    "quick-invite-act-share-text",
                    I::ExternalLink,
                    store.tr("inviteCopyShareText"),
                    false,
                    false,
                    touch_sized,
                    move || {
                        close();
                        let txt = build_share_text(store, &w2, &c2, &u2);
                        copy_clip(store, txt, "inviteShareTextCopied");
                    },
                ));
            if can_manage {
                body = body
                    .child(popup_action_row(
                        "quick-invite-act-new-custom",
                        I::Plus,
                        store.tr("inviteCreateCustomLink"),
                        false,
                        false,
                        touch_sized,
                        move || {
                            close();
                            store.open_invite_workspace();
                            store.invite_show_link_options.set(true);
                        },
                    ))
                    .child(popup_action_row(
                        "quick-invite-act-reset",
                        I::RefreshCw,
                        store.tr("inviteResetLink"),
                        false,
                        false,
                        touch_sized,
                        move || {
                            close();
                            store.overlay.set(Some(Ov::ConfirmResetInvite {
                                invite_id: rid1.clone(),
                            }));
                        },
                    ))
                    .child(view().w_full().py(px(4.0)).px(px(4.0)).child(ui_divider()))
                    .child(popup_action_row(
                        "quick-invite-act-revoke",
                        I::Trash,
                        store.tr("settingsInvitesRevoke"),
                        false,
                        true,
                        touch_sized,
                        move || {
                            close();
                            store.overlay.set(Some(Ov::ConfirmRevokeInvite {
                                invite_id: rid2.clone(),
                            }));
                        },
                    ));
            }
            anchored_popup(
                store,
                &more_ref,
                if vp.width < 360.0 { 200.0 } else { 212.0 },
                touch_sized,
                vp.reduce_motion || quick_anim.skip_enter(()),
                "quick-invite-more-menu",
                close,
                body,
            )
        },
    );

    let more_btn = row_icon_action(
        "quick-invite-more",
        I::MoreHoriz,
        store.t("inviteCustomizeLink"),
        touch_sized,
        narrow_card,
        move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            quick_menu_open.set(!quick_menu_open.get_untracked());
        },
    )
    .element_ref(&more_ref)
    .child(more_pop);

    if narrow_card {
        let code_btn = ui_pressable("quick-invite-code", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            copy_clip(store, copy_code_str.clone(), "settingsInvitesCopied");
        })
        .min_h(px(44.0))
        .px(px(2.0))
        .flex_row()
        .items_center()
        .overflow_hidden()
        .child(
            tb(code_val, 13.0, P::ink())
                .flex_1()
                .min_w(px(0.0))
                .font_family(F::MONO)
                .tabular_nums()
                .truncate(),
        );

        let tight = (content_w - 28.0) < 310.0 || vp.text_scale > 1.15;
        let trailing_acts = ui_row(2.0)
            .flex_shrink_0()
            .child(copy_link_btn)
            .child(qr_btn)
            .child(more_btn);
        let code_strip_inner = if tight {
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .justify_between()
                .items_center()
                .gap(px(4.0))
                .child(code_btn)
                .child(trailing_acts)
        } else {
            ui_row(8.0)
                .w_full()
                .justify_between()
                .child(view().flex_1().min_w(px(0.0)).child(code_btn))
                .child(trailing_acts)
        };
        let code_strip = view()
            .test_id("quick-invite-code-strip")
            .w_full()
            .pl(px(12.0))
            .pr(px(4.0))
            .py(px(3.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(code_strip_inner);

        let top_hdr = view()
            .w_full()
            .flex_row()
            .items_start()
            .gap(px(10.0))
            .child(oarchat_icon_badge(I::Link, 32.0))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        ui_row(8.0)
                            .w_full()
                            .justify_between()
                            .child(
                                tsb(store.tr("inviteQuickShareTitle"), 14.0, P::ink())
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .truncate(),
                            )
                            .child(active_dot),
                    )
                    .child(
                        tc(summary_text, 11.0, P::ink3())
                            .line_height(px(16.0))
                            .tabular_nums()
                            .truncate(),
                    ),
            );

        return members_card_shell(narrow, P::surface(), narrow)
            .test_id("members-quick-invite-card")
            .child(
                ui_col(10.0)
                    .w_full()
                    .p(px(14.0))
                    .child(top_hdr)
                    .child(code_strip),
            );
    }

    // Desktop / wide card
    let desktop_code_pill = center_v(
        ui_pressable("quick-invite-code", move || {
            copy_clip(store, copy_code_str.clone(), "settingsInvitesCopied");
        })
        .flex_shrink_0()
        .min_h(px(if touch_sized { 44.0 } else { 32.0 }))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::well()).border_color(P::line_strong())),
    )
    .tooltip(oarchat_tooltip(store.t("inviteCopyCode")))
    .child(
        tsb(code_val, 12.0, P::ink())
            .font_family(F::MONO)
            .tabular_nums(),
    );

    let leading_info = ui_row(12.0)
        .flex_1()
        .min_w(px(0.0))
        .child(
            center_v(
                view()
                    .flex_shrink_0()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::SM))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tide_icon(I::Link, 15.0, P::ink2())),
        )
        .child(
            ui_col(2.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(
                            tsb(store.tr("inviteQuickShareTitle"), 13.0, P::ink())
                                .line_height(px(19.0))
                                .truncate(),
                        )
                        .child(active_dot),
                )
                .child(
                    tc(summary_text, 11.0, P::ink3())
                        .line_height(px(16.0))
                        .tabular_nums()
                        .truncate(),
                ),
        );

    let trailing_actions = view()
        .flex_shrink_0()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(desktop_code_pill)
        .child(copy_link_btn)
        .child(qr_btn)
        .child(more_btn);

    let single_row = content_w >= 600.0;
    let inner = if single_row {
        ui_row(14.0)
            .w_full()
            .px(px(14.0))
            .py(px(12.0))
            .justify_between()
            .child(leading_info)
            .child(trailing_actions)
    } else {
        ui_col(10.0)
            .w_full()
            .px(px(14.0))
            .py(px(12.0))
            .child(leading_info)
            .child(trailing_actions)
    };

    members_card_shell(narrow, P::subtle(), false)
        .test_id("members-quick-invite-card")
        .child(inner)
}

#[allow(clippy::too_many_arguments)]
fn build_member_row(
    store: ClientStore,
    open_role: Signal<Option<Uuid>>,
    role_anim: PopoverAnimGuard<Uuid>,
    open_more: Signal<Option<Uuid>>,
    more_anim: PopoverAnimGuard<Uuid>,
    m: MemberItem,
    me_id: Option<Uuid>,
    my_role: &str,
    narrow_card: bool,
    touch_sized: bool,
    top_div: bool,
) -> View {
    let locale = store.locale.get();
    let uid = m.id;
    let is_me = me_id == Some(uid);
    let (can_change_role, can_remove) = member_permissions(my_role, &m.role, is_me);
    let r_lbl = role_label(store, &m.role);
    let cur_role = m.role.clone();
    let name_for_promote = m.display_name.clone();
    let name_for_deact = m.display_name.clone();
    let name_for_remove = m.display_name.clone();
    let deactivated = m.deactivated;

    let activity_label = match m.last_active_at {
        None => store.tr("settingsMembersNeverSeen"),
        Some(dt) => {
            let formatted = format_local_short_datetime(locale, dt);
            if narrow_card {
                store.tr_args("settingsMembersActiveShort", &[("date", &formatted)])
            } else {
                store.tr_args("settingsMembersLastSeen", &[("date", &formatted)])
            }
        }
    };
    let detail = if m.title.trim().is_empty() {
        activity_label
    } else {
        format!("{} · {activity_label}", m.title.trim())
    };

    let avatar_sz = if narrow_card { 36.0 } else { 34.0 };
    let av = reactive_avatar(
        store,
        &m.display_name,
        m.avatar_url.as_deref(),
        avatar_sz,
        false,
        (!m.deactivated).then_some(uid),
    );
    let mut name_row = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(
            tsb(
                m.display_name,
                if narrow_card { 15.0 } else { 14.0 },
                P::ink(),
            )
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .line_height(px(20.0))
            .truncate(),
        );
    if is_me {
        name_row = name_row.child(
            view()
                .test_id("member-you-badge")
                .flex_shrink_0()
                .px(px(6.0))
                .py(px(1.5))
                .rounded(px(R::FULL))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tsb(store.tr("settingsMembersYou"), 11.0, P::ink3()).line_height(px(13.0))),
        );
    }
    if deactivated {
        name_row = name_row.child(status_pill(
            &format!("member-deactivated-badge-{uid}"),
            store.tr("settingsMembersDeactivatedBadge"),
            PillTone::Danger,
        ));
    }

    let identity = ui_row(12.0).flex_1().min_w(px(0.0)).child(av).child(
        ui_col(2.0).flex_1().min_w(px(0.0)).child(name_row).child(
            tc(detail, 12.0, P::ink3())
                .line_height(px(16.0))
                .tabular_nums()
                .truncate(),
        ),
    );

    let divider_indent = if narrow_card { 64.0 } else { 62.0 };
    let wrap_with_div = |row: View| {
        if top_div {
            ui_col(0.0)
                .w_full()
                .child(
                    view()
                        .w_full()
                        .pl(px(divider_indent))
                        .pr(px(16.0))
                        .child(ui_divider()),
                )
                .child(row)
        } else {
            row
        }
    };

    // Mobile / narrow card: full-width tappable row -> bottom OarChatModalSheet
    if narrow_card || touch_sized {
        let has_actions = can_change_role || can_remove;
        let role_txt = tm(r_lbl, 12.0, P::ink3()).flex_shrink_0();
        let role_view = if cur_role == "owner" {
            view()
                .test_id(&format!("member-owner-badge-{uid}"))
                .flex_shrink_0()
                .tooltip(oarchat_tooltip(store.t("settingsRoleOwnerImmutableHint")))
                .child(role_txt)
        } else {
            view().flex_shrink_0().child(role_txt)
        };
        let inner = ui_row(8.0)
            .w_full()
            .pl(px(14.0))
            .pr(px(if has_actions { 52.0 } else { 14.0 }))
            .py(px(10.0))
            .child(identity)
            .child(role_view);
        if has_actions {
            let more_icon = center_v(with_icon_btn_feedback_store(
                ui_pressable(&format!("member-more-btn-{uid}"), move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::MemberActionSheet(uid)));
                })
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::FULL)),
                store,
            ))
            .child(tide_icon(I::MoreHoriz, 18.0, P::ink3()));
            let more_wrap = view()
                .absolute()
                .top(px(0.0))
                .bottom(px(0.0))
                .right(px(4.0))
                .items_center()
                .justify_center()
                .pointer_events(PointerEvents::BoxNone)
                .child(more_icon);
            let tappable = with_row_press_feedback(
                ui_pressable(&format!("settings-member-{uid}"), move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::MemberActionSheet(uid)));
                })
                .w_full(),
                store,
            )
            .child(inner);
            let row_shell = view().relative().w_full().child(tappable).child(more_wrap);
            return wrap_with_div(row_shell);
        }
        return wrap_with_div(inner.test_id(&format!("settings-member-{uid}")));
    }

    // Desktop row: inline Role dropdown (with Admin promotion confirmation!) + MoreHoriz menu
    let role_ref = element_ref();
    let role_ctrl = if can_change_role {
        let cur_role_menu = cur_role.clone();
        let promote_nm = name_for_promote;
        let pop = when(
            move || open_role.get() == Some(uid),
            move || {
                let close = move || {
                    if open_role.get_untracked() == Some(uid) {
                        open_role.set(None);
                    }
                };
                let is_admin = cur_role_menu == "admin";
                let is_member = cur_role_menu == "member";
                let p_nm = promote_nm.clone();
                let body = ui_col(2.0)
                    .w_full()
                    .child(popup_action_row(
                        &format!("member-role-opt-admin-{uid}"),
                        I::Shield,
                        store.tr("settingsRoleAdmin"),
                        is_admin,
                        false,
                        false,
                        move || {
                            close();
                            if !is_admin {
                                store.overlay.set(Some(Ov::ConfirmPromoteAdmin {
                                    user_id: uid,
                                    name: p_nm.clone(),
                                }));
                            }
                        },
                    ))
                    .child(popup_action_row(
                        &format!("member-role-opt-member-{uid}"),
                        I::User,
                        store.tr("settingsRoleMember"),
                        is_member,
                        false,
                        false,
                        move || {
                            close();
                            if !is_member {
                                live_api_ext::update_member_role(store, uid, "member".to_string());
                            }
                        },
                    ));
                anchored_popup(
                    store,
                    &role_ref,
                    168.0,
                    false,
                    store.viewport.get_untracked().reduce_motion || role_anim.skip_enter(uid),
                    &format!("member-role-menu-{uid}"),
                    close,
                    body,
                )
            },
        );
        ui_pressable(&format!("member-role-trigger-{uid}"), move || {
            open_more.set(None);
            open_role.set(if open_role.get_untracked() == Some(uid) {
                None
            } else {
                Some(uid)
            });
        })
        .element_ref(&role_ref)
        .flex_shrink_0()
        .min_h(px(30.0))
        .px(px(10.0))
        .py(px(5.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.bg(P::well()).border_color(P::line_strong()))
        .tooltip(oarchat_tooltip(store.t("settingsMembersChangeRole")))
        .flex_row()
        .items_center()
        .gap(px(4.0))
        .child(tm(r_lbl, 12.0, P::ink()))
        .child(tide_icon(I::ChevronDown, 13.0, P::ink3()))
        .child(pop)
    } else if cur_role == "owner" {
        view()
            .test_id(&format!("member-owner-badge-{uid}"))
            .flex_shrink_0()
            .px(px(9.0))
            .py(px(4.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .tooltip(oarchat_tooltip(store.t("settingsRoleOwnerImmutableHint")))
            .child(tm(r_lbl, 12.0, P::ink2()))
    } else {
        view()
            .flex_shrink_0()
            .px(px(9.0))
            .py(px(4.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(tm(r_lbl, 12.0, P::ink3()))
    };

    let mut trailing = ui_row(6.0).flex_shrink_0().child(role_ctrl);
    if can_remove {
        let more_ref = element_ref();
        let d_nm = name_for_deact;
        let r_nm = name_for_remove;
        let is_guest = m.role.eq_ignore_ascii_case("guest");
        let pop = when(
            move || open_more.get() == Some(uid),
            move || {
                let close = move || {
                    if open_more.get_untracked() == Some(uid) {
                        open_more.set(None);
                    }
                };
                let d_name = d_nm.clone();
                let r_name = r_nm.clone();
                let deact_row = if deactivated {
                    popup_action_row(
                        &format!("member-more-reactivate-{uid}"),
                        I::RotateCcw,
                        store.tr("settingsMembersReactivate"),
                        false,
                        false,
                        false,
                        move || {
                            close();
                            live_api_ext::set_member_deactivated(store, uid, false);
                        },
                    )
                } else {
                    popup_action_row(
                        &format!("member-more-deactivate-{uid}"),
                        I::AlertCircle,
                        store.tr("settingsMembersDeactivate"),
                        false,
                        true,
                        false,
                        move || {
                            close();
                            store.overlay.set(Some(Ov::ConfirmDeactivateMember {
                                user_id: uid,
                                name: d_name.clone(),
                            }));
                        },
                    )
                };
                let remove_row = popup_action_row(
                    &format!("member-more-remove-{uid}"),
                    I::Trash,
                    store.tr("settingsMembersRemove"),
                    false,
                    true,
                    false,
                    move || {
                        close();
                        let ov = if is_guest {
                            Ov::ConfirmRevokeGuest {
                                user_id: uid,
                                name: r_name.clone(),
                            }
                        } else {
                            Ov::ConfirmRemoveMember {
                                user_id: uid,
                                name: r_name.clone(),
                            }
                        };
                        store.overlay.set(Some(ov));
                    },
                );
                let mut body = ui_col(2.0).w_full();
                if !is_guest {
                    body = body
                        .child(deact_row)
                        .child(view().w_full().py(px(4.0)).px(px(4.0)).child(ui_divider()));
                }
                let body = body.child(remove_row);
                anchored_popup(
                    store,
                    &more_ref,
                    188.0,
                    false,
                    store.viewport.get_untracked().reduce_motion || more_anim.skip_enter(uid),
                    &format!("member-more-menu-{uid}"),
                    close,
                    body,
                )
            },
        );
        let more_btn = row_icon_action(
            &format!("member-more-btn-{uid}"),
            I::MoreHoriz,
            store.t("settingsMembersMoreActions"),
            false,
            false,
            move || {
                open_role.set(None);
                open_more.set(if open_more.get_untracked() == Some(uid) {
                    None
                } else {
                    Some(uid)
                });
            },
        )
        .element_ref(&more_ref)
        .child(pop);
        trailing = trailing.child(more_btn);
    }

    let row = ui_row(12.0)
        .test_id(&format!("settings-member-{uid}"))
        .w_full()
        .px(px(16.0))
        .py(px(11.0))
        .hover(|s| s.bg(P::subtle()))
        .child(identity)
        .child(trailing);
    wrap_with_div(row)
}

fn build_search_field(
    store: ClientStore,
    committed_query: Signal<String>,
    narrow: bool,
    touch_sized: bool,
) -> View {
    let composing = signal(false);
    let inp = input()
        .test_id("settings-members-search-input")
        .flex_1()
        .min_w(px(0.0))
        .value(move || store.settings_member_query.get())
        .placeholder(store.tr("settingsMembersSearchHint"))
        .text_size(px(if touch_sized { 14.0 } else { 13.0 }))
        .text_color(P::ink())
        .on_composition_change(move |c: &Composition| {
            composing.set(c.composing);
            if !c.composing {
                committed_query.set(store.settings_member_query.get_untracked());
            }
        })
        .on_change(move |v: &str| {
            store.settings_member_query.set(v.to_string());
            if !composing.get_untracked() {
                committed_query.set(v.to_string());
            }
        });
    let clear_btn = dynamic(move || {
        if store.settings_member_query.with(String::is_empty) {
            return view();
        }
        let sz = if touch_sized { 44.0 } else { 28.0 };
        center_v(
            ui_pressable("members-search-clear", move || {
                store.settings_member_query.set(String::new());
                committed_query.set(String::new());
            })
            .flex_shrink_0()
            .w(px(sz))
            .h(px(sz))
            .rounded(px(R::SM))
            .hover(|s| s.bg(P::subtle())),
        )
        .tooltip(oarchat_tooltip(store.t("close")))
        .child(tide_icon(
            I::Close,
            if touch_sized { 16.0 } else { 14.0 },
            P::ink3(),
        ))
    });
    let mut box_v = ui_row(if touch_sized { 8.0 } else { 6.0 })
        .min_h(px(if touch_sized { 44.0 } else { 32.0 }))
        .pl(px(10.0))
        .pr(px(4.0))
        .rounded(px(if touch_sized { R::MD } else { R::SM }))
        .bg(if narrow { P::well() } else { P::subtle() })
        .border_1()
        .border_color(if narrow { P::transparent() } else { P::line() })
        .focus_within(|s| s.border_color(P::accent()))
        .child(view().flex_shrink_0().child(tide_icon(
            I::Search,
            if touch_sized { 17.0 } else { 15.0 },
            P::ink3(),
        )))
        .child(inp)
        .child(clear_btn);
    if narrow {
        box_v = box_v.w_full();
    } else {
        box_v = box_v.w(px(236.0));
    }
    box_v
}

#[allow(clippy::too_many_arguments)]
fn build_members_section(
    store: ClientStore,
    committed_query: Signal<String>,
    open_role: Signal<Option<Uuid>>,
    role_anim: PopoverAnimGuard<Uuid>,
    open_more: Signal<Option<Uuid>>,
    more_anim: PopoverAnimGuard<Uuid>,
    my_role: String,
    narrow: bool,
    narrow_card: bool,
    touch_sized: bool,
) -> View {
    let count_view = dynamic(move || count_pill(store.members.with(|ms| ms.len().to_string())));
    let hdr = section_header(
        store.tr("sectionMembers"),
        Some(view().child(count_view)),
        narrow,
        (!narrow).then(|| build_search_field(store, committed_query, false, touch_sized)),
    );

    let mut card = members_card_shell(narrow, P::surface(), narrow);
    if narrow {
        card = card.child(
            view()
                .w_full()
                .px(px(12.0))
                .pt(px(12.0))
                .pb(px(if my_role == "admin" { 10.0 } else { 12.0 }))
                .child(build_search_field(
                    store,
                    committed_query,
                    true,
                    touch_sized,
                )),
        );
        if my_role != "admin" {
            card = card.child(ui_divider());
        }
    }

    if my_role == "admin" {
        let banner = view()
            .test_id("members-admin-readonly-banner")
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .flex_row()
            .items_start()
            .gap(px(8.0))
            .child(
                view()
                    .flex_shrink_0()
                    .pt(px(2.0))
                    .child(tide_icon(I::Info, 14.0, P::ink3())),
            )
            .child(
                tc(store.tr("settingsMembersAdminReadOnly"), 12.0, P::ink3())
                    .flex_1()
                    .min_w(px(0.0))
                    .line_height(px(17.0)),
            );
        card = card
            .child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .pt(px(if narrow { 0.0 } else { 12.0 }))
                    .pb(px(12.0))
                    .child(banner),
            )
            .child(ui_divider());
    }

    let rows_body = dynamic(move || {
        let _loc = store.locale.get();
        let q_raw = committed_query.get();
        let q = q_raw.trim().to_ascii_lowercase();
        let filtered: Arc<Vec<MemberItem>> = Arc::new(store.members.with(|all| {
            if q.is_empty() {
                all.clone()
            } else {
                all.iter()
                    .filter(|m| {
                        m.display_name.to_ascii_lowercase().contains(&q)
                            || m.title.to_ascii_lowercase().contains(&q)
                            || m.email.to_ascii_lowercase().contains(&q)
                    })
                    .cloned()
                    .collect()
            }
        }));
        if filtered.is_empty() {
            return ui_col(10.0)
                .key("members-empty")
                .test_id("members-search-empty")
                .w_full()
                .px(px(16.0))
                .py(px(28.0))
                .items_center()
                .child(oarchat_icon_badge(I::Search, 36.0))
                .child(tc(store.tr("settingsMembersEmpty"), 13.0, P::ink3()));
        }
        let me_id = effective_me_id(store);
        if filtered.len() > 24 {
            let cnt = filtered.len();
            let key_d = filtered.clone();
            let role_owned = my_role.clone();
            let lst = list(cnt, move |pos: Position| {
                let (d, r) = (filtered.clone(), role_owned.clone());
                dynamic(move || {
                    let i = pos.index();
                    d.get(i).cloned().map_or_else(view, |m| {
                        build_member_row(
                            store,
                            open_role,
                            role_anim,
                            open_more,
                            more_anim,
                            m,
                            me_id,
                            &r,
                            narrow_card,
                            touch_sized,
                            i > 0,
                        )
                    })
                })
            })
            .key_at(move |i| {
                key_d
                    .get(i)
                    .map_or_else(|| i.to_string(), |m| m.id.to_string())
            })
            .estimated_item_size(px(64.0))
            .bounces(false)
            .oarchat_vertical_scroll(false)
            .w_full()
            .h(px(520.0));
            return view().key("members-virt-wrap").w_full().child(lst);
        }
        let mut col = ui_col(0.0).key("members-col").w_full();
        for (idx, m) in filtered.iter().cloned().enumerate() {
            let mid = m.id;
            col = col.child(
                build_member_row(
                    store,
                    open_role,
                    role_anim,
                    open_more,
                    more_anim,
                    m,
                    me_id,
                    &my_role,
                    narrow_card,
                    touch_sized,
                    idx > 0,
                )
                .key(format!("member-row-{mid}")),
            );
        }
        col
    });

    ui_col(0.0)
        .test_id("members-list-section")
        .w_full()
        .child(hdr)
        .child(card.child(rows_body))
}

#[allow(clippy::too_many_arguments)]
fn build_invite_row(
    store: ClientStore,
    inv: &WorkspaceInviteItem,
    vp: ViewportProfile,
    narrow_card: bool,
    touch_sized: bool,
    can_manage: bool,
    resending_id: Option<&str>,
    top_div: bool,
) -> View {
    let is_email = inv.is_email_invite();
    let is_valid = inv.is_valid_now();
    let (status_lbl, tone) = if inv.is_revoked() {
        (store.tr("settingsInvitesStatusRevoked"), PillTone::Neutral)
    } else if inv.is_expired() {
        (store.tr("settingsInvitesStatusExpired"), PillTone::Neutral)
    } else if inv.is_exhausted() {
        if is_email {
            (store.tr("inviteEmailAcceptedBadge"), PillTone::Green)
        } else {
            (store.tr("settingsInvitesStatusExhausted"), PillTone::Amber)
        }
    } else if is_email {
        (store.tr("inviteEmailPendingBadge"), PillTone::Green)
    } else {
        (store.tr("settingsInvitesStatusActive"), PillTone::Green)
    };

    let headline = if is_email {
        inv.target_email.clone().unwrap_or_default()
    } else if inv.has_code() {
        inv.code.clone()
    } else {
        store.tr("inviteLegacyCodeUnavailable")
    };
    let use_mono = !is_email && inv.has_code();
    let mut headline_txt =
        tsb(headline, 13.0, if is_valid { P::ink() } else { P::ink3() }).line_height(px(19.0));
    if use_mono {
        headline_txt = headline_txt.font_family(F::MONO).tabular_nums();
    }

    let mut head_wrap = view()
        .w_full()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0))
        .child(headline_txt)
        .child(status_pill("", status_lbl, tone))
        .child(meta_pill(role_label(store, &inv.role)));

    if !is_email {
        let used_lbl = match inv.max_uses {
            Some(m) if m < 10_000 => {
                let us = inv.used_count.to_string();
                let ms = m.to_string();
                store.tr_args("settingsInvitesUsed", &[("used", &us), ("max", &ms)])
            }
            _ => store.tr("inviteMaxUsesUnlimited"),
        };
        head_wrap = head_wrap.child(
            tc(used_lbl, 12.0, P::ink3())
                .line_height(px(16.0))
                .tabular_nums(),
        );
    }

    let mut meta_parts = Vec::with_capacity(3);
    if let Some(ref note) = inv.note
        && !note.trim().is_empty()
    {
        meta_parts.push(note.trim().to_string());
    }
    if let Some(ref creator) = inv.creator_name
        && !creator.trim().is_empty()
    {
        meta_parts.push(store.tr_args("settingsInvitesCreatedBy", &[("name", creator)]));
    }
    meta_parts.push(format_invite_expiry(store, inv));

    let info_col = ui_col(3.0).flex_1().min_w(px(0.0)).child(head_wrap).child(
        tc(meta_parts.join(" · "), 12.0, P::ink3())
            .line_height(px(16.5))
            .tabular_nums(),
    );

    let badge = center_v(
        view()
            .flex_shrink_0()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line()),
    )
    .child(tide_icon(
        if is_email { I::Mail } else { I::Link },
        16.0,
        if is_valid { P::ink2() } else { P::ink4() },
    ));

    let btn_vp = ViewportProfile {
        is_touch: touch_sized,
        ..vp
    };
    let mut actions: Vec<View> = Vec::new();
    if is_valid {
        if !is_email && inv.has_code() {
            let copy_url = if inv.invite_url.trim().is_empty() {
                format!("oarchat://invite/{}", inv.code)
            } else {
                inv.invite_url.clone()
            };
            let qr_code = inv.code.clone();
            let qr_url = copy_url.clone();
            actions.push(row_icon_action(
                &format!("invite-copy-{}", inv.id),
                I::Copy,
                store.t("inviteCopyLink"),
                touch_sized,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    copy_clip(store, copy_url.clone(), "inviteLinkCopied");
                },
            ));
            actions.push(row_icon_action(
                &format!("invite-qr-{}", inv.id),
                I::QrCode,
                store.t("inviteShowQr"),
                touch_sized,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::InviteQrCode {
                        code: qr_code.clone(),
                        url: qr_url.clone(),
                    }));
                },
            ));
        }
        if can_manage && is_email {
            let iid = inv.id.clone();
            let busy_any = resending_id.is_some();
            actions.push(oarchat_action_button(
                &format!("invite-resend-{}", inv.id),
                None,
                store.t("inviteResendAction"),
                BVar::Soft,
                btn_vp,
                !busy_any,
                false,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    live_api_ext::resend_email_invite(store, iid.clone());
                },
            ));
        }
        if can_manage {
            let iid = inv.id.clone();
            actions.push(oarchat_action_button(
                &format!("invite-revoke-{}", inv.id),
                None,
                store.t("settingsInvitesRevoke"),
                BVar::DangerSoft,
                btn_vp,
                true,
                false,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::ConfirmRevokeInvite {
                        invite_id: iid.clone(),
                    }));
                },
            ));
        }
    }

    let row = if narrow_card && !actions.is_empty() {
        let act_wrap = actions.into_iter().fold(
            view()
                .w_full()
                .pl(px(46.0))
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0)),
            |w, b| w.child(b),
        );
        ui_col(8.0)
            .test_id(&format!("invite-row-{}", inv.id))
            .w_full()
            .px(px(16.0))
            .pt(px(12.0))
            .pb(px(10.0))
            .child(
                view()
                    .w_full()
                    .flex_row()
                    .items_start()
                    .gap(px(12.0))
                    .child(badge)
                    .child(info_col),
            )
            .child(act_wrap)
    } else {
        let mut r = ui_row(12.0)
            .test_id(&format!("invite-row-{}", inv.id))
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .hover(|s| s.bg(P::subtle()))
            .child(badge)
            .child(info_col);
        if !actions.is_empty() {
            let act_wrap = actions.into_iter().fold(
                view()
                    .flex_shrink_0()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0)),
                |w, b| w.child(b),
            );
            r = r.child(act_wrap);
        }
        r
    };

    if top_div {
        ui_col(0.0)
            .w_full()
            .child(
                view()
                    .w_full()
                    .pl(px(62.0))
                    .pr(px(16.0))
                    .child(ui_divider()),
            )
            .child(row)
    } else {
        row
    }
}

#[allow(clippy::too_many_arguments)]
fn build_invites_section(
    store: ClientStore,
    vp: ViewportProfile,
    narrow: bool,
    narrow_card: bool,
    touch_sized: bool,
    can_manage: bool,
) -> View {
    let invites = store.workspace_invites.get();
    let loading = store.invites_loading.get();
    let creating = store.invites_creating_quick.get();
    let resending_id = store.invites_resending_id.get();
    let invite_err = store.invite_link_error.get();
    let show_records = store.invites_drawer_expanded.get();
    let show_history = store.invites_history_expanded.get();
    let btn_vp = ViewportProfile {
        is_touch: touch_sized,
        ..vp
    };

    let active_email: Vec<WorkspaceInviteItem> = invites
        .iter()
        .filter(|i| i.is_email_invite() && i.is_valid_now())
        .cloned()
        .collect();
    let active_links: Vec<WorkspaceInviteItem> = invites
        .iter()
        .filter(|i| i.is_link_invite() && i.is_valid_now())
        .cloned()
        .collect();
    let historical: Vec<WorkspaceInviteItem> = invites
        .iter()
        .filter(|i| !i.is_valid_now())
        .cloned()
        .collect();

    let mut root = ui_col(0.0).test_id("members-invites-section").w_full();

    if let Some(err) = invite_err {
        root = root.child(
            view()
                .key("members-invites-error-wrap")
                .w_full()
                .pb(px(12.0))
                .child(oarchat_dialog_banner(
                    "members-invites-error",
                    err,
                    BTone::Error,
                )),
        );
    }

    // 1. Pending Email Invites Card (shown when active email invites exist)
    if !active_email.is_empty() {
        let email_hdr = section_header(
            store.tr("invitePendingEmailTitle"),
            Some(count_pill(active_email.len().to_string())),
            narrow,
            None,
        )
        .key("members-pending-email-hdr");
        let mut email_card = members_card_shell(narrow, P::surface(), narrow)
            .key("members-pending-email-card")
            .test_id("members-pending-email-card");
        for (i, inv) in active_email.iter().enumerate() {
            email_card = email_card.child(
                build_invite_row(
                    store,
                    inv,
                    vp,
                    narrow_card,
                    touch_sized,
                    can_manage,
                    resending_id.as_deref(),
                    i > 0,
                )
                .key(format!("inv-email-{}", inv.id)),
            );
        }
        root = root.child(email_hdr).child(email_card).child(
            view()
                .key("members-pending-email-spacer")
                .h(px(if narrow { 16.0 } else { 18.0 })),
        );
    }

    // 2. Collapsible Invite Links & Records Card
    let active_badge_txt = store.tr_args(
        "inviteActiveCountBadge",
        &[("count", &active_links.len().to_string())],
    );
    let mut hdr_left = ui_row(8.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tide_icon(I::Link, 16.0, P::ink3()))
        .child(
            tsb(
                store.tr("inviteLinksAndRecordsTitle"),
                if touch_sized { 14.0 } else { 13.0 },
                P::ink(),
            )
            .flex_1()
            .min_w(px(0.0))
            .truncate(),
        );
    if !narrow && !active_links.is_empty() {
        hdr_left = hdr_left.child(count_pill(active_badge_txt.clone()));
    }

    let toggle_btn = ui_pressable("invites-drawer-toggle", move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        store
            .invites_drawer_expanded
            .set(!store.invites_drawer_expanded.get_untracked());
    })
    .flex_1()
    .min_w(px(0.0))
    .min_h(px(if touch_sized { 52.0 } else { 48.0 }))
    .pl(px(14.0))
    .pr(px(8.0))
    .py(px(8.0))
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(8.0))
    .child(hdr_left);

    let mut hdr_right = ui_row(6.0).flex_shrink_0().pr(px(12.0));
    if narrow && !active_links.is_empty() {
        hdr_right = hdr_right.child(tc(active_badge_txt, 12.0, P::ink3()).tabular_nums());
    }
    if !narrow && can_manage {
        hdr_right = hdr_right.child(oarchat_action_button(
            "invites-drawer-generate-link",
            Some(I::Plus),
            store.t("inviteCreateCustomLink"),
            BVar::Secondary,
            ViewportProfile {
                is_touch: false,
                ..vp
            },
            !creating,
            false,
            false,
            move || {
                store.open_invite_workspace();
                store.invite_show_link_options.set(true);
            },
        ));
    }
    let chev = center_v(
        ui_pressable("invites-drawer-chevron", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store
                .invites_drawer_expanded
                .set(!store.invites_drawer_expanded.get_untracked());
        })
        .w(px(if touch_sized { 44.0 } else { 24.0 }))
        .h(px(if touch_sized { 44.0 } else { 24.0 }))
        .rounded(px(R::XS)),
    )
    .child(tide_icon(
        if show_records {
            I::ChevronDown
        } else {
            I::ChevronRight
        },
        16.0,
        P::ink3(),
    ));
    hdr_right = hdr_right.child(chev);

    let drawer_hdr = ui_row(0.0)
        .key("members-invites-drawer-hdr")
        .w_full()
        .hover(|s| s.bg(P::subtle()))
        .child(toggle_btn)
        .child(hdr_right);

    let mut drawer_card = members_card_shell(narrow, P::surface(), narrow)
        .key("members-invites-drawer")
        .test_id("members-invites-drawer");
    drawer_card = drawer_card.child(drawer_hdr);

    if show_records {
        drawer_card = drawer_card.child(ui_divider().key("invites-drawer-div"));
        if narrow && can_manage {
            drawer_card = drawer_card.child(
                view()
                    .key("invites-drawer-mobile-gen")
                    .w_full()
                    .px(px(12.0))
                    .pt(px(10.0))
                    .pb(px(6.0))
                    .child(oarchat_action_button(
                        "invites-drawer-generate-link",
                        Some(I::Plus),
                        store.t("inviteCreateCustomLink"),
                        BVar::Soft,
                        btn_vp,
                        !creating,
                        true,
                        false,
                        move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            store.open_invite_workspace();
                            store.invite_show_link_options.set(true);
                        },
                    )),
            );
        }

        if loading {
            let inv_row = |w1: f32, w2: f32| {
                ui_row(10.0)
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(R::SM))
                            .bg(P::well()),
                    )
                    .child(
                        ui_col(6.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                view()
                                    .w(relative(w1))
                                    .h(px(12.0))
                                    .rounded(px(4.5))
                                    .bg(P::well()),
                            )
                            .child(
                                view()
                                    .w(relative(w2))
                                    .h(px(10.0))
                                    .rounded(px(4.0))
                                    .bg(P::subtle()),
                            ),
                    )
                    .child(
                        view()
                            .flex_shrink_0()
                            .w(px(56.0))
                            .h(px(28.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle()),
                    )
            };
            let sk = ui_col(0.0)
                .test_id("invites-loading-skeleton")
                .w_full()
                .child(inv_row(0.58, 0.78))
                .child(ui_divider())
                .child(inv_row(0.48, 0.70))
                .child(ui_divider())
                .child(inv_row(0.64, 0.82));
            drawer_card =
                drawer_card.child(skeleton_pulse(sk, vp.reduce_motion).key("invites-loading"));
        } else if active_links.is_empty() {
            drawer_card =
                drawer_card.child(view().key("invites-empty").w_full().p(px(16.0)).child(tc(
                    store.tr("settingsInvitesEmpty"),
                    13.0,
                    P::ink3(),
                )));
        } else {
            for (i, inv) in active_links.iter().enumerate() {
                drawer_card = drawer_card.child(
                    build_invite_row(
                        store,
                        inv,
                        vp,
                        narrow_card,
                        touch_sized,
                        can_manage,
                        resending_id.as_deref(),
                        i > 0,
                    )
                    .key(format!("inv-link-{}", inv.id)),
                );
            }
        }

        if !historical.is_empty() {
            let hist_lbl = if show_history {
                store.tr("inviteHideHistory")
            } else {
                store.tr_args(
                    "inviteShowHistory",
                    &[("count", &historical.len().to_string())],
                )
            };
            let hist_btn = oarchat_action_button(
                "invites-history-toggle",
                Some(if show_history {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                }),
                hist_lbl,
                BVar::Ghost,
                btn_vp,
                true,
                false,
                false,
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store
                        .invites_history_expanded
                        .set(!store.invites_history_expanded.get_untracked());
                },
            );
            drawer_card = drawer_card
                .child(ui_divider().key("invites-hist-div"))
                .child(
                    view()
                        .key("invites-hist-toggle-wrap")
                        .w_full()
                        .px(px(8.0))
                        .py(px(4.0))
                        .items_start()
                        .child(hist_btn),
                );
            if show_history {
                for inv in &historical {
                    drawer_card = drawer_card.child(
                        build_invite_row(
                            store,
                            inv,
                            vp,
                            narrow_card,
                            touch_sized,
                            false,
                            None,
                            true,
                        )
                        .key(format!("inv-hist-{}", inv.id)),
                    );
                }
            }
        }
    }

    root.child(drawer_card)
}

pub(crate) fn mobile_members_invite_header_btn(store: ClientStore) -> View {
    let can_manage = matches!(my_ws_role(store).as_str(), "owner" | "admin");
    if !can_manage {
        return view();
    }
    let has_ws = store.active_workspace().is_some();
    let use_primary = has_ws && store.overlay.get().is_none();
    let pill = ui_row(4.0)
        .h(px(34.0))
        .px(px(12.0))
        .rounded(px(R::SM))
        .bg(if use_primary {
            P::brand_surface()
        } else if has_ws {
            P::subtle()
        } else {
            P::well()
        })
        .border_1()
        .border_color(if use_primary {
            P::transparent()
        } else {
            P::line_strong()
        })
        .child(tide_icon(
            I::Plus,
            14.0,
            if use_primary {
                P::on_brand()
            } else if has_ws {
                P::ink()
            } else {
                P::ink4()
            },
        ))
        .child(
            tsb(
                store.tr("inviteMembersShort"),
                13.0,
                if use_primary {
                    P::on_brand()
                } else if has_ws {
                    P::ink()
                } else {
                    P::ink4()
                },
            )
            .truncate(),
        );
    let btn = if has_ws {
        ui_pressable("settings-header-invite", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.open_invite_workspace();
        })
        .hover(|s| s.opacity(0.92))
    } else {
        view()
            .test_id("settings-header-invite")
            .role(AccessibilityRole::Button)
            .opacity(0.6)
    };
    center_v(
        btn.flex_shrink_0()
            .min_w(px(44.0))
            .min_h(px(44.0))
            .px(px(4.0)),
    )
    .child(pill)
}

pub(crate) fn members_invites_section(store: ClientStore) -> View {
    let open_role: Signal<Option<Uuid>> = signal(None);
    let role_anim = PopoverAnimGuard::new(open_role);
    let open_more: Signal<Option<Uuid>> = signal(None);
    let more_anim = PopoverAnimGuard::new(open_more);
    let quick_menu_open = signal(false);
    let quick_anim = PopoverAnimGuard::<()>::from_bool(quick_menu_open);
    let committed_query = signal(store.settings_member_query.get_untracked());
    effect(move || {
        if store.settings_member_query.with(String::is_empty)
            && !committed_query.with_untracked(String::is_empty)
        {
            committed_query.set(String::new());
        }
    });

    let layout_key = computed(move || {
        let vp = store.viewport.get();
        let vf = store.viewport_flags_memo.get();
        let loc = store.locale.get();
        let role = my_ws_role(store);
        (
            vf.is_compact_shell,
            vf.is_touch,
            vp.width < 840.0,
            vp.width < 520.0,
            vp.width < 360.0,
            vf.text_scale_pct,
            loc,
            role,
        )
    });

    view()
        .test_id("members-section-root")
        .w_full()
        .child(dynamic(move || {
            let (compact_shell, _, _, _, _, _, _, my_role) = layout_key.get();
            let vp = store.viewport.get_untracked();
            let content_w = members_content_width(vp, compact_shell);
            let narrow = vp.width < 840.0 || compact_shell;
            let narrow_card = vp.width < 520.0;
            let touch_sized = vp.is_touch || narrow_card;
            let can_manage = matches!(my_role.as_str(), "owner" | "admin");
            let gap = if narrow { 16.0 } else { 20.0 };

            let quick = dynamic(move || {
                let _loc = store.locale.get();
                build_quick_invite_section(
                    store,
                    vp,
                    content_w,
                    narrow,
                    narrow_card,
                    touch_sized,
                    can_manage,
                    quick_menu_open,
                    quick_anim,
                )
            });
            let members = build_members_section(
                store,
                committed_query,
                open_role,
                role_anim,
                open_more,
                more_anim,
                my_role,
                narrow,
                narrow_card,
                touch_sized,
            );
            let invites = dynamic(move || {
                let _loc = store.locale.get();
                build_invites_section(store, vp, narrow, narrow_card, touch_sized, can_manage)
            });
            let guests = dynamic(move || {
                let _loc = store.locale.get();
                build_external_guests_section(store, vp, narrow_card, touch_sized, can_manage)
            });
            ui_col(gap)
                .w_full()
                .child(quick)
                .child(members)
                .child(invites)
                .child(guests)
        }))
}

fn build_external_guests_section(
    store: ClientStore,
    vp: ViewportProfile,
    narrow_card: bool,
    touch_sized: bool,
    can_manage: bool,
) -> View {
    if !can_manage {
        return view();
    }
    let guests = store.workspace_guests.get();
    let invite_btn = oarchat_action_button(
        "members-invite-guest-btn",
        Some(I::Link),
        store.t("settingsGuestsInviteBtn"),
        BVar::Secondary,
        ViewportProfile {
            is_touch: touch_sized,
            ..vp
        },
        true,
        false,
        false,
        move || {
            let def_ch = store
                .channels
                .with_untracked(|chs| chs.iter().find(|c| c.kind != "dm").map(|c| c.id));
            store
                .guest_invite_channel_ids
                .set(def_ch.into_iter().collect());
            store.overlay.set(Some(Ov::InviteGuest));
        },
    );

    let header = ui_row(12.0)
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_between()
        .child(
            ui_col(3.0)
                .flex_1()
                .min_w(px(180.0))
                .child(
                    tsb(store.t("settingsGuestsSectionTitle"), 15.0, P::ink())
                        .line_height(px(21.0)),
                )
                .child(
                    tc(store.t("settingsGuestsSectionSub"), 12.0, P::ink3()).line_height(px(18.0)),
                ),
        )
        .child(invite_btn);

    let mut card = members_card_shell(narrow_card, P::surface(), false)
        .test_id("members-external-guests-section")
        .p(px(16.0))
        .gap(px(12.0))
        .child(header);

    if guests.is_empty() {
        card = card.child(
            view()
                .w_full()
                .p(px(14.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tc(store.t("settingsGuestsEmpty"), 13.0, P::ink3()).line_height(px(19.0))),
        );
    } else {
        let mut list = ui_col(8.0).w_full();
        for g in guests {
            let uid = g.user_id;
            let email = g.email.clone();
            let email_resend = g.email.clone();
            let dname = g.display_name.clone();
            let dname_rev = g.display_name.clone();
            let ch_ids: Vec<Uuid> = g.channels.iter().map(|c| c.id).collect();
            let kind_key = if g.guest_kind == "multi_channel" {
                "settingsGuestKindMulti"
            } else {
                "settingsGuestKindSingle"
            };
            let kind_pill = view()
                .px(px(8.0))
                .py(px(2.0))
                .rounded(px(R::FULL))
                .bg(P::surface())
                .border_1()
                .border_color(P::selection_border())
                .child(tsb(store.t(kind_key), 11.0, P::accent()).line_height(px(16.0)));

            let mut ch_row = ui_row(6.0).flex_wrap().items_center();
            for ch in &g.channels {
                ch_row = ch_row.child(
                    view()
                        .px(px(8.0))
                        .py(px(2.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(tm(format!("#{}", ch.name), 12.0, P::ink2()).line_height(px(16.0))),
                );
            }

            let resend_btn = oarchat_action_button(
                &format!("guest-resend-btn-{uid}"),
                Some(I::Mail),
                store.t("settingsGuestResendBtn"),
                BVar::Secondary,
                ViewportProfile {
                    is_touch: touch_sized,
                    ..vp
                },
                true,
                false,
                false,
                move || {
                    live_api_ext::resend_guest_magic_link(
                        store,
                        email_resend.clone(),
                        ch_ids.clone(),
                    );
                },
            );
            let revoke_btn = oarchat_action_button(
                &format!("guest-revoke-btn-{uid}"),
                None,
                store.t("settingsGuestRevokeBtn"),
                BVar::Ghost,
                ViewportProfile {
                    is_touch: touch_sized,
                    ..vp
                },
                true,
                false,
                false,
                move || {
                    store.overlay.set(Some(Ov::ConfirmRevokeGuest {
                        user_id: uid,
                        name: dname_rev.clone(),
                    }));
                },
            );

            let row = view()
                .test_id(&format!("guest-row-{uid}"))
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .flex_col()
                .gap(px(8.0))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .flex_wrap()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(160.0))
                                .child(
                                    ui_row(8.0)
                                        .flex_wrap()
                                        .items_center()
                                        .child(tsb(dname, 14.0, P::ink()).line_height(px(20.0)))
                                        .child(kind_pill),
                                )
                                .child(tc(email, 12.0, P::ink3()).line_height(px(18.0))),
                        )
                        .child(ui_row(8.0).flex_wrap().child(resend_btn).child(revoke_btn)),
                )
                .child(ch_row);
            list = list.child(row);
        }
        card = card.child(list);
    }

    card
}

pub(crate) fn overlay_member_action_sheet(
    store: ClientStore,
    uid: Uuid,
    vp: ViewportProfile,
) -> View {
    let mem = store
        .member_index_memo
        .with_untracked(|ix| ix.by_id(uid).cloned());
    let name = mem
        .as_ref()
        .map_or_else(|| store.tr("auditTagMembers"), |m| m.display_name.clone());
    let av_url = mem.as_ref().and_then(|m| m.avatar_url.clone());
    let cur_role = mem
        .as_ref()
        .map_or_else(|| "member".to_string(), |m| m.role.clone());
    let deactivated = mem.as_ref().is_some_and(|m| m.deactivated);
    let is_me = effective_me_id_untracked(store) == Some(uid);
    let my_role = untracked(|| my_ws_role(store));
    let (can_change_role, can_remove) = member_permissions(&my_role, &cur_role, is_me);
    let r_lbl = role_label(store, &cur_role);

    let close = move || store.overlay.set(None);

    // Mobile / compact docked Warm Ceramic bottom sheet
    if store
        .viewport_flags_memo
        .get_untracked()
        .is_touch_or_compact
    {
        let av = reactive_avatar(
            store,
            &name,
            av_url.as_deref(),
            38.0,
            false,
            (!deactivated).then_some(uid),
        );
        let mut spec =
            BottomSheetSpec::new("dialog-member-actions").header(SheetHeader::with_thumb(
                av,
                name.clone(),
                Some(r_lbl),
                Some("dialog-member-actions-close".to_string()),
                store.tr("close"),
            ));

        if can_change_role {
            let is_admin = cur_role == "admin";
            let is_member = cur_role == "member";
            let nm_adm = name.clone();
            spec = spec.group(vec![
                SheetRow::action(
                    "member-sheet-role-admin",
                    I::Shield,
                    store.tr("settingsRoleAdmin"),
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        if is_admin {
                            store.overlay.set(None);
                        } else {
                            store.overlay.set(Some(Ov::ConfirmPromoteAdmin {
                                user_id: uid,
                                name: nm_adm.clone(),
                            }));
                        }
                    },
                )
                .with_selected(is_admin),
                SheetRow::action(
                    "member-sheet-role-member",
                    I::User,
                    store.tr("settingsRoleMember"),
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        if is_member {
                            store.overlay.set(None);
                        } else {
                            live_api_ext::update_member_role(store, uid, "member".to_string());
                        }
                    },
                )
                .with_selected(is_member),
            ]);
        }

        if can_remove {
            let nm_deact = name.clone();
            let nm_rem = name;
            let deact_row = if deactivated {
                SheetRow::action(
                    "member-sheet-deactivate",
                    I::RotateCcw,
                    store.tr("settingsMembersReactivate"),
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        live_api_ext::set_member_deactivated(store, uid, false);
                    },
                )
            } else {
                SheetRow::danger(
                    "member-sheet-deactivate",
                    I::AlertCircle,
                    store.tr("settingsMembersDeactivate"),
                    move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        store.overlay.set(Some(Ov::ConfirmDeactivateMember {
                            user_id: uid,
                            name: nm_deact.clone(),
                        }));
                    },
                )
            };
            let is_guest = cur_role.eq_ignore_ascii_case("guest");
            let remove_row = SheetRow::danger(
                "member-sheet-remove",
                I::Trash,
                store.tr("settingsMembersRemove"),
                move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    let ov = if is_guest {
                        Ov::ConfirmRevokeGuest {
                            user_id: uid,
                            name: nm_rem.clone(),
                        }
                    } else {
                        Ov::ConfirmRemoveMember {
                            user_id: uid,
                            name: nm_rem.clone(),
                        }
                    };
                    store.overlay.set(Some(ov));
                },
            );
            let mut group = Vec::new();
            if !is_guest {
                group.push(deact_row);
            }
            group.push(remove_row);
            spec = spec.group(group);
        }

        return oarchat_bottom_sheet_overlay(
            Some("dialog-member-actions-backdrop"),
            None,
            spec,
            vp,
            move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            },
            close,
        );
    }

    // Desktop fallback dialog (e.g. triggered from outside Settings)
    let mut col = ui_col(8.0).w_full();
    if !is_me {
        let nm_dm = name.clone();
        col = col.child(oarchat_action_button(
            "member-act-dm",
            None,
            store.t("nshMemberActDm"),
            BVar::Secondary,
            vp,
            true,
            true,
            false,
            move || {
                batch(|| {
                    store.overlay.set(None);
                    store.close_settings();
                });
                live_api_ext::start_direct_message(store, uid, nm_dm.clone());
            },
        ));
    }
    if can_change_role {
        let is_admin = cur_role == "admin";
        let nm_pr = name.clone();
        col = col.child(oarchat_action_button(
            "member-act-role",
            None,
            store.t(if is_admin {
                "nshMemberActMakeMember"
            } else {
                "nshMemberActMakeAdmin"
            }),
            BVar::Secondary,
            vp,
            true,
            true,
            false,
            move || {
                if is_admin {
                    live_api_ext::update_member_role(store, uid, "member".to_string());
                } else {
                    store.overlay.set(Some(Ov::ConfirmPromoteAdmin {
                        user_id: uid,
                        name: nm_pr.clone(),
                    }));
                }
            },
        ));
    }
    if can_remove {
        let is_guest = cur_role.eq_ignore_ascii_case("guest");
        let nm_d = name.clone();
        let nm_r = name.clone();
        if !is_guest {
            col = col.child(oarchat_action_button(
                "member-act-deactivate",
                None,
                store.t(if deactivated {
                    "settingsMembersReactivate"
                } else {
                    "settingsMembersDeactivate"
                }),
                BVar::Secondary,
                vp,
                true,
                true,
                false,
                move || {
                    if deactivated {
                        live_api_ext::set_member_deactivated(store, uid, false);
                    } else {
                        store.overlay.set(Some(Ov::ConfirmDeactivateMember {
                            user_id: uid,
                            name: nm_d.clone(),
                        }));
                    }
                },
            ));
        }
        col = col.child(oarchat_action_button(
            "member-act-remove",
            None,
            store.t("settingsMembersRemove"),
            BVar::Danger,
            vp,
            true,
            true,
            false,
            move || {
                let ov = if is_guest {
                    Ov::ConfirmRevokeGuest {
                        user_id: uid,
                        name: nm_r.clone(),
                    }
                } else {
                    Ov::ConfirmRemoveMember {
                        user_id: uid,
                        name: nm_r.clone(),
                    }
                };
                store.overlay.set(Some(ov));
            },
        ));
    }
    let footer = oarchat_action_button(
        "member-act-close",
        None,
        store.t("close"),
        BVar::Ghost,
        vp,
        true,
        false,
        false,
        close,
    );
    oarchat_ui::oarchat_dialog_dismissible(
        "dialog-member-actions",
        &name,
        Some(store.t("nshMemberActSub")),
        vp,
        || true,
        close,
        col,
        footer,
    )
}

#[cfg(test)]
mod s5c6_member_permissions_tests {
    use super::member_permissions;

    #[test]
    fn guest_permissions_disallow_role_change_and_allow_owner_admin_revoke() {
        assert_eq!(member_permissions("owner", "guest", false), (false, true));
        assert_eq!(member_permissions("admin", "guest", false), (false, true));
        assert_eq!(member_permissions("member", "guest", false), (false, false));
        assert_eq!(member_permissions("owner", "guest", true), (false, false));
    }
}
