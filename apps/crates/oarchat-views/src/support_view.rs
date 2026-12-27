//! Shared Pure Rust NSH Live Support UI (`>= 92%` shared across Desktop & Mobile):
//! - Workspace Settings -> Live Support (`live_support_settings_section`)
//! - Desktop Floating Island Workbench + Docked Visitor Inspector (`support_pane_view`)
//! - Mobile Home Hub ceramic card (`mobile_hub_support_card`) + native NavStack Queue & Chat screens.

use crate::settings::copy_clip;
use crate::state::{ClientStore, RailView, SettingsSection};
use crate::support_api::{
    build_embed_snippet, download_support_attachment, ensure_support_attachment_image_uri,
    fetch_support_sessions, pick_and_upload_support_attachment, rotate_support_hmac_secret,
    save_support_settings_form, select_support_session, send_active_support_reply,
    set_primary_support_agent, set_support_agent_membership, toggle_my_support_duty,
    toggle_support_enabled, update_support_session,
};
use crate::support_state::{SupportComposerMode, SupportQueueFilter};
use crate::{row_hover_wash, row_press_wash};
use nsh_core::element::ImageSrc;
use nsh_core::prelude::*;
use oarchat_i18n::formatters::{format_bytes, format_local_short_datetime};
use oarchat_protocol::support::{
    SupportAttachmentDto, SupportMessageDto, SupportRoutingMode, SupportSenderKind,
    SupportSessionDto, SupportSessionStatus, SupportWidgetPosition, UpdateSupportSessionRequest,
};
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    ContextMenuAction, K_VERTICAL_FEED_FADE_PT, OarChatButtonVariant as BVar,
    OarChatDialogBannerTone as BTone, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    oarchat_action_button, oarchat_badge, oarchat_button, oarchat_confirm_dialog,
    oarchat_dialog_banner, oarchat_input, oarchat_modal_sheet, oarchat_switch_visual,
    oarchat_tooltip, tide_icon, ui_col, ui_divider, ui_pressable, ui_row, vertical_feed_fade,
};
use uuid::Uuid;

fn tm(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .font_weight(FontWeight::MEDIUM)
        .text_color(c)
}

fn tsb(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c)
}

fn tc(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s).text_size(px(sz)).text_color(c)
}

fn tmono(s: impl IntoReactive<SharedString>, sz: f32, c: impl IntoReactive<AdaptiveColor>) -> Text {
    text(s)
        .text_size(px(sz))
        .font_weight(FontWeight::NORMAL)
        .text_color(c)
        .font_family(F::MONO)
}

fn center_v(v: View) -> View {
    v.items_center().justify_center()
}

fn card_box() -> View {
    view()
        .w_full()
        .rounded(px(R::LG))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .flex_col()
}

fn group_section(title: impl IntoReactive<SharedString>, content: View) -> View {
    ui_col(8.0)
        .w_full()
        .child(tsb(title, T::CAPTION, P::ink3()).line_height(px(16.0)))
        .child(content)
}

fn initial_char(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| "?".to_string())
}

fn avatar_tile(init: String, sz: f32, accent: bool, online: Option<bool>) -> View {
    let (bg, fg) = if accent {
        (P::accent_soft(), P::accent())
    } else {
        (P::subtle(), P::ink2())
    };
    let mut av = view()
        .relative()
        .flex_shrink_0()
        .w(px(sz))
        .h(px(sz))
        .rounded(px(R::MD))
        .bg(bg)
        .border_1()
        .border_color(P::line())
        .items_center()
        .justify_center()
        .child(tsb(init, (sz * 0.40).max(11.0), fg));
    if let Some(is_on) = online {
        av = av.child(
            view()
                .absolute()
                .right(px(-2.0))
                .bottom(px(-2.0))
                .w(px(9.0))
                .h(px(9.0))
                .rounded(px(R::FULL))
                .bg(if is_on { P::green_dot() } else { P::ink4() })
                .border_2()
                .border_color(P::surface()),
        );
    }
    av
}

fn pill_badge(label: String, bg: AdaptiveColor, fg: AdaptiveColor) -> View {
    view()
        .flex_shrink_0()
        .px(px(8.0))
        .py(px(2.0))
        .rounded(px(R::FULL))
        .bg(bg)
        .child(tsb(label, T::MICRO, fg).line_height(px(15.0)))
}

fn display_visitor_name(store: ClientStore, raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        store.t("supportVisitorAnonymous").to_string()
    } else {
        trimmed.to_string()
    }
}

fn mask_secret(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 10 {
        return "••••••••••••".to_string();
    }
    let head: String = chars[..7].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}••••••••••••{tail}")
}

fn role_label(store: ClientStore, role: &str) -> String {
    match role.trim().to_ascii_lowercase().as_str() {
        "owner" => store.tr("roleOwner"),
        "admin" => store.tr("roleAdmin"),
        _ => store.tr("member"),
    }
}

fn duty_toggle_chip(store: ClientStore, id: &'static str) -> If {
    when(
        move || {
            store
                .support
                .config
                .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
        },
        move || {
            let is_online = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let is_compact = move || store.viewport_flags_memo.get().is_compact_shell;
            ui_pressable(id, move || toggle_my_support_duty(store))
                .flex_row()
                .items_center()
                .justify_center()
                .gap(px(5.0))
                .min_h(move || px(if is_compact() { 44.0 } else { 28.0 }))
                .px(move || px(if is_compact() { 12.0 } else { 9.0 }))
                .rounded(px(R::FULL))
                .bg(move || {
                    if is_online() {
                        P::green_soft()
                    } else {
                        P::well()
                    }
                })
                .hover(|s| s.opacity(0.90))
                .child(
                    view()
                        .w(px(6.0))
                        .h(px(6.0))
                        .rounded(px(R::FULL))
                        .bg(move || {
                            if is_online() {
                                P::green_dot()
                            } else {
                                P::ink4()
                            }
                        }),
                )
                .child(tsb(
                    move || {
                        if is_online() {
                            store.tr("supportDutyOnline")
                        } else {
                            store.tr("supportDutyPaused")
                        }
                    },
                    T::MICRO,
                    move || {
                        if is_online() {
                            P::green_text()
                        } else {
                            P::ink3()
                        }
                    },
                ))
        },
    )
}

fn filtered_sessions(store: ClientStore) -> Vec<SupportSessionDto> {
    let filter = store.support.queue_filter.get();
    let me = store.current_user_id.get();
    store.support.sessions.with(|list| {
        list.iter()
            .filter(|s| match filter {
                SupportQueueFilter::Unassigned => {
                    s.status == SupportSessionStatus::Open && s.assignee_id.is_none()
                }
                SupportQueueFilter::Mine => {
                    s.status == SupportSessionStatus::Open && s.assignee_id == me && me.is_some()
                }
                SupportQueueFilter::Open => s.status == SupportSessionStatus::Open,
                SupportQueueFilter::Resolved => s.status == SupportSessionStatus::Resolved,
            })
            .cloned()
            .collect()
    })
}

fn agent_name_for(store: ClientStore, uid: Option<Uuid>) -> Option<String> {
    let id = uid?;
    store.support.config.with(|c| {
        c.as_ref().and_then(|cfg| {
            cfg.agents
                .iter()
                .find(|a| a.user_id == id)
                .map(|a| a.display_name.clone())
        })
    })
}

// ============================================================================
// 1. Workspace Settings -> Live Support (Desktop + Mobile Shared)
// ============================================================================

pub(crate) fn live_support_settings_section(store: ClientStore) -> View {
    let vp = store.viewport.get_untracked();
    let sup = store.support;

    // 1. Master Switch
    let enabled_sig = signal(
        sup.config
            .with_untracked(|c| c.as_ref().is_some_and(|x| x.enabled)),
    );
    effect(move || {
        let on = sup.config.with(|c| c.as_ref().is_some_and(|x| x.enabled));
        if enabled_sig.get_untracked() != on {
            enabled_sig.set(on);
        }
    });

    let master_row = ui_row(12.0)
        .w_full()
        .px(px(16.0))
        .py(px(14.0))
        .items_center()
        .justify_between()
        .child(
            ui_col(3.0)
                .flex_1()
                .min_w(px(0.0))
                .child(
                    ui_row(8.0)
                        .items_center()
                        .child(tm(
                            move || store.tr("supportMasterSwitchTitle"),
                            vp.ui_body_size(),
                            P::ink(),
                        ))
                        .child(dynamic(move || {
                            let on = enabled_sig.get();
                            pill_badge(
                                if on {
                                    store.t("supportStatusRunning").to_string()
                                } else {
                                    store.t("supportStatusOff").to_string()
                                },
                                if on { P::green_soft() } else { P::subtle() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })),
                )
                .child(
                    tc(
                        move || store.tr("supportMasterSwitchDesc"),
                        T::CAPTION,
                        P::ink3(),
                    )
                    .line_height(px(18.0)),
                ),
        )
        .child(
            ui_pressable("support-master-switch-btn", move || {
                let next = !enabled_sig.get_untracked();
                toggle_support_enabled(store, next);
            })
            .child(oarchat_switch_visual("support-master-switch", enabled_sig)),
        );

    let master_group = group_section(
        move || store.tr("supportMasterSwitchGroup"),
        card_box().child(master_row),
    );

    let body = dynamic(move || {
        let _loc = store.locale.get();
        let compact = store.viewport_flags_memo.get().is_compact_shell;
        let vp_cur = store.viewport.get_untracked();
        // Subscribe ONLY to `enabled_sig` at the outer level so incoming WS unread/session
        // updates never rebuild the 5 settings text inputs or interrupt active CJK IME.
        if !enabled_sig.get() {
            return ui_col(6.0)
                .w_full()
                .child(tsb(
                    store.t("supportDisabledNoticeTitle"),
                    T::SUBHEAD,
                    P::ink2(),
                ))
                .child(oarchat_dialog_banner(
                    "support-disabled-banner",
                    store.t("supportDisabledNoticeBody"),
                    BTone::Info,
                ));
        }

        // 2. One-Line Website Embed + Domain Allowlist + HMAC Identity Secret
        let copy_snippet_btn = oarchat_action_button(
            "support-copy-snippet-btn",
            Some(I::Copy),
            store.t("supportCopySnippetBtn"),
            BVar::Secondary,
            vp_cur,
            true,
            compact,
            false,
            move || {
                let code = build_embed_snippet(store);
                copy_clip(store, code, "supportSnippetCopiedToast");
            },
        );

        let snippet_surface = if compact {
            ui_col(10.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::line_strong())
                .child(
                    tmono(move || build_embed_snippet(store), T::CAPTION, P::ink())
                        .w_full()
                        .line_height(px(18.0)),
                )
                .child(copy_snippet_btn)
        } else {
            ui_row(10.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::code_surface())
                .border_1()
                .border_color(P::line_strong())
                .items_center()
                .justify_between()
                .child(
                    tmono(move || build_embed_snippet(store), T::CAPTION, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .line_height(px(18.0)),
                )
                .child(copy_snippet_btn)
        };

        let snippet_box = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tm(
                        store.t("supportEmbedTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(pill_badge(
                        store.t("supportEmbedBadge").to_string(),
                        P::accent_soft(),
                        P::accent(),
                    )),
            )
            .child(tc(store.t("supportEmbedDesc"), T::CAPTION, P::ink3()).line_height(px(18.0)))
            .child(snippet_surface);

        let domains_row = ui_col(6.0)
            .w_full()
            .p(px(16.0))
            .child(tm(
                store.t("supportAllowedDomainsTitle"),
                vp_cur.ui_body_size(),
                P::ink(),
            ))
            .child(
                tc(store.t("supportAllowedDomainsDesc"), T::CAPTION, P::ink3())
                    .line_height(px(18.0)),
            )
            .child(
                oarchat_input(
                    "support-allowed-domains-input",
                    sup.form_domains,
                    store.t("supportAllowedDomainsPlaceholder"),
                    vp_cur,
                    false,
                )
                .w_full(),
            );

        // HMAC-SHA256 Identity Verification Secret (Reveal, Copy, Rotate) — fine-grained reactivity
        let hmac_display = move || match sup
            .config
            .with(|c| c.as_ref().and_then(|x| x.hmac_secret.clone()))
        {
            Some(sec) if sup.hmac_secret_revealed.get() => SharedString::from(sec),
            Some(sec) => SharedString::from(mask_secret(&sec)),
            None => SharedString::from("••••••••••••"),
        };
        let hmac_actions = dynamic(move || {
            let has_secret = sup
                .config
                .with(|c| c.as_ref().and_then(|x| x.hmac_secret.as_ref()).is_some());
            let revealed_now = sup.hmac_secret_revealed.get();
            let saving = sup.saving_config.get();
            ui_row(8.0)
                .flex_wrap()
                .items_center()
                .child(oarchat_action_button(
                    "support-hmac-reveal-btn",
                    Some(if revealed_now { I::EyeOff } else { I::Eye }),
                    if revealed_now {
                        store.t("supportHmacSecretHide")
                    } else {
                        store.t("supportHmacSecretReveal")
                    },
                    BVar::Secondary,
                    vp_cur,
                    has_secret,
                    false,
                    false,
                    move || {
                        sup.hmac_secret_revealed
                            .set(!sup.hmac_secret_revealed.get_untracked());
                    },
                ))
                .child(oarchat_action_button(
                    "support-hmac-copy-btn",
                    Some(I::Copy),
                    store.t("supportHmacSecretCopy"),
                    BVar::Secondary,
                    vp_cur,
                    has_secret,
                    false,
                    false,
                    move || {
                        if let Some(sec) = sup
                            .config
                            .with_untracked(|c| c.as_ref().and_then(|x| x.hmac_secret.clone()))
                        {
                            copy_clip(store, sec, "supportHmacSecretCopiedToast");
                        }
                    },
                ))
                .child(oarchat_action_button(
                    "support-hmac-rotate-btn",
                    Some(I::KeyRound),
                    store.t("supportHmacSecretRotateBtn"),
                    BVar::Soft,
                    vp_cur,
                    !saving,
                    false,
                    false,
                    move || {
                        sup.rotate_hmac_confirm_open.set(true);
                    },
                ))
        });

        let identify_row = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .bg(P::subtle())
            .child(
                ui_col(3.0)
                    .w_full()
                    .child(tm(
                        store.t("supportHmacSecretSectionTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(
                            store.t("supportHmacSecretSectionDesc"),
                            T::CAPTION,
                            P::ink3(),
                        )
                        .line_height(px(18.0)),
                    ),
            )
            .child(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded(px(R::MD))
                    .bg(P::code_surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(tmono(hmac_display, T::CAPTION, P::ink()).line_height(px(18.0))),
            )
            .child(hmac_actions)
            .child(
                tmono(store.t("supportHmacSecretHint"), T::MICRO, P::ink3()).line_height(px(16.0)),
            );

        let embed_group = group_section(
            store.t("supportEmbedGroup"),
            card_box()
                .child(snippet_box)
                .child(ui_divider())
                .child(domains_row)
                .child(ui_divider())
                .child(identify_row),
        );

        // 3. Routing Mode & Designated Agents
        let routing_btn = |id: &'static str, mode: SupportRoutingMode, key: &'static str| {
            let active = move || sup.form_routing_mode.get() == mode;
            ui_pressable(id, move || {
                sup.form_routing_mode.set(mode);
            })
            .flex_1()
            .px(px(10.0))
            .min_h(px(if compact { 44.0 } else { 30.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .child(tsb(store.t(key), T::CAPTION, move || {
                if active() { P::ink() } else { P::ink2() }
            }))
        };

        let routing_row = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(tm(
                store.t("supportRoutingStrategyTitle"),
                vp_cur.ui_body_size(),
                P::ink(),
            ))
            .child(
                tc(store.t("supportRoutingStrategyDesc"), T::CAPTION, P::ink3())
                    .line_height(px(18.0)),
            )
            .child(
                ui_row(4.0)
                    .p(px(3.0))
                    .rounded(px(R::MD))
                    .bg(P::well())
                    .child(routing_btn(
                        "support-routing-single",
                        SupportRoutingMode::Single,
                        "supportRoutingSingle",
                    ))
                    .child(routing_btn(
                        "support-routing-rr",
                        SupportRoutingMode::RoundRobin,
                        "supportRoutingRoundRobin",
                    ))
                    .child(routing_btn(
                        "support-routing-pool",
                        SupportRoutingMode::Pool,
                        "supportRoutingPool",
                    )),
            );

        let members_list = dynamic(move || {
            let members = store.members.get();
            let cfg_opt = sup.config.get();
            let primary_id = cfg_opt.as_ref().and_then(|c| c.primary_agent_id);
            let routing_single = sup.form_routing_mode.get() == SupportRoutingMode::Single;
            let agent_ids: Vec<Uuid> = cfg_opt
                .as_ref()
                .map(|c| c.agents.iter().map(|a| a.user_id).collect())
                .unwrap_or_default();

            members
                .into_iter()
                .filter(|m| !m.deactivated && m.role != "guest")
                .fold(ui_col(0.0).w_full(), |col, m| {
                    let uid = m.id;
                    let is_agent = agent_ids.contains(&uid);
                    let is_primary = primary_id == Some(uid);
                    let row_sig = signal(is_agent);
                    let mut right = ui_row(8.0).items_center();
                    if is_agent && routing_single && !is_primary {
                        right = right.child(oarchat_button(
                            &format!("support-primary-{uid}"),
                            store.t("supportSetPrimaryBtn"),
                            BVar::Soft,
                            vp_cur,
                            move || set_primary_support_agent(store, uid),
                        ));
                    }
                    right = right.child(
                        ui_pressable(&format!("support-agent-toggle-{uid}"), move || {
                            set_support_agent_membership(store, uid, !is_agent);
                        })
                        .child(oarchat_switch_visual(
                            &format!("support-agent-sw-{uid}"),
                            row_sig,
                        )),
                    );

                    let mut title_row = ui_row(6.0).items_center().child(
                        tsb(m.display_name.clone(), T::SUBHEAD, P::ink())
                            .line_height(px(19.0))
                            .truncate(),
                    );
                    if is_agent && routing_single && is_primary {
                        title_row = title_row.child(pill_badge(
                            store.t("supportPrimaryAgentBadge").to_string(),
                            P::accent_soft(),
                            P::accent(),
                        ));
                    }

                    let row = ui_row(12.0)
                        .w_full()
                        .px(px(16.0))
                        .py(px(10.0))
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(10.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .items_center()
                                .child(avatar_tile(
                                    initial_char(&m.display_name),
                                    32.0,
                                    is_agent,
                                    Some(m.online),
                                ))
                                .child(
                                    ui_col(2.0).flex_1().min_w(px(0.0)).child(title_row).child(
                                        tc(role_label(store, &m.role), T::CAPTION, P::ink3())
                                            .line_height(px(16.0)),
                                    ),
                                ),
                        )
                        .child(right);
                    col.child(ui_divider()).child(row)
                })
        });

        let routing_group = group_section(
            store.t("supportRoutingGroup"),
            card_box().child(routing_row).child(members_list),
        );

        // 4. Pre-Chat Visitor Gate
        let prechat_row = ui_row(12.0)
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(
                        store.t("supportRequirePrechatTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(store.t("supportRequirePrechatDesc"), T::CAPTION, P::ink3())
                            .line_height(px(18.0)),
                    ),
            )
            .child(
                ui_pressable("support-prechat-toggle", move || {
                    sup.form_require_prechat
                        .set(!sup.form_require_prechat.get_untracked());
                })
                .child(oarchat_switch_visual(
                    "support-prechat-sw",
                    sup.form_require_prechat,
                )),
            );

        let field_row =
            |label_k: &'static str, id: &'static str, sig: Signal<String>, ph_k: &'static str| {
                ui_col(6.0)
                    .w_full()
                    .px(px(16.0))
                    .py(px(12.0))
                    .child(tm(store.t(label_k), T::SUBHEAD, P::ink()))
                    .child(oarchat_input(id, sig, store.t(ph_k), vp_cur, false).w_full())
            };

        let prechat_group = group_section(
            store.t("supportPrechatGroup"),
            card_box()
                .child(prechat_row)
                .child(ui_divider())
                .child(field_row(
                    "supportBrandNameLabel",
                    "support-brand-name-input",
                    sup.form_brand_name,
                    "supportBrandNamePlaceholder",
                ))
                .child(ui_divider())
                .child(field_row(
                    "supportGreetingLabel",
                    "support-greeting-input",
                    sup.form_greeting,
                    "supportGreetingPlaceholder",
                ))
                .child(ui_divider())
                .child(field_row(
                    "supportResponseHintLabel",
                    "support-response-hint-input",
                    sup.form_response_hint,
                    "supportResponseHintPlaceholder",
                )),
        );

        // 5. Appearance, Swatch Presets, Live Preview & Custom CSS
        let preset_btn = |key: &'static str, lbl_k: &'static str| {
            let active = move || sup.form_style_preset.with(|cur| cur == key);
            ui_pressable(&format!("support-preset-{key}"), move || {
                sup.form_style_preset.set(key.to_string());
                sup.form_custom_css
                    .set(crate::support_state::SupportClientState::preset_css(key).to_string());
            })
            .flex_1()
            .min_h(px(if compact { 44.0 } else { 38.0 }))
            .px(px(10.0))
            .rounded(px(R::MD))
            .flex_row()
            .gap(px(7.0))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::selection_card_bg()
                } else {
                    P::subtle()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .child(
                view()
                    .w(px(10.0))
                    .h(px(10.0))
                    .rounded(px(R::FULL))
                    .bg(P::support_preset_swatch(key))
                    .border_1()
                    .border_color(P::line()),
            )
            .child(tsb(store.t(lbl_k), T::CAPTION, move || {
                if active() { P::accent() } else { P::ink2() }
            }))
        };

        let pos_btn = |id: &'static str, pos: SupportWidgetPosition, lbl_k: &'static str| {
            let active = move || sup.form_position.get() == pos;
            ui_pressable(id, move || {
                sup.form_position.set(pos);
            })
            .px(px(10.0))
            .min_h(px(if compact { 44.0 } else { 30.0 }))
            .rounded(px(R::SM))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if active() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .child(tsb(store.t(lbl_k), T::CAPTION, move || {
                if active() { P::ink() } else { P::ink2() }
            }))
        };

        // 2x2 grid on compact mobile (320-375pt), single 4-column row on desktop
        let presets_grid = if compact {
            ui_col(8.0)
                .w_full()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(preset_btn("oarchat", "supportPresetOarchat"))
                        .child(preset_btn("minimal-dark", "supportPresetMinimal")),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .child(preset_btn("warm-editorial", "supportPresetEditorial"))
                        .child(preset_btn("brand-emerald", "supportPresetBrand")),
                )
        } else {
            ui_row(8.0)
                .w_full()
                .child(preset_btn("oarchat", "supportPresetOarchat"))
                .child(preset_btn("minimal-dark", "supportPresetMinimal"))
                .child(preset_btn("warm-editorial", "supportPresetEditorial"))
                .child(preset_btn("brand-emerald", "supportPresetBrand"))
        };

        let appearance_top = ui_col(10.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(12.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(160.0))
                            .child(tm(
                                store.t("supportPresetTitle"),
                                vp_cur.ui_body_size(),
                                P::ink(),
                            ))
                            .child(
                                tc(store.t("supportPresetDesc"), T::CAPTION, P::ink3())
                                    .line_height(px(18.0)),
                            ),
                    )
                    .child(
                        ui_row(4.0)
                            .p(px(3.0))
                            .rounded(px(R::MD))
                            .bg(P::well())
                            .child(pos_btn(
                                "support-pos-right",
                                SupportWidgetPosition::Right,
                                "supportPosRight",
                            ))
                            .child(pos_btn(
                                "support-pos-left",
                                SupportWidgetPosition::Left,
                                "supportPosLeft",
                            )),
                    ),
            )
            .child(presets_grid);

        // Live Interactive Widget Preview (Pre-chat Form <-> Chat View)
        let live_preview_card = dynamic(move || {
            let tab_min_h = if compact || vp_cur.is_touch {
                44.0
            } else {
                28.0
            };
            let preview_tab_btn = |id: &'static str, is_chat: bool, lbl_k: &'static str| {
                let active = move || sup.preview_tab_chat.get() == is_chat;
                ui_pressable(id, move || sup.preview_tab_chat.set(is_chat))
                    .px(px(10.0))
                    .min_h(px(tab_min_h))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .bg(move || {
                        if active() {
                            P::surface()
                        } else {
                            P::transparent()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if active() {
                            P::line()
                        } else {
                            P::transparent()
                        }
                    })
                    .child(tsb(store.t(lbl_k), T::MICRO, move || {
                        if active() { P::ink() } else { P::ink2() }
                    }))
            };
            let preset = sup.form_style_preset.get();
            let brand = {
                let s = sup.form_brand_name.get();
                if s.trim().is_empty() {
                    store.t("supportBrandNamePlaceholder").to_string()
                } else {
                    s
                }
            };
            let greeting = {
                let s = sup.form_greeting.get();
                if s.trim().is_empty() {
                    store.t("supportGreetingPlaceholder").to_string()
                } else {
                    s
                }
            };
            let hint = {
                let s = sup.form_response_hint.get();
                if s.trim().is_empty() {
                    store.t("supportResponseHintPlaceholder").to_string()
                } else {
                    s
                }
            };
            let show_chat = sup.preview_tab_chat.get() || !sup.form_require_prechat.get();
            let custom_css_now = sup.form_custom_css.get();
            let (
                primary,
                on_primary,
                hdr_bg,
                hdr_fg,
                stream_bg,
                surface_bg,
                text_color,
                muted_color,
                radius,
                bubble_radius,
            ) = P::support_preview_resolved(&preset, &custom_css_now);

            let widget_hdr = ui_row(8.0)
                .w_full()
                .px(px(12.0))
                .py(px(10.0))
                .bg(hdr_bg)
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tsb(brand, T::CAPTION, hdr_fg).truncate())
                        .child(
                            ui_row(5.0)
                                .items_center()
                                .child(
                                    view()
                                        .w(px(6.0))
                                        .h(px(6.0))
                                        .rounded(px(R::FULL))
                                        .bg(P::green_dot()),
                                )
                                .child(tc(hint, T::MICRO, hdr_fg).opacity(0.82).truncate()),
                        ),
                )
                .child(tide_icon(I::Close, 13.0, hdr_fg));

            let widget_body = if show_chat {
                ui_col(8.0)
                    .w_full()
                    .p(px(12.0))
                    .bg(stream_bg)
                    .child(
                        view().w_full().flex_row().justify_end().child(
                            view()
                                .max_w(px(230.0))
                                .px(px(10.0))
                                .py(px(7.0))
                                .rounded(px(bubble_radius))
                                .bg(primary)
                                .child(
                                    tc(
                                        store.t("supportPreviewSampleVisitorMsg"),
                                        T::MICRO,
                                        on_primary,
                                    )
                                    .line_height(px(16.0)),
                                ),
                        ),
                    )
                    .child(
                        view()
                            .max_w(px(240.0))
                            .px(px(10.0))
                            .py(px(7.0))
                            .rounded(px(bubble_radius))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line())
                            .child(
                                tc(
                                    store.t("supportPreviewSampleAgentMsg"),
                                    T::MICRO,
                                    text_color,
                                )
                                .line_height(px(16.0)),
                            ),
                    )
            } else {
                ui_col(7.0)
                    .w_full()
                    .p(px(12.0))
                    .bg(stream_bg)
                    .child(
                        view()
                            .w_full()
                            .p(px(9.0))
                            .rounded(px(8.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line())
                            .child(tc(greeting, T::MICRO, text_color).line_height(px(16.0))),
                    )
                    .child(
                        view()
                            .w_full()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line_strong())
                            .child(tc(store.t("supportPreviewFormName"), T::MICRO, muted_color)),
                    )
                    .child(
                        view()
                            .w_full()
                            .px(px(9.0))
                            .py(px(6.0))
                            .rounded(px(7.0))
                            .bg(surface_bg)
                            .border_1()
                            .border_color(P::line_strong())
                            .child(tc(
                                store.t("supportPreviewFormEmail"),
                                T::MICRO,
                                muted_color,
                            )),
                    )
                    .child(center_v(
                        view()
                            .w_full()
                            .h(px(30.0))
                            .rounded(px(8.0))
                            .bg(primary)
                            .child(tsb(store.t("supportPreviewStartCta"), T::MICRO, on_primary)),
                    ))
            };

            let mini_widget = ui_col(0.0)
                .w(px(if compact { 268.0 } else { 304.0 }))
                .rounded(px(radius))
                .bg(surface_bg)
                .border_1()
                .border_color(P::line_strong())
                .overflow_hidden()
                .child(widget_hdr)
                .child(widget_body);

            let preview_tabs = ui_row(3.0)
                .p(px(2.0))
                .rounded(px(R::MD))
                .bg(P::well())
                .child(preview_tab_btn(
                    "support-preview-tab-prechat",
                    false,
                    "supportPreviewTabPrechat",
                ))
                .child(preview_tab_btn(
                    "support-preview-tab-chat",
                    true,
                    "supportPreviewTabChat",
                ));
            let preview_hdr = if compact {
                ui_col(8.0)
                    .w_full()
                    .items_start()
                    .child(tm(store.t("supportPreviewTitle"), T::SUBHEAD, P::ink()))
                    .child(preview_tabs)
            } else {
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        tm(store.t("supportPreviewTitle"), T::SUBHEAD, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                    )
                    .child(preview_tabs.flex_shrink_0())
            };

            ui_col(10.0)
                .w_full()
                .p(px(16.0))
                .bg(P::subtle())
                .child(preview_hdr)
                .child(view().w_full().items_center().child(mini_widget))
        });

        let custom_launcher_row = ui_row(12.0)
            .w_full()
            .px(px(16.0))
            .py(px(12.0))
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(tm(
                        store.t("supportCustomLauncherTitle"),
                        vp_cur.ui_body_size(),
                        P::ink(),
                    ))
                    .child(
                        tc(store.t("supportCustomLauncherDesc"), T::CAPTION, P::ink3())
                            .line_height(px(18.0)),
                    ),
            )
            .child(
                ui_pressable("support-custom-launcher-toggle", move || {
                    sup.form_custom_launcher
                        .set(!sup.form_custom_launcher.get_untracked());
                })
                .child(oarchat_switch_visual(
                    "support-custom-launcher-sw",
                    sup.form_custom_launcher,
                )),
            );

        let css_row = ui_col(8.0)
            .w_full()
            .p(px(16.0))
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(tm(store.t("supportCustomCssLabel"), T::SUBHEAD, P::ink()))
                    .child(oarchat_action_button(
                        "support-css-reset-btn",
                        Some(I::RotateCcw),
                        store.t("supportCssResetBtn"),
                        BVar::Ghost,
                        vp_cur,
                        true,
                        false,
                        false,
                        move || {
                            let preset = sup.form_style_preset.get_untracked();
                            sup.form_custom_css.set(
                                crate::support_state::SupportClientState::preset_css(&preset)
                                    .to_string(),
                            );
                            store.toast_info("supportCssResetToast");
                        },
                    )),
            )
            .child(
                oarchat_input(
                    "support-custom-css-input",
                    sup.form_custom_css,
                    store.t("supportCustomCssPlaceholder"),
                    vp_cur,
                    false,
                )
                .w_full()
                .multiline(true)
                .min_h(px(110.0))
                .font_family(F::MONO),
            );

        let appearance_group = group_section(
            store.t("supportAppearanceGroup"),
            card_box()
                .child(appearance_top)
                .child(ui_divider())
                .child(live_preview_card)
                .child(ui_divider())
                .child(custom_launcher_row)
                .child(ui_divider())
                .child(css_row),
        );

        // Single Primary CTA for the entire settings section (+ Unsaved changes indicator)
        let unsaved_badge = when(
            move || sup.has_unsaved_form_edits(),
            move || {
                pill_badge(
                    store.t("supportUnsavedChangesBadge").to_string(),
                    P::amber_soft(),
                    P::amber_text(),
                )
            },
        );
        let save_btn = dynamic(move || {
            let saving = sup.saving_config.get();
            oarchat_action_button(
                "support-save-config-btn",
                Some(I::Check),
                store.t("supportSaveConfigBtn"),
                BVar::Primary,
                vp_cur,
                !saving,
                compact,
                false,
                move || save_support_settings_form(store),
            )
        });
        let save_bar = if compact {
            ui_col(8.0)
                .w_full()
                .items_end()
                .child(unsaved_badge)
                .child(save_btn)
        } else {
            ui_row(10.0)
                .w_full()
                .items_center()
                .justify_end()
                .child(unsaved_badge)
                .child(save_btn)
        };

        ui_col(20.0)
            .w_full()
            .child(embed_group)
            .child(routing_group)
            .child(prechat_group)
            .child(appearance_group)
            .child(save_bar)
    });

    ui_col(20.0).w_full().child(master_group).child(body)
}

/// Full-viewport centered confirmation overlays owned by Workspace Settings -> Live Support
/// (mounted at the Settings root so backdrop & centering cover the entire window cleanly).
pub(crate) fn support_settings_overlays(store: ClientStore) -> If {
    let sup = store.support;
    when(
        move || sup.rotate_hmac_confirm_open.get(),
        move || {
            let vp_cur = store.viewport.get_untracked();
            oarchat_confirm_dialog(
                "support-rotate-hmac-dialog",
                store.t("supportHmacSecretRotateTitle"),
                store.t("supportHmacSecretRotateBody"),
                store.t("cancel"),
                store.t("supportHmacSecretRotateConfirm"),
                true,
                vp_cur,
                move || sup.rotate_hmac_confirm_open.set(false),
                move || {
                    sup.rotate_hmac_confirm_open.set(false);
                    rotate_support_hmac_secret(store);
                },
            )
        },
    )
}

// ============================================================================
// 2. Mobile Home Hub Ceramic Entry Card (untouched 4-Tab Liquid Glass dock)
// ============================================================================

pub fn mobile_hub_support_card(store: ClientStore) -> If {
    when(
        move || store.support.is_entry_visible(),
        move || {
            let duty_on = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let unread = move || store.support.total_unread();
            let unassigned = move || store.support.unassigned_count();

            let icon_box = center_v(
                view()
                    .flex_shrink_0()
                    .w(px(36.0))
                    .h(px(36.0))
                    .rounded(px(R::MD))
                    .bg(P::accent_soft()),
            )
            .child(tide_icon(I::Headset, 18.0, P::accent()));

            let title_row = ui_row(6.0)
                .items_center()
                .child(tsb(
                    move || store.tr("railLiveSupport"),
                    T::BODY_MOBILE,
                    P::ink(),
                ))
                .child(when(
                    move || {
                        store
                            .support
                            .config
                            .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
                    },
                    move || {
                        dynamic(move || {
                            let on = duty_on();
                            pill_badge(
                                if on {
                                    store.t("supportDutyOnline").to_string()
                                } else {
                                    store.t("supportDutyPaused").to_string()
                                },
                                if on { P::green_soft() } else { P::well() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })
                    },
                ));

            let sub = tc(
                move || {
                    let u = unassigned();
                    if u > 0 {
                        store.tr_args("supportHubCardUnassigned", &[("count", &u.to_string())])
                    } else {
                        store.tr("supportHubCardSub")
                    }
                },
                T::CAPTION,
                P::ink3(),
            )
            .truncate();

            let trailing = ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(when(
                    move || unread() > 0,
                    move || oarchat_badge(move || unread().to_string(), true),
                ))
                .child(tide_icon(I::ChevronRight, 15.0, P::ink3()));

            ui_pressable("mobile-home-live-support-card", move || {
                store.support.mobile_chat_open.set(false);
                store.rail_view.set(RailView::Support);
                fetch_support_sessions(store);
            })
            .w_full()
            .min_h(px(62.0))
            .px(px(14.0))
            .py(px(12.0))
            .rounded(px(R::LG))
            .bg(P::surface())
            .border_1()
            .border_color(P::accent_border())
            .shadow_2xs()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .hover(|s| s.bg(row_hover_wash()))
            .active(|s| s.bg(row_press_wash()))
            .child(
                ui_row(11.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(icon_box)
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(title_row)
                            .child(sub),
                    ),
            )
            .child(trailing)
        },
    )
}

/// Compact grouped-row variant of the Live Support entry for Mobile Hub's
/// `Workspace Apps` ceramic card below Channels (`min_h >= 54pt`, `ChevronRight`).
pub(crate) fn mobile_hub_support_group_row(store: ClientStore) -> If {
    when(
        move || store.support.is_entry_visible(),
        move || {
            let duty_on = move || {
                store
                    .support
                    .config
                    .with(|c| c.as_ref().is_some_and(|x| x.my_duty_online))
            };
            let unread = move || store.support.total_unread();
            let unassigned = move || store.support.unassigned_count();

            let icon_box = center_v(
                view()
                    .flex_shrink_0()
                    .w(px(32.0))
                    .h(px(32.0))
                    .rounded(px(R::SM))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border()),
            )
            .child(tide_icon(I::Headset, 16.0, P::accent()));

            let title_row = ui_row(6.0)
                .items_center()
                .child(tsb(
                    move || store.tr("railLiveSupport"),
                    T::SUBHEAD,
                    P::ink(),
                ))
                .child(when(
                    move || {
                        store
                            .support
                            .config
                            .with(|c| c.as_ref().is_some_and(|x| x.is_agent))
                    },
                    move || {
                        dynamic(move || {
                            let on = duty_on();
                            pill_badge(
                                if on {
                                    store.t("supportDutyOnline").to_string()
                                } else {
                                    store.t("supportDutyPaused").to_string()
                                },
                                if on { P::green_soft() } else { P::well() },
                                if on { P::green_text() } else { P::ink3() },
                            )
                        })
                    },
                ));

            let sub = tc(
                move || {
                    let u = unassigned();
                    if u > 0 {
                        store.tr_args("supportHubCardUnassigned", &[("count", &u.to_string())])
                    } else {
                        store.tr("supportHubCardSub")
                    }
                },
                T::CAPTION,
                P::ink3(),
            )
            .truncate();

            let trailing = ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(when(
                    move || unread() > 0,
                    move || oarchat_badge(move || unread().to_string(), true),
                ))
                .child(tide_icon(I::ChevronRight, 15.0, P::ink4()));

            let divider = view()
                .w_full()
                .pl(px(56.0))
                .child(view().w_full().h(px(1.0)).bg(P::line()));

            let row = ui_pressable("mobile-home-live-support-card", move || {
                store.support.mobile_chat_open.set(false);
                store.rail_view.set(RailView::Support);
                fetch_support_sessions(store);
            })
            .w_full()
            .min_h(px(54.0))
            .px(px(14.0))
            .py(px(10.0))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .hover(|s| s.bg(row_hover_wash()))
            .active(|s| s.bg(row_press_wash()))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(icon_box)
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(title_row)
                            .child(sub),
                    ),
            )
            .child(trailing);

            view().w_full().flex_col().child(divider).child(row)
        },
    )
}

// ============================================================================
// 3. Shared Support Queue + Conversation + Visitor Inspector Workbench
// ============================================================================

fn queue_filter_bar(store: ClientStore) -> View {
    let sup = store.support;
    let is_compact = move || store.viewport_flags_memo.get().is_compact_shell;
    let tab_btn = |id: &'static str, f: SupportQueueFilter, key: &'static str| {
        let active = move || sup.queue_filter.get() == f;
        let label = move || {
            let base = store.t(key);
            let me = store.current_user_id.get();
            let count = sup.sessions.with(|list| match f {
                SupportQueueFilter::Unassigned => list
                    .iter()
                    .filter(|s| s.status == SupportSessionStatus::Open && s.assignee_id.is_none())
                    .count(),
                SupportQueueFilter::Mine => list
                    .iter()
                    .filter(|s| {
                        s.status == SupportSessionStatus::Open
                            && me.is_some()
                            && s.assignee_id == me
                    })
                    .count(),
                SupportQueueFilter::Open => list
                    .iter()
                    .filter(|s| s.status == SupportSessionStatus::Open)
                    .count(),
                SupportQueueFilter::Resolved => 0,
            });
            if count > 0 {
                SharedString::from(format!("{base} {count}"))
            } else {
                SharedString::from(base)
            }
        };
        ui_pressable(id, move || sup.queue_filter.set(f))
            .flex_1()
            .min_h(move || px(if is_compact() { 44.0 } else { 30.0 }))
            .px(px(6.0))
            .rounded(px(R::XS))
            .items_center()
            .justify_center()
            .bg(move || {
                if active() {
                    P::surface()
                } else {
                    P::transparent()
                }
            })
            .child(tsb(label, T::MICRO, move || {
                if active() { P::ink() } else { P::ink2() }
            }))
    };

    ui_row(3.0)
        .w_full()
        .p(px(3.0))
        .rounded(px(R::SM))
        .bg(P::well())
        .child(tab_btn(
            "support-filter-unassigned",
            SupportQueueFilter::Unassigned,
            "supportFilterUnassigned",
        ))
        .child(tab_btn(
            "support-filter-mine",
            SupportQueueFilter::Mine,
            "supportFilterMine",
        ))
        .child(tab_btn(
            "support-filter-open",
            SupportQueueFilter::Open,
            "supportFilterOpen",
        ))
        .child(tab_btn(
            "support-filter-resolved",
            SupportQueueFilter::Resolved,
            "supportFilterResolved",
        ))
}

fn queue_list_view(store: ClientStore, mobile_push: bool) -> Scroll {
    let sup = store.support;
    let body = dynamic(move || {
        let _loc = store.locale.get();
        let err_msg = sup.sessions_error.get();
        let items = filtered_sessions(store);
        let active_id = sup.active_session_id.get();

        if items.is_empty() {
            let mut empty = ui_col(8.0).w_full();
            if let Some(err) = err_msg {
                empty = empty.child(oarchat_dialog_banner(
                    "support-sessions-error-banner",
                    err,
                    BTone::Error,
                ));
            }
            return empty.child(
                ui_col(8.0)
                    .w_full()
                    .py(px(64.0))
                    .items_center()
                    .child(tide_icon(I::Headset, 28.0, P::ink4()))
                    .child(tc(store.t("supportQueueEmpty"), T::CAPTION, P::ink3())),
            );
        }

        let mut root_col = ui_col(4.0).w_full();
        if let Some(err) = err_msg {
            root_col = root_col.child(oarchat_dialog_banner(
                "support-sessions-error-banner",
                err,
                BTone::Error,
            ));
        }

        items.into_iter().fold(root_col, |col, s| {
            let sid = s.id;
            let is_active = active_id == Some(sid);
            let vname = display_visitor_name(store, &s.visitor_name);
            let assignee_name = agent_name_for(store, s.assignee_id);
            let time_str = format_local_short_datetime(store.locale.get(), s.last_message_at);

            let top_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    tsb(vname.clone(), T::SUBHEAD, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                )
                .child(tc(time_str, T::MICRO, P::ink3()).tabular_nums());

            let preview = tc(s.last_message_preview.clone(), T::CAPTION, P::ink2())
                .w_full()
                .truncate();

            let mut meta_right = ui_row(5.0).items_center();
            if let Some(aname) = assignee_name {
                meta_right = meta_right.child(pill_badge(aname, P::subtle(), P::ink2()));
            } else {
                meta_right = meta_right.child(pill_badge(
                    store.t("supportFilterUnassigned").to_string(),
                    P::amber_soft(),
                    P::amber_text(),
                ));
            }
            if s.unread_count > 0 {
                meta_right = meta_right.child(oarchat_badge(s.unread_count.to_string(), true));
            }

            let meta_row = ui_row(6.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    view()
                        .min_w(px(0.0))
                        .flex_shrink(1.0)
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded(px(R::XS))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .child(tmono(s.current_page.clone(), 10.5, P::ink3()).truncate()),
                )
                .child(meta_right.flex_shrink_0());

            let row_btn = ui_pressable(&format!("support-session-{sid}"), move || {
                select_support_session(store, sid, mobile_push);
            })
            .w_full()
            .p(px(10.0))
            .rounded(px(R::MD))
            .bg(if is_active {
                P::selection_card_bg()
            } else if mobile_push {
                P::surface()
            } else {
                P::transparent()
            })
            .border_1()
            .border_color(if is_active {
                P::selection_border()
            } else if mobile_push {
                P::line()
            } else {
                P::transparent()
            })
            .hover(|st| st.bg(row_hover_wash()))
            .active(|st| st.bg(row_press_wash()))
            .flex_row()
            .items_start()
            .gap(px(9.0))
            .child(avatar_tile(
                initial_char(&vname),
                34.0,
                s.verified,
                Some(s.visitor_online),
            ))
            .child(
                ui_col(4.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(top_row)
                    .child(preview)
                    .child(meta_row),
            );
            col.child(row_btn)
        })
    });

    scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(false)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(body)
}

fn split_line_mention_segments(line: &str) -> Vec<(&str, bool)> {
    let mut out = Vec::new();
    let bytes = line.as_bytes();
    let mut i = 0usize;
    let mut seg_start = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'@' {
            let at_boundary = i == 0 || bytes[i - 1].is_ascii_whitespace();
            if at_boundary {
                let mut j = i + 1;
                while j < line.len() {
                    let ch = line[j..].chars().next().unwrap_or(' ');
                    if ch.is_whitespace() || matches!(ch, ',' | ';' | ':' | '，' | '。' | '；') {
                        break;
                    }
                    j += ch.len_utf8();
                }
                if j > i + 1 {
                    if i > seg_start {
                        out.push((&line[seg_start..i], false));
                    }
                    out.push((&line[i..j], true));
                    i = j;
                    seg_start = j;
                    continue;
                }
            }
        }
        let ch = line[i..].chars().next().unwrap_or(' ');
        i += ch.len_utf8();
    }
    if seg_start < line.len() {
        out.push((&line[seg_start..], false));
    }
    out
}

/// Renders an internal note preserving all line breaks & spacing while highlighting `@mentions`.
fn internal_note_body_view(body: &str, body_sz: f32, body_lh: f32) -> View {
    if !body.contains('@') {
        return view()
            .w_full()
            .child(tc(body.to_string(), body_sz, P::ink()).line_height(px(body_lh)));
    }
    body.split('\n').fold(ui_col(2.0).w_full(), |col, line| {
        if line.is_empty() {
            return col.child(view().h(px(body_lh * 0.55)));
        }
        if !line.contains('@') {
            return col.child(tc(line.to_string(), body_sz, P::ink()).line_height(px(body_lh)));
        }
        let row = split_line_mention_segments(line).into_iter().fold(
            ui_row(0.0).w_full().flex_wrap().items_center(),
            |r, (seg, is_mention)| {
                if is_mention {
                    r.child(
                        view()
                            .px(px(5.0))
                            .py(px(1.0))
                            .mx(px(1.0))
                            .rounded(px(R::XS))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::amber_border())
                            .child(tsb(seg.to_string(), body_sz - 1.0, P::amber_text())),
                    )
                } else {
                    r.child(tc(seg.to_string(), body_sz, P::ink()).line_height(px(body_lh)))
                }
            },
        );
        col.child(row)
    })
}

fn message_attachments_view(store: ClientStore, atts: &[SupportAttachmentDto]) -> View {
    if atts.is_empty() {
        return view();
    }
    let sup = store.support;
    atts.iter()
        .fold(ui_col(6.0).w_full().pt(px(4.0)), |col, a| {
            let att_dl = a.clone();
            let aid = a.id;
            let sz_txt = format_bytes(a.size_bytes.max(0) as u64);
            if a.is_image {
                ensure_support_attachment_image_uri(store, a.clone());
                let preview_slot =
                    dynamic(move || {
                        let uri = sup
                            .attachment_image_uris
                            .with(|m| m.get(&aid).cloned())
                            .unwrap_or_else(|| SharedString::from(""));
                        if uri.is_empty() {
                            center_v(view().w(px(220.0)).h(px(148.0)).bg(P::subtle()))
                                .child(tide_icon(I::Image, 22.0, P::ink3()))
                        } else {
                            view().child(
                                image(ImageSrc::from(uri))
                                    .w(px(220.0))
                                    .h(px(148.0))
                                    .object_fit(ResizeMode::Cover),
                            )
                        }
                    });
                col.child(
                    ui_pressable(&format!("support-att-img-{aid}"), move || {
                        download_support_attachment(store, att_dl.clone());
                    })
                    .rounded(px(R::MD))
                    .overflow_hidden()
                    .border_1()
                    .border_color(P::line())
                    .bg(P::subtle())
                    .max_w(px(260.0))
                    .child(preview_slot),
                )
            } else {
                col.child(
                    ui_pressable(&format!("support-att-file-{aid}"), move || {
                        download_support_attachment(store, att_dl.clone());
                    })
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|st| st.bg(row_hover_wash()))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .max_w(px(320.0))
                    .child(tide_icon(I::FileText, 15.0, P::accent()))
                    .child(
                        ui_col(1.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(tm(a.file_name.clone(), T::CAPTION, P::ink()).truncate())
                            .child(tc(sz_txt, T::MICRO, P::ink3())),
                    )
                    .child(tide_icon(I::Download, 13.0, P::ink3())),
                )
            }
        })
}

fn message_item_view(store: ClientStore, msg: &SupportMessageDto) -> View {
    let time_str = format_local_short_datetime(store.locale.get(), msg.created_at);
    let body_sz = if store.viewport_flags_memo.get().is_compact_shell {
        T::CHAT_BODY_MOBILE
    } else {
        T::CHAT_BODY_DESKTOP
    };
    let body_lh = if store.viewport_flags_memo.get().is_compact_shell {
        24.0
    } else {
        23.0
    };
    let author_label = if msg.author_name.trim().is_empty() {
        store.t("supportVisitorAnonymous").to_string()
    } else {
        msg.author_name.clone()
    };

    if msg.is_internal || msg.sender_kind == SupportSenderKind::Internal {
        let mut content = ui_col(4.0).flex_1().min_w(px(0.0)).child(
            ui_row(6.0)
                .items_center()
                .child(tsb(author_label.clone(), T::SUBHEAD, P::ink()))
                .child(pill_badge(
                    store.t("supportInternalNoteBadge").to_string(),
                    P::surface(),
                    P::amber_text(),
                ))
                .child(tc(time_str, T::MICRO, P::ink3()).tabular_nums()),
        );
        if !msg.body.is_empty() {
            content = content.child(internal_note_body_view(&msg.body, body_sz, body_lh));
        }
        if !msg.attachments.is_empty() {
            content = content.child(message_attachments_view(store, &msg.attachments));
        }
        return ui_row(10.0)
            .w_full()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::amber_soft())
            .border_1()
            .border_color(P::amber_border())
            .items_start()
            .child(avatar_tile(initial_char(&author_label), 30.0, false, None))
            .child(content);
    }

    let is_agent = msg.sender_kind == SupportSenderKind::Agent;
    let role_badge = if is_agent {
        store.t("supportAgentRole")
    } else {
        store.t("supportVisitorRole")
    };

    let mut content = ui_col(3.0).flex_1().min_w(px(0.0)).child(
        ui_row(6.0)
            .items_center()
            .child(tsb(author_label.clone(), T::SUBHEAD, P::ink()))
            .child(pill_badge(role_badge.to_string(), P::subtle(), P::ink2()))
            .child(tc(time_str, T::MICRO, P::ink3()).tabular_nums()),
    );
    if !msg.body.is_empty() {
        content = content.child(tc(msg.body.clone(), body_sz, P::ink()).line_height(px(body_lh)));
    }
    if !msg.attachments.is_empty() {
        content = content.child(message_attachments_view(store, &msg.attachments));
    }

    ui_row(10.0)
        .w_full()
        .px(px(6.0))
        .py(px(4.0))
        .rounded(px(R::MD))
        .items_start()
        .child(avatar_tile(
            initial_char(&author_label),
            32.0,
            is_agent,
            None,
        ))
        .child(content)
}

fn trailing_mention_query(draft: &str) -> Option<String> {
    let idx = draft.rfind('@')?;
    if idx > 0 {
        let prev = draft[..idx].chars().next_back()?;
        if !prev.is_whitespace() {
            return None;
        }
    }
    let after = &draft[idx + 1..];
    if after.chars().any(char::is_whitespace) || after.len() > 32 {
        return None;
    }
    Some(after.to_string())
}

fn composer_view(store: ClientStore, sid: Uuid) -> View {
    let sup = store.support;
    let vp_init = store.viewport.get_untracked();
    let input_ref = element_ref();
    let composing = signal(false);
    let can_public = move || sup.can_reply_publicly();
    let is_internal =
        move || !can_public() || sup.composer_mode.get() == SupportComposerMode::Internal;
    let is_touch_or_compact = move || {
        let vf = store.viewport_flags_memo.get();
        vf.is_compact_shell || vf.is_touch
    };

    effect(move || {
        let draft = sup.composer_draft.get();
        if draft.starts_with('/') && draft.len() <= 16 && !draft.contains('\n') {
            if !sup.canned_open.get_untracked() {
                sup.canned_open.set(true);
            }
            if sup.mention_picker_open.get_untracked() {
                sup.mention_picker_open.set(false);
            }
            return;
        }
        if draft.is_empty() && sup.canned_open.get_untracked() {
            sup.canned_open.set(false);
        }
        if sup.can_reply_publicly() && sup.composer_mode.get() == SupportComposerMode::Internal {
            if let Some(q) = trailing_mention_query(&draft) {
                sup.mention_query.set(q);
                if !sup.mention_picker_open.get_untracked() {
                    sup.mention_picker_open.set(true);
                }
            } else if sup.mention_picker_open.get_untracked() {
                sup.mention_picker_open.set(false);
            }
        } else if sup.mention_picker_open.get_untracked() {
            sup.mention_picker_open.set(false);
        }
    });

    let send_now = move || {
        input_ref.commit_composition();
        composing.set(false);
        send_active_support_reply(store);
    };

    let mode_tab = |id: &'static str, mode: SupportComposerMode, icon: I, key: &'static str| {
        let active = move || {
            if mode == SupportComposerMode::Internal {
                is_internal()
            } else {
                !is_internal()
            }
        };
        let is_int = mode == SupportComposerMode::Internal;
        ui_pressable(id, move || {
            if mode == SupportComposerMode::Public && !can_public() {
                return;
            }
            sup.composer_mode.set(mode);
        })
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .min_h(move || px(if is_touch_or_compact() { 44.0 } else { 28.0 }))
        .px(px(9.0))
        .rounded(px(R::XS))
        .opacity(move || {
            if mode == SupportComposerMode::Public && !can_public() {
                0.42_f32
            } else {
                1.0_f32
            }
        })
        .bg(move || {
            if !active() {
                P::transparent()
            } else if is_int {
                P::amber_soft()
            } else {
                P::accent_soft()
            }
        })
        .child(tide_icon(icon, 13.0, move || {
            if !active() {
                P::ink3()
            } else if is_int {
                P::amber_text()
            } else {
                P::accent()
            }
        }))
        .child(tsb(
            move || store.tr(key),
            T::MICRO,
            move || {
                if !active() {
                    P::ink3()
                } else if is_int {
                    P::amber_text()
                } else {
                    P::accent()
                }
            },
        ))
    };

    let mention_popover = when(
        move || sup.mention_picker_open.get() && can_public(),
        move || {
            let query = sup.mention_query.get().to_lowercase();
            let me = store.current_user_id.get();
            let matches: Vec<_> = store
                .members
                .get()
                .into_iter()
                .filter(|m| Some(m.id) != me && !m.deactivated && m.role != "guest")
                .filter(|m| {
                    query.is_empty()
                        || m.display_name.to_lowercase().contains(&query)
                        || role_label(store, &m.role).to_lowercase().contains(&query)
                })
                .take(6)
                .collect();

            let mut box_col = ui_col(2.0)
                .w_full()
                .mb(px(6.0))
                .p(px(6.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::amber_border())
                .child(
                    tsb(
                        store.t("supportMentionPickerTitle"),
                        T::MICRO,
                        P::amber_text(),
                    )
                    .px(px(8.0))
                    .py(px(4.0)),
                );
            if matches.is_empty() {
                box_col = box_col.child(
                    tc(store.t("supportMentionNoMatches"), T::CAPTION, P::ink3())
                        .px(px(8.0))
                        .py(px(6.0)),
                );
            } else {
                for m in matches {
                    let mid = m.id;
                    let mname = m.display_name.clone();
                    let mrole = role_label(store, &m.role);
                    let m_online = m.online;
                    let focus_back = input_ref;
                    box_col = box_col.child(
                        ui_pressable(&format!("support-mention-pick-{mid}"), move || {
                            let cur = sup.composer_draft.get_untracked();
                            let next = if let Some(pos) = cur.rfind('@') {
                                format!("{}@{} ", &cur[..pos], mname)
                            } else {
                                format!("{cur}@{mname} ")
                            };
                            batch(|| {
                                sup.composer_mode.set(SupportComposerMode::Internal);
                                sup.composer_draft.set(next);
                                sup.pending_mention_ids.update(|ids| {
                                    if !ids.contains(&mid) {
                                        ids.push(mid);
                                    }
                                });
                                sup.mention_picker_open.set(false);
                            });
                            focus_back.focus();
                        })
                        .w_full()
                        .min_h(move || px(if is_touch_or_compact() { 44.0 } else { 34.0 }))
                        .px(px(8.0))
                        .py(px(7.0))
                        .rounded(px(R::SM))
                        .hover(|s| s.bg(P::subtle()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(8.0)
                                .items_center()
                                .child(avatar_tile(
                                    initial_char(&m.display_name),
                                    24.0,
                                    false,
                                    Some(m_online),
                                ))
                                .child(tm(m.display_name, T::CAPTION, P::ink())),
                        )
                        .child(tc(mrole, T::MICRO, P::ink3())),
                    );
                }
            }
            box_col
        },
    );

    let canned_popover = when(
        move || sup.canned_open.get(),
        move || {
            let item = |id: &'static str,
                        cmd: &'static str,
                        title_k: &'static str,
                        body_k: &'static str| {
                ui_pressable(id, move || {
                    batch(|| {
                        sup.composer_draft.set(store.t(body_k).to_string());
                        sup.pending_mention_ids.set(Vec::new());
                        sup.canned_open.set(false);
                    });
                })
                .w_full()
                .min_h(move || px(if is_touch_or_compact() { 44.0 } else { 36.0 }))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(P::subtle()))
                .flex_col()
                .gap(px(2.0))
                .child(tmono(
                    format!("{cmd} · {}", store.t(title_k)),
                    T::CAPTION,
                    P::accent(),
                ))
                .child(tc(store.t(body_k), T::MICRO, P::ink2()).truncate())
            };
            ui_col(2.0)
                .w_full()
                .mb(px(6.0))
                .p(px(6.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .child(
                    tsb(store.t("supportCannedRepliesTitle"), T::MICRO, P::ink3())
                        .px(px(8.0))
                        .py(px(4.0)),
                )
                .child(item(
                    "support-canned-pricing",
                    "/pricing",
                    "supportCannedPricingTitle",
                    "supportCannedPricingBody",
                ))
                .child(item(
                    "support-canned-widget",
                    "/widget",
                    "supportCannedWidgetTitle",
                    "supportCannedWidgetBody",
                ))
                .child(item(
                    "support-canned-sso",
                    "/sso",
                    "supportCannedSsoTitle",
                    "supportCannedSsoBody",
                ))
        },
    );

    let pending_atts_bar = when(
        move || sup.is_uploading_attachment() || !sup.pending_attachments.with(Vec::is_empty),
        move || {
            let mut row = ui_row(6.0).w_full().flex_wrap().px(px(10.0)).pt(px(8.0));
            if sup.is_uploading_attachment() {
                row = row.child(pill_badge(
                    store.t("supportAttachmentUploading").to_string(),
                    P::accent_soft(),
                    P::accent(),
                ));
            }
            for att in sup.pending_attachments.get() {
                let aid = att.id;
                row = row.child(
                    ui_row(5.0)
                        .px(px(8.0))
                        .py(px(4.0))
                        .rounded(px(R::SM))
                        .bg(P::subtle())
                        .border_1()
                        .border_color(P::line())
                        .items_center()
                        .child(tide_icon(
                            if att.is_image { I::Image } else { I::Paperclip },
                            12.0,
                            P::accent(),
                        ))
                        .child(
                            tm(att.file_name, T::MICRO, P::ink())
                                .max_w(px(140.0))
                                .truncate(),
                        )
                        .child(
                            ui_pressable(&format!("support-rm-att-{aid}"), move || {
                                sup.pending_attachments.update(|list| {
                                    list.retain(|x| x.id != aid);
                                });
                            })
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(R::FULL))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Close,
                                11.0,
                                P::ink3(),
                            )),
                        ),
                );
            }
            row
        },
    );

    let ph_reactive = move || {
        if is_internal() {
            store.tr("supportInternalPlaceholder")
        } else {
            let raw_name = sup.sessions.with(|list| {
                list.iter()
                    .find(|x| x.id == sid)
                    .map(|x| x.visitor_name.clone())
                    .unwrap_or_default()
            });
            let vname = display_visitor_name(store, &raw_name);
            store.tr_args("supportReplyPlaceholder", &[("name", &vname)])
        }
    };

    let composer_input = oarchat_input(
        "support-composer-input",
        sup.composer_draft,
        "",
        vp_init,
        false,
    )
    .placeholder(ph_reactive)
    .element_ref(&input_ref)
    .w_full()
    .border_color(P::transparent())
    .bg(P::transparent())
    .on_composition_change(move |c: &nsh_core::element::Composition| {
        composing.set(c.composing);
    })
    .on_submit(move |_: &str| {
        if composing.get_untracked() {
            return;
        }
        send_now();
    });

    let mode_bar = ui_row(8.0)
        .w_full()
        .px(px(10.0))
        .py(px(7.0))
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(
            ui_row(4.0)
                .items_center()
                .child(mode_tab(
                    "support-mode-public",
                    SupportComposerMode::Public,
                    I::Chat,
                    "supportPublicReplyTab",
                ))
                .child(mode_tab(
                    "support-mode-internal",
                    SupportComposerMode::Internal,
                    I::Lock,
                    "supportInternalNoteTab",
                )),
        )
        .child(when(
            move || store.viewport.get().width >= 420.0,
            move || {
                tc(
                    move || {
                        if is_internal() {
                            store.tr("supportInternalNoteHint")
                        } else {
                            store.tr("supportPublicReplyHint")
                        }
                    },
                    T::MICRO,
                    P::ink3(),
                )
                .truncate()
            },
        ));

    let mention_focus_ref = input_ref;
    let tool_sz = move || px(if is_touch_or_compact() { 44.0 } else { 32.0 });
    let foot_bar = ui_row(8.0)
        .w_full()
        .px(px(10.0))
        .pb(px(8.0))
        .items_center()
        .justify_between()
        .child(
            ui_row(4.0)
                .items_center()
                .child(
                    ui_pressable("support-attach-btn", move || {
                        pick_and_upload_support_attachment(store);
                    })
                    .w(tool_sz)
                    .h(tool_sz)
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("supportAttachBtnTooltip")))
                    .child(tide_icon(I::Plus, 15.0, P::ink2())),
                )
                .child(
                    ui_pressable("support-canned-toggle", move || {
                        sup.mention_picker_open.set(false);
                        sup.canned_open.set(!sup.canned_open.get_untracked());
                    })
                    .w(tool_sz)
                    .h(tool_sz)
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .child(tmono("/", T::SUBHEAD, P::ink2())),
                )
                .child(when(can_public, move || {
                    ui_pressable("support-mention-internal-btn", move || {
                        sup.composer_mode.set(SupportComposerMode::Internal);
                        sup.canned_open.set(false);
                        let cur = sup.composer_draft.get_untracked();
                        if !cur.ends_with('@') {
                            let next = if cur.is_empty() || cur.ends_with(' ') {
                                format!("{cur}@")
                            } else {
                                format!("{cur} @")
                            };
                            sup.composer_draft.set(next);
                        }
                        sup.mention_query.set(String::new());
                        sup.mention_picker_open.set(true);
                        mention_focus_ref.focus();
                    })
                    .w(tool_sz)
                    .h(tool_sz)
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|s| s.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("supportMentionInternalBtnTooltip")))
                    .child(tide_icon(I::At, 14.0, move || {
                        if is_internal() {
                            P::amber_text()
                        } else {
                            P::ink2()
                        }
                    }))
                })),
        )
        .child(dynamic(move || {
            let vp_now = store.viewport.get();
            let sending = sup.sending_message.get() || sup.is_uploading_attachment();
            oarchat_action_button(
                "support-send-btn",
                Some(I::ArrowUp),
                store.t("supportSendBtn"),
                BVar::Soft,
                vp_now,
                !sending,
                false,
                false,
                send_now,
            )
        }));

    let bottom_pad = move || {
        let sb = store.viewport_chrome_memo.get().safe_bottom;
        px(12.0 + sb.max(0.0))
    };

    ui_col(0.0)
        .w_full()
        .px(px(14.0))
        .pb(bottom_pad)
        .child(mention_popover)
        .child(canned_popover)
        .child(
            ui_col(0.0)
                .w_full()
                .rounded(px(R::MD))
                .bg(move || {
                    if is_internal() {
                        P::amber_soft()
                    } else {
                        P::surface()
                    }
                })
                .border_1()
                .border_color(move || {
                    if is_internal() {
                        P::amber_border()
                    } else {
                        P::line_strong()
                    }
                })
                .overflow_hidden()
                .child(mode_bar)
                .child(pending_atts_bar)
                .child(view().px(px(4.0)).py(px(2.0)).child(composer_input))
                .child(foot_bar),
        )
}

fn visitor_inspector_body(store: ClientStore, s: &SupportSessionDto) -> View {
    let kv_row = |k: String, v: String, mono: bool| {
        ui_row(8.0)
            .w_full()
            .items_start()
            .justify_between()
            .child(tc(k, T::CAPTION, P::ink3()).flex_shrink_0())
            .child(if mono {
                tmono(v, T::CAPTION, P::ink()).truncate()
            } else {
                tm(v, T::CAPTION, P::ink()).truncate()
            })
    };

    let email_str = if s.visitor_email.trim().is_empty() {
        store.t("supportInspectorNoEmail").to_string()
    } else {
        s.visitor_email.clone()
    };
    let auth_str = if s.verified {
        store.t("supportInspectorAuthHmac").to_string()
    } else {
        store.t("supportInspectorAuthAnon").to_string()
    };
    let assignee_str = agent_name_for(store, s.assignee_id)
        .unwrap_or_else(|| store.t("supportUnassignedLabel").to_string());

    let vname = display_visitor_name(store, &s.visitor_name);
    let created_str = format_local_short_datetime(store.locale.get(), s.created_at);

    let id_card = ui_col(8.0)
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(
            ui_row(10.0)
                .items_center()
                .child(avatar_tile(
                    initial_char(&vname),
                    34.0,
                    s.verified,
                    Some(s.visitor_online),
                ))
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(tsb(vname, T::SUBHEAD, P::ink()).truncate())
                        .child(tc(email_str.clone(), T::MICRO, P::ink3()).truncate()),
                ),
        )
        .child(kv_row(
            store.t("supportInspectorEmail").to_string(),
            email_str,
            false,
        ))
        .child(kv_row(
            store.t("supportInspectorAuthMethod").to_string(),
            auth_str,
            false,
        ))
        .child(kv_row(
            store.t("supportInspectorAssignee").to_string(),
            assignee_str,
            false,
        ))
        .child(kv_row(
            store.t("supportInspectorCreatedAt").to_string(),
            created_str,
            false,
        ));

    let trail_card = s.page_trail.iter().fold(
        ui_col(6.0)
            .w_full()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line()),
        |col, item| {
            col.child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        tmono(
                            item.path.clone(),
                            T::MICRO,
                            if item.current { P::accent() } else { P::ink2() },
                        )
                        .truncate(),
                    )
                    .child(tc(item.time.clone(), T::MICRO, P::ink3()).tabular_nums()),
            )
        },
    );

    let env_card = ui_col(7.0)
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .child(kv_row(
            store.t("supportInspectorPage").to_string(),
            s.current_page.clone(),
            true,
        ))
        .child(kv_row(
            store.t("supportInspectorReferrer").to_string(),
            if s.referrer.is_empty() {
                "—".to_string()
            } else {
                s.referrer.clone()
            },
            false,
        ))
        .child(kv_row(
            store.t("supportInspectorLocation").to_string(),
            if s.location.is_empty() {
                "—".to_string()
            } else {
                s.location.clone()
            },
            false,
        ))
        .child(kv_row(
            store.t("supportInspectorDevice").to_string(),
            if s.device.is_empty() {
                "—".to_string()
            } else {
                s.device.clone()
            },
            false,
        ));

    let tags_row = s
        .tags
        .iter()
        .fold(ui_row(6.0).w_full().flex_wrap(), |r, tag| {
            r.child(pill_badge(tag.clone(), P::accent_soft(), P::accent()))
        });

    // Agent quick reassignment list (including "Return to unassigned pool")
    let sid = s.id;
    let cur_assignee = s.assignee_id;
    let touch_row = store.viewport.get_untracked().is_touch
        || store.viewport_flags_memo.get_untracked().is_compact_shell;
    let row_min_h = if touch_row { 44.0 } else { 36.0 };
    let agents = store
        .support
        .config
        .with(|c| c.as_ref().map(|x| x.agents.clone()).unwrap_or_default());
    let mut reassign_card = card_box().child(
        ui_pressable(&format!("support-unassign-{sid}"), move || {
            update_support_session(
                store,
                sid,
                UpdateSupportSessionRequest {
                    assignee_id: Some(None),
                    ..Default::default()
                },
                Some("supportReturnedToPoolToast"),
            );
        })
        .w_full()
        .min_h(px(row_min_h))
        .px(px(12.0))
        .py(px(10.0))
        .flex_row()
        .items_center()
        .justify_between()
        .hover(|st| st.bg(row_hover_wash()))
        .child(tm(store.t("supportReturnToPoolBtn"), T::CAPTION, P::ink2()))
        .child(when(
            move || cur_assignee.is_none(),
            move || tide_icon(I::Check, 14.0, P::accent()),
        )),
    );
    for a in agents {
        let aid = a.user_id;
        let selected = cur_assignee == Some(aid);
        reassign_card =
            reassign_card.child(ui_divider()).child(
                ui_pressable(&format!("support-assign-{sid}-{aid}"), move || {
                    update_support_session(
                        store,
                        sid,
                        UpdateSupportSessionRequest {
                            assignee_id: Some(Some(aid)),
                            ..Default::default()
                        },
                        Some("supportSessionAssignedToast"),
                    );
                })
                .w_full()
                .min_h(px(row_min_h))
                .px(px(12.0))
                .py(px(10.0))
                .flex_row()
                .items_center()
                .justify_between()
                .hover(|st| st.bg(row_hover_wash()))
                .child(
                    ui_row(7.0)
                        .items_center()
                        .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(
                            if a.duty_online {
                                P::green_dot()
                            } else {
                                P::ink4()
                            },
                        ))
                        .child(tm(a.display_name, T::CAPTION, P::ink())),
                )
                .child(when(
                    move || selected,
                    move || tide_icon(I::Check, 14.0, P::accent()),
                )),
            );
    }

    let mut out = ui_col(14.0)
        .w_full()
        .child(group_section(store.t("supportInspectorIdentity"), id_card));
    if !s.tags.is_empty() {
        out = out.child(group_section(
            store.t("supportInspectorTags"),
            view()
                .w_full()
                .p(px(10.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tags_row),
        ));
    }
    out = out
        .child(group_section(store.t("supportInspectorTrail"), trail_card))
        .child(group_section(store.t("supportInspectorDevice"), env_card));
    if store.support.can_reply_publicly() {
        out = out.child(group_section(
            store.t("supportInspectorAssignee"),
            reassign_card,
        ));
    }
    out
}

fn chat_column_view(store: ClientStore, mobile: bool) -> View {
    let sup = store.support;
    // Outer `dynamic` ONLY switches when `active_session_id` changes so toggling composer mode,
    // inspector drawer, or assignee dropdown NEVER rebuilds the message scroll container.
    let body = dynamic(move || {
        let _loc = store.locale.get();
        let Some(sid) = sup.active_session_id.get() else {
            return ui_col(8.0)
                .flex_1()
                .size_full()
                .items_center()
                .justify_center()
                .p(px(32.0))
                .child(tide_icon(I::Headset, 32.0, P::ink4()))
                .child(tsb(store.t("supportNoSessionTitle"), T::SUBHEAD, P::ink2()))
                .child(tc(store.t("supportNoSessionSub"), T::CAPTION, P::ink3()));
        };

        let header = dynamic(move || {
            let vp = store.viewport.get();
            let session = sup
                .sessions
                .with(|list| list.iter().find(|s| s.id == sid).cloned());
            let Some(s) = session else {
                return view();
            };

            let vname = display_visitor_name(store, &s.visitor_name);
            let is_resolved = s.status == SupportSessionStatus::Resolved;
            let can_public = sup.can_reply_publicly();
            // Use compact 44x44 icon actions across ALL mobile (`< 600pt`) widths so 320–599pt
            // phones at 130% text scale never overflow the chat header.
            let tight_mobile = mobile;
            let assignee_label = match agent_name_for(store, s.assignee_id) {
                Some(aname) => store.tr_args("supportAssignToAgent", &[("name", &aname)]),
                None => store.t("supportUnassignedLabel").to_string(),
            };

            let mut hdr_left = ui_row(if tight_mobile { 6.0 } else { 10.0 })
                .flex_1()
                .min_w(px(0.0))
                .items_center();
            if mobile {
                hdr_left = hdr_left.child(
                    ui_pressable("support-mobile-chat-back", move || {
                        sup.dismiss_all_popovers();
                        store.pop_mobile_screen(move || {
                            sup.mobile_chat_open.set(false);
                        });
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .flex_shrink_0()
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ArrowLeft, 18.0, P::ink())),
                );
            } else {
                hdr_left = hdr_left.child(avatar_tile(
                    initial_char(&vname),
                    32.0,
                    s.verified,
                    Some(s.visitor_online),
                ));
            }

            let mut title_row = ui_row(6.0).w_full().min_w(px(0.0)).items_center().child(
                tsb(vname, T::BODY_DESKTOP, P::ink())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            );
            if !tight_mobile {
                if s.verified {
                    title_row = title_row.child(pill_badge(
                        store.t("supportVisitorVerified").to_string(),
                        P::accent_soft(),
                        P::accent(),
                    ));
                }
                if is_resolved {
                    title_row = title_row.child(pill_badge(
                        store.t("supportSessionResolved").to_string(),
                        P::green_soft(),
                        P::green_text(),
                    ));
                }
            }

            let status_txt = if s.visitor_online {
                store.t("supportVisitorBrowsing")
            } else {
                store.t("supportVisitorOffline")
            };
            let sub_text = if tight_mobile || s.location.trim().is_empty() {
                format!("{status_txt} · {}", s.current_page)
            } else {
                format!("{status_txt} · {} · {}", s.current_page, s.location.trim())
            };

            hdr_left = hdr_left.child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(title_row)
                    .child(tc(sub_text, T::CAPTION, P::ink3()).truncate()),
            );

            let mut hdr_right = ui_row(if tight_mobile { 2.0 } else { 6.0 })
                .flex_shrink_0()
                .items_center();

            if can_public {
                if tight_mobile {
                    hdr_right = hdr_right.child(
                        ui_pressable("support-header-assignee-btn", move || {
                            sup.mobile_assignee_sheet_open.set(true);
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(R::MD))
                        .items_center()
                        .justify_center()
                        .tooltip(oarchat_tooltip(assignee_label))
                        .child(tide_icon(I::Users, 18.0, P::ink2())),
                    );
                } else {
                    let assignee_btn = ui_pressable("support-header-assignee-btn", move || {
                        if mobile {
                            sup.mobile_assignee_sheet_open.set(true);
                        } else {
                            sup.desktop_assignee_menu_open
                                .set(!sup.desktop_assignee_menu_open.get_untracked());
                        }
                    })
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .max_w(px(180.0))
                    .min_h(px(if mobile { 44.0 } else { 30.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .hover(|st| st.bg(row_hover_wash()))
                    .child(tm(assignee_label, T::CAPTION, P::ink2()).truncate())
                    .child(tide_icon(I::ChevronDown, 13.0, P::ink3()));
                    hdr_right = hdr_right.child(assignee_btn);
                }
            }

            if mobile {
                hdr_right = hdr_right.child(
                    ui_pressable("support-mobile-info-btn", move || {
                        sup.mobile_inspector_sheet_open.set(true);
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::Info, 18.0, P::ink2())),
                );
            } else {
                hdr_right = hdr_right.child(
                    ui_pressable("support-desktop-inspector-toggle", move || {
                        if store.viewport.get_untracked().width < 1180.0 {
                            sup.narrow_inspector_drawer_open
                                .set(!sup.narrow_inspector_drawer_open.get_untracked());
                        } else {
                            sup.inspector_open.set(!sup.inspector_open.get_untracked());
                        }
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_center()
                    .hover(|st| st.bg(row_hover_wash()))
                    .child(tide_icon(I::Info, 15.0, P::ink2())),
                );
            }

            // Single primary CTA in the chat header (Resolve / Reopen), hidden for collaborators
            if can_public {
                let resolve_action = move || {
                    let next_status = if is_resolved {
                        SupportSessionStatus::Open
                    } else {
                        SupportSessionStatus::Resolved
                    };
                    update_support_session(
                        store,
                        sid,
                        UpdateSupportSessionRequest {
                            status: Some(next_status),
                            ..Default::default()
                        },
                        Some(if is_resolved {
                            "supportSessionReopenedToast"
                        } else {
                            "supportSessionResolvedToast"
                        }),
                    );
                };
                if tight_mobile {
                    let lbl = if is_resolved {
                        store.t("supportReopenBtn")
                    } else {
                        store.t("supportResolveBtn")
                    };
                    hdr_right = hdr_right.child(
                        ui_pressable("support-resolve-btn", resolve_action)
                            .w(px(44.0))
                            .h(px(44.0))
                            .rounded(px(R::MD))
                            .bg(if is_resolved {
                                P::subtle()
                            } else {
                                P::brand_surface()
                            })
                            .items_center()
                            .justify_center()
                            .tooltip(oarchat_tooltip(lbl))
                            .child(tide_icon(
                                if is_resolved {
                                    I::RotateCcw
                                } else {
                                    I::CheckCircle
                                },
                                18.0,
                                if is_resolved { P::ink() } else { P::on_brand() },
                            )),
                    );
                } else {
                    hdr_right = hdr_right.child(oarchat_action_button(
                        "support-resolve-btn",
                        Some(I::CheckCircle),
                        if is_resolved {
                            store.t("supportReopenBtn")
                        } else {
                            store.t("supportResolveBtn")
                        },
                        if is_resolved {
                            BVar::Secondary
                        } else {
                            BVar::Primary
                        },
                        vp,
                        true,
                        false,
                        false,
                        resolve_action,
                    ));
                }
            }

            ui_row(if tight_mobile { 6.0 } else { 10.0 })
                .w_full()
                .min_h(px(54.0))
                .px(px(if tight_mobile { 8.0 } else { 14.0 }))
                .border_b_1()
                .border_color(P::line())
                .items_center()
                .justify_between()
                .child(hdr_left)
                .child(hdr_right)
        });

        let msgs_memo = computed(move || {
            sup.messages_by_session
                .with(|m| m.get(&sid).cloned().unwrap_or_default())
        });
        let stream = list(
            move || msgs_memo.with(|v| v.len()),
            move |pos: Position| {
                let rm = computed(move || msgs_memo.with(|v| v.get(pos.index()).cloned()));
                view()
                    .w_full()
                    .px(px(16.0))
                    .py(px(5.0))
                    .child(dynamic(move || {
                        rm.get().map_or_else(view, |m| message_item_view(store, &m))
                    }))
            },
        )
        .test_id("support-message-list")
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll_reactive(move || store.viewport_flags_memo.get().is_compact_shell)
        .estimated_item_size(px(72.0))
        .follow_end(px(64.0))
        .follow_end_animated(move || !store.reduce_motion_memo.get())
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT));

        // Desktop inline Assignee dropdown popover (with "Return to unassigned pool")
        let desktop_assignee_overlay = when(
            move || !mobile && sup.desktop_assignee_menu_open.get(),
            move || {
                let agents = sup
                    .config
                    .with(|c| c.as_ref().map(|x| x.agents.clone()).unwrap_or_default());
                let cur_assignee = sup.sessions.with(|list| {
                    list.iter()
                        .find(|x| x.id == sid)
                        .and_then(|x| x.assignee_id)
                });
                let mut menu = ui_col(2.0)
                    .w(px(236.0))
                    .p(px(6.0))
                    .rounded(px(R::MD))
                    .bg(P::menu_surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .child(
                        ui_pressable("support-hdr-unassign", move || {
                            sup.desktop_assignee_menu_open.set(false);
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(None),
                                    ..Default::default()
                                },
                                Some("supportReturnedToPoolToast"),
                            );
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|st| st.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(tm(store.t("supportReturnToPoolBtn"), T::CAPTION, P::ink2()))
                        .child(when(
                            move || cur_assignee.is_none(),
                            move || tide_icon(I::Check, 13.0, P::accent()),
                        )),
                    )
                    .child(ui_divider());
                for a in agents {
                    let aid = a.user_id;
                    let selected = cur_assignee == Some(aid);
                    menu = menu.child(
                        ui_pressable(&format!("support-hdr-assign-{aid}"), move || {
                            sup.desktop_assignee_menu_open.set(false);
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(Some(aid)),
                                    ..Default::default()
                                },
                                Some("supportSessionAssignedToast"),
                            );
                        })
                        .w_full()
                        .px(px(10.0))
                        .py(px(8.0))
                        .rounded(px(R::SM))
                        .hover(|st| st.bg(row_hover_wash()))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_row(7.0)
                                .items_center()
                                .child(view().w(px(6.0)).h(px(6.0)).rounded(px(R::FULL)).bg(
                                    if a.duty_online {
                                        P::green_dot()
                                    } else {
                                        P::ink4()
                                    },
                                ))
                                .child(tm(a.display_name, T::CAPTION, P::ink())),
                        )
                        .child(when(
                            move || selected,
                            move || tide_icon(I::Check, 13.0, P::accent()),
                        )),
                    );
                }

                view()
                    .absolute()
                    .inset_0()
                    .child(
                        ui_pressable("support-assignee-backdrop", move || {
                            sup.desktop_assignee_menu_open.set(false);
                        })
                        .absolute()
                        .inset_0(),
                    )
                    .child(view().absolute().top(px(52.0)).right(px(14.0)).child(menu))
            },
        );

        // Medium desktop (600..1179pt) slide-over Visitor Inspector Drawer (separate signal, closed by default)
        let medium_inspector_drawer = when(
            move || {
                !mobile
                    && sup.narrow_inspector_drawer_open.get()
                    && store.viewport.get().width < 1180.0
            },
            move || {
                let content = dynamic(move || {
                    let session = sup
                        .sessions
                        .with(|list| list.iter().find(|s| s.id == sid).cloned());
                    match session {
                        Some(s) => visitor_inspector_body(store, &s),
                        None => view(),
                    }
                });
                view()
                    .absolute()
                    .inset_0()
                    .flex_row()
                    .justify_end()
                    .child(
                        ui_pressable("support-medium-inspector-backdrop", move || {
                            sup.narrow_inspector_drawer_open.set(false);
                        })
                        .absolute()
                        .inset_0()
                        .bg(P::backdrop()),
                    )
                    .child(
                        ui_col(0.0)
                            .relative()
                            .w(move || px((store.viewport.get().width - 24.0).clamp(240.0, 300.0)))
                            .h_full()
                            .bg(P::surface())
                            .border_l_1()
                            .border_color(P::line_strong())
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .min_h(px(54.0))
                                    .px(px(14.0))
                                    .border_b_1()
                                    .border_color(P::line())
                                    .items_center()
                                    .justify_between()
                                    .child(tsb(
                                        move || store.tr("supportInspectorTitle"),
                                        T::SUBHEAD,
                                        P::ink(),
                                    ))
                                    .child(
                                        ui_pressable("support-medium-inspector-close", move || {
                                            sup.narrow_inspector_drawer_open.set(false);
                                        })
                                        .w(px(32.0))
                                        .h(px(32.0))
                                        .rounded(px(R::SM))
                                        .items_center()
                                        .justify_center()
                                        .hover(|st| st.bg(row_hover_wash()))
                                        .child(tide_icon(
                                            I::Close,
                                            15.0,
                                            P::ink2(),
                                        )),
                                    ),
                            )
                            .child(
                                scroll()
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .w_full()
                                    .bounces(false)
                                    .child(view().p(px(14.0)).child(content)),
                            ),
                    )
            },
        );

        // Mobile Visitor Inspector Bottom Sheet (with backdrop click-to-dismiss + 44pt close)
        let mobile_inspector_sheet = when(
            move || mobile && sup.mobile_inspector_sheet_open.get(),
            move || {
                let content = dynamic(move || {
                    let session = sup
                        .sessions
                        .with(|list| list.iter().find(|s| s.id == sid).cloned());
                    match session {
                        Some(s) => visitor_inspector_body(store, &s),
                        None => view(),
                    }
                });
                view()
                    .absolute()
                    .inset_0()
                    .flex_col()
                    .justify_end()
                    .child(
                        ui_pressable("support-mobile-inspector-backdrop", move || {
                            sup.mobile_inspector_sheet_open.set(false);
                        })
                        .absolute()
                        .inset_0()
                        .bg(P::backdrop()),
                    )
                    .child(
                        view()
                            .relative()
                            .w_full()
                            .max_h(px(560.0))
                            .rounded_t(px(20.0))
                            .bg(P::sheet_bg())
                            .border_t_1()
                            .border_color(P::line_strong())
                            .flex_col()
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .px(px(16.0))
                                    .py(px(10.0))
                                    .border_b_1()
                                    .border_color(P::line())
                                    .items_center()
                                    .justify_between()
                                    .child(tsb(
                                        store.t("supportInspectorTitle"),
                                        T::BODY_MOBILE,
                                        P::ink(),
                                    ))
                                    .child(
                                        ui_pressable("support-mobile-inspector-close", move || {
                                            sup.mobile_inspector_sheet_open.set(false);
                                        })
                                        .min_w(px(44.0))
                                        .min_h(px(44.0))
                                        .px(px(10.0))
                                        .rounded(px(R::SM))
                                        .items_center()
                                        .justify_center()
                                        .child(tsb(
                                            store.t("supportCloseSheetBtn"),
                                            T::SUBHEAD,
                                            P::accent(),
                                        )),
                                    ),
                            )
                            .child(
                                scroll()
                                    .flex_1()
                                    .min_h(px(0.0))
                                    .w_full()
                                    .bounces(false)
                                    .child(
                                        view()
                                            .pt(px(14.0))
                                            .px(px(14.0))
                                            .pb(move || {
                                                px(14.0
                                                    + store
                                                        .viewport_chrome_memo
                                                        .get()
                                                        .safe_bottom
                                                        .max(0.0))
                                            })
                                            .child(content),
                                    ),
                            ),
                    )
            },
        );

        // Mobile native `oarchat_modal_sheet` Assignee Picker (Return to Pool + All Agents)
        let mobile_assignee_sheet = when(
            move || mobile && sup.mobile_assignee_sheet_open.get(),
            move || {
                let vp_cur = store.viewport.get_untracked();
                let agents = sup
                    .config
                    .with(|c| c.as_ref().map(|x| x.agents.clone()).unwrap_or_default());
                let mut actions = vec![ContextMenuAction {
                    id: "__unassign__".to_string(),
                    label: store.t("supportReturnToPoolBtn").to_string(),
                    danger: false,
                    divider_before: false,
                }];
                for (idx, a) in agents.into_iter().enumerate() {
                    actions.push(ContextMenuAction {
                        id: a.user_id.to_string(),
                        label: a.display_name,
                        danger: false,
                        divider_before: idx == 0,
                    });
                }
                oarchat_modal_sheet(
                    "support-mobile-assignee-sheet",
                    store.t("supportAssignAgentTitle"),
                    &actions,
                    store.t("cancel"),
                    vp_cur,
                    move |selected_id| {
                        sup.mobile_assignee_sheet_open.set(false);
                        if selected_id == "__unassign__" {
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(None),
                                    ..Default::default()
                                },
                                Some("supportReturnedToPoolToast"),
                            );
                        } else if let Ok(uid) = Uuid::parse_str(&selected_id) {
                            update_support_session(
                                store,
                                sid,
                                UpdateSupportSessionRequest {
                                    assignee_id: Some(Some(uid)),
                                    ..Default::default()
                                },
                                Some("supportSessionAssignedToast"),
                            );
                        }
                    },
                    move || sup.mobile_assignee_sheet_open.set(false),
                )
            },
        );

        let msg_error_banner = dynamic(move || {
            let Some(err) = sup.messages_error.get() else {
                return view();
            };
            view()
                .w_full()
                .px(px(14.0))
                .pt(px(8.0))
                .child(oarchat_dialog_banner(
                    "support-messages-error-banner",
                    err,
                    BTone::Error,
                ))
        });

        ui_col(0.0)
            .relative()
            .flex_1()
            .size_full()
            .bg(P::surface())
            .child(header)
            .child(msg_error_banner)
            .child(stream)
            .child(composer_view(store, sid))
            .child(desktop_assignee_overlay)
            .child(medium_inspector_drawer)
            .child(mobile_inspector_sheet)
            .child(mobile_assignee_sheet)
    });
    if mobile {
        view().flex_1().min_h(px(0.0)).w_full().child(body)
    } else {
        view().flex_1().min_w(px(0.0)).h_full().child(body)
    }
}

/// Mobile Level-2 Queue screen (`MobileRoute::Rail` when `RailView::Support`).
pub fn support_mobile_queue_screen(store: ClientStore) -> View {
    let top_inset = move || {
        let t = store.viewport_chrome_memo.get().safe_top;
        px(if t > 0.0 { t + 6.0 } else { 12.0 })
    };
    let header = ui_row(8.0)
        .w_full()
        .pt(top_inset)
        .pb(px(10.0))
        .px(px(12.0))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(
            ui_row(6.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(
                    ui_pressable("support-mobile-queue-back", move || {
                        store.support.dismiss_all_popovers();
                        store.pop_mobile_screen(move || {
                            store.support.mobile_chat_open.set(false);
                            store.rail_view.set(RailView::Home);
                        });
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .flex_shrink_0()
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ArrowLeft, 18.0, P::ink())),
                )
                .child(
                    tsb(move || store.tr("railLiveSupport"), T::TITLE, P::ink())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                ),
        )
        .child(
            ui_row(6.0)
                .flex_shrink_0()
                .items_center()
                .child(
                    ui_pressable("support-mobile-refresh-btn", move || {
                        fetch_support_sessions(store);
                    })
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::MD))
                    .items_center()
                    .justify_center()
                    .tooltip(oarchat_tooltip(store.t("supportRefreshBtn")))
                    .child(tide_icon(I::RefreshCw, 16.0, P::ink2())),
                )
                .child(duty_toggle_chip(store, "support-mobile-duty-chip")),
        );

    ui_col(0.0)
        .size_full()
        .bg(P::canvas())
        .child(header)
        .child(
            view()
                .px(px(12.0))
                .pt(px(10.0))
                .pb(px(6.0))
                .child(queue_filter_bar(store)),
        )
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .px(px(12.0))
                .pb(move || px(14.0 + store.viewport_chrome_memo.get().safe_bottom.max(0.0)))
                .child(queue_list_view(store, true)),
        )
}

/// Mobile Level-3 Support Chat screen (`MobileRoute::SupportChat`).
pub fn support_mobile_chat_screen(store: ClientStore) -> View {
    let top_inset = move || {
        let t = store.viewport_chrome_memo.get().safe_top;
        px(if t > 0.0 { t } else { 8.0 })
    };
    ui_col(0.0)
        .size_full()
        .bg(P::surface())
        .pt(top_inset)
        .child(chat_column_view(store, true))
}

fn hydrate_support_workbench_if_needed(store: ClientStore) {
    let sup = store.support;
    let is_compact_init = store.viewport_flags_memo.get_untracked().is_compact_shell;
    let sessions_empty = sup.sessions.with_untracked(Vec::is_empty);
    let active_sid = sup.active_session_id.get_untracked();
    let needs_desktop_hydrate = !is_compact_init
        && (active_sid.is_none()
            || active_sid.is_some_and(|sid| {
                !sup.messages_by_session
                    .with_untracked(|m| m.contains_key(&sid))
                    || (sup.can_reply_publicly_untracked()
                        && sup.sessions.with_untracked(|list| {
                            list.iter().any(|s| s.id == sid && s.unread_count > 0)
                        }))
            }));
    if (sessions_empty || needs_desktop_hydrate) && !sup.loading_sessions.get_untracked() {
        fetch_support_sessions(store);
    }
}

fn render_support_queue_sidebar(
    store: ClientStore,
    docked_on_canvas: bool,
    top_inset: f32,
) -> View {
    let sup = store.support;
    let touch = store.viewport.get_untracked().is_touch;
    let queue_sidebar_w = move || {
        let w = store.viewport.get().width;
        px(if w < 840.0 {
            224.0
        } else if w < 1024.0 {
            252.0
        } else {
            276.0
        })
    };
    let header_row = ui_row(8.0)
        .w_full()
        .px(px(4.0))
        .min_h(px(if docked_on_canvas { 44.0 } else { 36.0 }))
        .items_center()
        .justify_between()
        .window_drag(docked_on_canvas && !touch)
        .child(tsb(move || store.tr("railLiveSupport"), T::TITLE, P::ink()))
        .child(
            ui_row(4.0)
                .items_center()
                .child(
                    ui_pressable("support-desktop-refresh-btn", move || {
                        fetch_support_sessions(store);
                    })
                    .w(px(28.0))
                    .h(px(28.0))
                    .rounded(px(R::SM))
                    .items_center()
                    .justify_center()
                    .hover(|st| st.bg(row_hover_wash()))
                    .tooltip(oarchat_tooltip(store.t("supportRefreshBtn")))
                    .child(tide_icon(I::RefreshCw, 13.0, P::ink2())),
                )
                .child(duty_toggle_chip(store, "support-desktop-duty-chip")),
        );

    let footer_row = ui_row(8.0)
        .w_full()
        .pt(px(8.0))
        .px(px(4.0))
        .border_t_1()
        .border_color(P::line())
        .items_center()
        .justify_between()
        .child(tc(
            move || {
                let cnt = sup
                    .config
                    .with(|c| c.as_ref().map_or(0, |x| x.agents.len()));
                store.tr_args("supportAgentsCount", &[("count", &cnt.to_string())])
            },
            T::CAPTION,
            P::ink3(),
        ))
        .child(when(
            move || {
                sup.config
                    .with(|c| c.as_ref().is_some_and(|x| x.can_manage))
            },
            move || {
                ui_pressable("support-open-settings-btn", move || {
                    store.open_settings_section_direct(SettingsSection::LiveSupport);
                })
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .hover(|s| s.bg(row_hover_wash()))
                .child(tm(
                    move || store.tr("supportConfigureBtn"),
                    T::CAPTION,
                    P::ink2(),
                ))
            },
        ));

    let base = ui_col(0.0)
        .test_id("support-desktop-queue-sidebar")
        .flex_shrink_0()
        .w(queue_sidebar_w)
        .h_full()
        .gap(px(8.0));
    let styled = if docked_on_canvas {
        // Rests seamlessly on the outer `P::canvas()` beside the Left Icon Rail
        // (matching Home's Channel Sidebar) so the white chat Floating Island sits
        // cleanly to its right with zero hollow canvas-on-canvas corner border.
        base.bg(P::canvas())
            .pt(px(top_inset))
            .pl(px(4.0))
            .pr(px(10.0))
            .pb(px(10.0))
    } else {
        base.border_r_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .p(px(10.0))
    };

    styled
        .child(header_row)
        .child(queue_filter_bar(store))
        .child(queue_list_view(store, false))
        .child(footer_row)
}

fn render_support_inspector_col(store: ClientStore) -> impl IntoElement {
    let sup = store.support;
    when(
        move || {
            sup.inspector_open.get()
                && store.viewport.get().width >= 1180.0
                && sup.active_session_id.get().is_some()
        },
        move || {
            let content = dynamic(move || {
                let active_id = sup.active_session_id.get();
                let session = active_id.and_then(|id| {
                    sup.sessions
                        .with(|list| list.iter().find(|s| s.id == id).cloned())
                });
                match session {
                    Some(s) => visitor_inspector_body(store, &s),
                    None => view(),
                }
            });
            ui_col(0.0)
                .flex_shrink_0()
                .w(px(292.0))
                .h_full()
                .border_l_1()
                .border_color(P::line())
                .bg(P::surface())
                .child(
                    ui_row(8.0)
                        .w_full()
                        .min_h(px(54.0))
                        .px(px(14.0))
                        .border_b_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(tsb(
                            move || store.tr("supportInspectorTitle"),
                            T::SUBHEAD,
                            P::ink(),
                        ))
                        .child(
                            ui_pressable("support-inspector-close-btn", move || {
                                sup.inspector_open.set(false);
                            })
                            .w(px(28.0))
                            .h(px(28.0))
                            .rounded(px(R::SM))
                            .items_center()
                            .justify_center()
                            .hover(|s| s.bg(row_hover_wash()))
                            .child(tide_icon(
                                I::Close,
                                14.0,
                                P::ink3(),
                            )),
                        ),
                )
                .child(
                    scroll()
                        .flex_1()
                        .min_h(px(0.0))
                        .w_full()
                        .bounces(false)
                        .child(view().p(px(14.0)).child(content)),
                )
        },
    )
}

/// Borderless canvas queue sidebar mounted beside the Left Icon Rail on Desktop
/// Flat Floating Island shell (matching Home's `workspace_channel_sidebar`).
pub fn support_desktop_queue_sidebar(store: ClientStore, top_inset: f32) -> View {
    render_support_queue_sidebar(store, true, top_inset)
}

/// Pure ceramic-surface (`P::surface()`) chat + visitor inspector hosted inside
/// `desktop-floating-island` when `support_desktop_queue_sidebar` is docked beside it.
pub fn support_desktop_chat_island(store: ClientStore) -> View {
    hydrate_support_workbench_if_needed(store);
    ui_row(0.0)
        .key("support-desktop-workbench")
        .size_full()
        .bg(P::surface())
        .child(chat_column_view(store, false))
        .child(render_support_inspector_col(store))
}

/// Unified Support Workbench rendered inside `rail_workspace_view` on Compact / Book / Tabletop.
pub fn support_pane_view(store: ClientStore) -> View {
    let sup = store.support;
    hydrate_support_workbench_if_needed(store);

    view().size_full().child(dynamic(move || {
        if store.viewport_flags_memo.get().is_compact_shell {
            if sup.mobile_chat_open.get() {
                return support_mobile_chat_screen(store).key("support-compact-chat");
            }
            return support_mobile_queue_screen(store).key("support-compact-queue");
        }

        ui_row(0.0)
            .key("support-desktop-workbench")
            .size_full()
            .bg(P::surface())
            .child(render_support_queue_sidebar(store, false, 0.0))
            .child(chat_column_view(store, false))
            .child(render_support_inspector_col(store))
    }))
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::state::LocalePreference;
    use chrono::Utc;
    use nsh_core::geometry::{Points, Size};
    use nsh_engine::EngineConfig;
    use nsh_testing::{Headless, windowed_root};
    use oarchat_protocol::support::{
        SupportAgentDto, SupportConfigDto, SupportPageTrailItem, SupportRoutingMode,
        SupportWidgetPosition,
    };
    use oarchat_ui::ViewportProfile;

    fn fixture_support_config(ws_id: Uuid, agent_id: Uuid) -> SupportConfigDto {
        SupportConfigDto {
            workspace_id: ws_id,
            enabled: true,
            can_manage: true,
            is_agent: true,
            has_mentioned_sessions: false,
            my_duty_online: true,
            open_unread_count: 1,
            unassigned_count: 1,
            site_key: "oc_live_headless_demo".to_string(),
            brand_name: "Acme Live Support".to_string(),
            greeting: "Hello from Acme!".to_string(),
            response_hint: "Replies in 2 min".to_string(),
            position: SupportWidgetPosition::Right,
            require_prechat: true,
            custom_launcher: false,
            style_preset: "oarchat".to_string(),
            custom_css: crate::support_state::SupportClientState::preset_css("brand-emerald")
                .to_string(),
            allowed_domains: vec!["acme.example".to_string()],
            routing_mode: SupportRoutingMode::Pool,
            primary_agent_id: None,
            agents: vec![SupportAgentDto {
                user_id: agent_id,
                display_name: "Alice".to_string(),
                avatar_file_id: None,
                role: "owner".to_string(),
                title: Some("Lead".to_string()),
                duty_online: true,
                is_primary: false,
            }],
            has_hmac_secret: true,
            hmac_secret: Some("oc_sec_headless_secret_123456".to_string()),
        }
    }

    #[component]
    fn SupportSettings320Fixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        let vp = ViewportProfile {
            width: 320.0,
            is_touch: true,
            text_scale: 1.3,
            reduce_motion: true,
            ..ViewportProfile::default()
        };
        store.viewport.set(vp);
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);

        scroll().size_full().bounces(false).child(
            view()
                .p(px(12.0))
                .child(live_support_settings_section(store)),
        )
    }

    #[component]
    fn SupportWorkbenchFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Visitor One".to_string(),
            visitor_email: "v1@acme.example".to_string(),
            verified: true,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 1,
            visitor_online: true,
            current_page: "/pricing".to_string(),
            page_full: "https://acme.example/pricing".to_string(),
            referrer: "https://google.com".to_string(),
            device: "macOS Chrome".to_string(),
            location: "en-US".to_string(),
            tags: vec!["Enterprise".to_string()],
            page_trail: vec![SupportPageTrailItem {
                path: "/pricing".to_string(),
                time: "10:00".to_string(),
                current: true,
            }],
            last_message_preview: "Need SSO details".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        store.support.messages_by_session.update(|map| {
            map.insert(
                sid,
                vec![SupportMessageDto {
                    id: Uuid::new_v4(),
                    session_id: sid,
                    workspace_id: ws_id,
                    sender_kind: SupportSenderKind::Internal,
                    agent_user_id: Some(uid),
                    author_name: "Alice".to_string(),
                    body: "Line one @Bob check pricing\nLine two preserved".to_string(),
                    attachments: Vec::new(),
                    mentioned_user_ids: Vec::new(),
                    is_internal: true,
                    created_at: Utc::now(),
                }],
            );
        });
        support_pane_view(store)
    }

    #[test]
    fn split_line_mention_segments_preserves_exact_spaces_and_punctuation() {
        let segs = split_line_mention_segments("Hi  @Alice, please check  @Bob!");
        assert_eq!(
            segs,
            vec![
                ("Hi  ", false),
                ("@Alice", true),
                (", please check  ", false),
                ("@Bob!", true),
            ]
        );
    }

    #[test]
    fn support_settings_renders_cleanly_at_320px_and_130_percent_text_scale() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportSettings320Fixture>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start SupportSettings320Fixture");
        app.wait_for("text:Live Widget Preview")
            .expect("live widget preview card rendered at 320px / 130% scale");
        app.wait_for("text:Identity Verification Secret (HMAC-SHA256)")
            .expect("HMAC secret card rendered at 320px / 130% scale");
    }

    #[test]
    fn support_workbench_renders_unassigned_without_placeholder_leak_and_keeps_newlines() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportWorkbenchFixture>());
        cfg.viewport = Size::new(Points(1200.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start SupportWorkbenchFixture");
        app.wait_for("text:Unassigned")
            .expect("unassigned session header shows Unassigned label");
        app.wait_for("text:@Bob")
            .expect("internal note mention badge rendered");
        app.wait_for("text:Line two preserved")
            .expect("internal note second line preserved after newline");
        let snapshot = app.screen().texts().join("\n");
        assert!(
            !snapshot.contains("{name}"),
            "unassigned header must never leak raw {{name}} placeholder, saw:\n{snapshot}"
        );
    }

    #[component]
    fn SupportWorkbenchMediumFixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        store.viewport.set(ViewportProfile {
            width: 900.0,
            ..ViewportProfile::default()
        });
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Medium Visitor".to_string(),
            visitor_email: "m@acme.example".to_string(),
            verified: false,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 0,
            visitor_online: true,
            current_page: "/docs".to_string(),
            page_full: "https://acme.example/docs".to_string(),
            referrer: String::new(),
            device: "macOS".to_string(),
            location: "en-US".to_string(),
            tags: Vec::new(),
            page_trail: Vec::new(),
            last_message_preview: "Hello from medium width".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        support_pane_view(store)
    }

    #[component]
    fn SupportMobileChat320Fixture() -> impl IntoElement {
        let store = ClientStore::init_with_fixture(Some("desktop_light"));
        store.set_locale_preference(LocalePreference::En);
        store.viewport.set(ViewportProfile {
            width: 320.0,
            is_touch: true,
            text_scale: 1.3,
            reduce_motion: true,
            ..ViewportProfile::default()
        });
        let ws_id = store.active_workspace_id.get_untracked();
        let uid = store
            .current_user_id
            .get_untracked()
            .unwrap_or_else(Uuid::new_v4);
        let sid = Uuid::new_v4();
        store
            .support
            .apply_config(fixture_support_config(ws_id, uid), true);
        store.support.sessions.set(vec![SupportSessionDto {
            id: sid,
            workspace_id: ws_id,
            visitor_name: "Very Long Mobile Visitor Name For Overflow Check".to_string(),
            visitor_email: "mobile@acme.example".to_string(),
            verified: true,
            status: SupportSessionStatus::Open,
            assignee_id: None,
            unread_count: 0,
            visitor_online: true,
            current_page: "/enterprise/pricing".to_string(),
            page_full: "https://acme.example/enterprise/pricing".to_string(),
            referrer: String::new(),
            device: "iOS".to_string(),
            location: "en-US".to_string(),
            tags: Vec::new(),
            page_trail: Vec::new(),
            last_message_preview: "Checking mobile layout".to_string(),
            last_message_at: Utc::now(),
            created_at: Utc::now(),
        }]);
        store.support.active_session_id.set(Some(sid));
        store.support.mobile_chat_open.set(true);
        support_pane_view(store)
    }

    #[test]
    fn support_workbench_medium_width_does_not_open_inspector_drawer_by_default() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportWorkbenchMediumFixture>());
        cfg.viewport = Size::new(Points(900.0), Points(760.0));
        let mut app = Headless::start(cfg).expect("start SupportWorkbenchMediumFixture");
        app.wait_for("text:Medium Visitor")
            .expect("medium width workbench renders active visitor");
        let snapshot = app.screen().texts().join("\n");
        assert!(
            !snapshot.contains("Visitor Context"),
            "inspector drawer must default to closed on < 1180pt viewports, saw:\n{snapshot}"
        );
    }

    #[test]
    fn support_mobile_chat_renders_cleanly_at_320px_and_130_percent_text_scale() {
        let mut cfg = EngineConfig::new(windowed_root::<SupportMobileChat320Fixture>());
        cfg.viewport = Size::new(Points(320.0), Points(640.0));
        let mut app = Headless::start(cfg).expect("start SupportMobileChat320Fixture");
        app.wait_for("text:Very Long Mobile Visitor Name For Overflow Check")
            .expect("mobile chat renders header at 320px / 130% scale");
    }
}
