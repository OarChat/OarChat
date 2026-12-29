//! Quiet Precision v5.0 Progressive-Disclosure Enterprise Identity & Provisioning views
//! (Enterprise SSO 3-step editor, SCIM 2.0 token manager, and White-Label Login studio
//! with live sign-in preview).
//!
//! - Overview card renders a clean 3-row status summary (zero 16-field form wall).
//! - Desktop opens centered `oarchat_rich_dialog_reactive` dialogs.
//! - Mobile drills down into touch-native Level-4 subviews (`MobileRoute::WorkspaceSubView`
//!   or compact `settings_view`) with sticky bottom primary CTAs and `>= 44pt` touch targets.

use crate::live_api_ext;
use crate::settings::{
    copy_clip, mobile_top_bar, my_ws_role_opt, notif_group_card, notif_settings_row_with_leading,
    settings_uses_single_column, surf_btn, workspace_monogram_badge,
};
use crate::state::{ActiveOverlay as Ov, ClientStore, WorkspaceOverviewSubView as WsSub};
use nsh_core::element::{Composition, input};
use nsh_core::prelude::*;
use oarchat_i18n::formatters::format_local_short_datetime;
use oarchat_theme::{TideFontFamilies as F, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    K_VERTICAL_FEED_FADE_PT, OarChatButtonVariant as BVar, OarChatDialogBannerTone as BTone,
    OarChatDialogIconTone as ITone, OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I,
    ViewportProfile, oarchat_action_button, oarchat_dialog_banner, oarchat_icon_badge,
    oarchat_rich_dialog_reactive, oarchat_switch_visual, tide_icon, ui_col, ui_pressable, ui_row,
    ui_txt, vertical_feed_fade,
};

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

fn tmono(s: impl IntoReactive<SharedString>, sz: f32, c: AdaptiveColor) -> Text {
    ui_txt(s, sz, FontWeight::NORMAL, c).font_family(F::MONO)
}

pub(crate) fn workspace_is_owner(store: ClientStore) -> bool {
    my_ws_role_opt(store).as_deref() == Some("owner")
}

pub(crate) fn workspace_is_admin_or_owner(store: ClientStore) -> bool {
    matches!(my_ws_role_opt(store).as_deref(), Some("owner" | "admin"))
}

pub(crate) fn workspace_sso_config_load_failed(store: ClientStore) -> bool {
    store.is_live_connected() && store.sso_config.with(Option::is_none) && !store.sso_busy.get()
}

pub(crate) fn workspace_can_edit_sso(store: ClientStore) -> bool {
    workspace_is_owner(store)
        && store.sso_config.with(|cfg| match cfg {
            Some(c) => c.entitled_sso,
            // In live mode, `None` means SSO config hasn't loaded yet — never allow editing
            // or submitting an empty `PUT /sso` that would wipe production credentials.
            None => !store.is_live_connected(),
        })
}

pub(crate) fn workspace_can_edit_white_label(store: ClientStore) -> bool {
    workspace_can_edit_sso(store)
        && store.sso_config.with(|cfg| match cfg {
            Some(c) => c.entitled_white_label,
            None => !store.is_live_connected(),
        })
}

pub(crate) fn workspace_can_manage_scim(store: ClientStore) -> bool {
    workspace_is_admin_or_owner(store)
        && store.sso_config.with(|cfg| match cfg {
            Some(c) => c.entitled_sso,
            None => !store.is_live_connected(),
        })
}

pub(crate) fn workspace_scim_base_url(store: ClientStore) -> String {
    let from_cfg = store.sso_config.with(|cfg| {
        cfg.as_ref().and_then(|c| {
            c.saml_metadata_url
                .split_once("/v1/auth/sso/")
                .map(|(origin, _)| origin.trim_end_matches('/').to_string())
                .filter(|s| !s.is_empty())
        })
    });
    let base =
        from_cfg.unwrap_or_else(|| store.api_base_url.get().trim_end_matches('/').to_string());
    format!("{base}/scim/v2")
}

pub(crate) fn open_workspace_enterprise_subview(store: ClientStore, sub: WsSub) {
    if matches!(sub, WsSub::Sso | WsSub::WhiteLabel) {
        live_api_ext::reset_sso_form_signals_from_config(store);
    }
    if store.is_live_connected_untracked()
        && store.sso_config.with_untracked(Option::is_none)
        && !store.sso_busy.get_untracked()
    {
        live_api_ext::fetch_workspace_sso_and_scim(store);
    }
    if settings_uses_single_column(store) {
        store.workspace_subview.set(Some(sub));
    } else {
        let ov = match sub {
            WsSub::Sso => Ov::WorkspaceSsoConfig,
            WsSub::Scim => Ov::WorkspaceScimTokens,
            WsSub::WhiteLabel => Ov::WorkspaceWhiteLabel,
        };
        batch(|| {
            if store.workspace_subview.with_untracked(Option::is_some) {
                store.force_dismiss_workspace_subview();
            }
            store.overlay.set(Some(ov));
        });
    }
}

const MAX_SCIM_ACTIVE_TOKENS: usize = 10;

/// Returns `Ok(Some(host))` for valid `https://` logo URLs, `Ok(None)` when blank,
/// or `Err(())` for invalid / non-HTTPS URLs (matching backend `validate_sso_url`).
pub(crate) fn validate_white_label_logo_url(raw: &str) -> Result<Option<String>, ()> {
    let t = raw.trim();
    if t.is_empty() {
        return Ok(None);
    }
    if t.len() > 1024 || t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(());
    }
    if !t
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
    {
        return Err(());
    }
    let rest = &t[8..];
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(());
    }
    let host = if let Some((h, port)) = authority.rsplit_once(':') {
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(());
        }
        let port_num: u16 = port.parse().map_err(|_| ())?;
        if port_num == 0 {
            return Err(());
        }
        h
    } else {
        authority
    };
    if host.is_empty()
        || !host.is_ascii()
        || !host.contains('.')
        || host.split('.').any(|label| {
            label.is_empty()
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
    {
        return Err(());
    }
    Ok(Some(host.to_ascii_lowercase()))
}

fn sso_load_failed_retry_banner(store: ClientStore, vp: ViewportProfile, touch: bool) -> View {
    ui_col(8.0)
        .test_id("sso-load-failed-banner")
        .w_full()
        .child(oarchat_dialog_banner(
            "sso-load-failed-notice",
            store.t("settingsSsoLoadFailedHint"),
            BTone::Error,
        ))
        .child(
            ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_action_button(
                    "sso-retry-load-btn",
                    Some(I::RefreshCw),
                    store.t("settingsBillingRetry"),
                    BVar::Secondary,
                    ViewportProfile {
                        is_touch: touch,
                        ..vp
                    },
                    true,
                    false,
                    false,
                    move || live_api_ext::fetch_workspace_sso_and_scim(store),
                )),
        )
}

#[derive(Clone, Copy)]
enum StatusTone {
    Green,
    Amber,
    Accent,
    Neutral,
}

fn status_pill(label: String, tone: StatusTone) -> View {
    let (bg, fg, dot) = match tone {
        StatusTone::Green => (P::green_soft(), P::green_text(), Some(P::green_dot())),
        StatusTone::Amber => (P::amber_soft(), P::amber_text(), Some(P::amber())),
        StatusTone::Accent => (P::accent_soft(), P::accent(), None),
        StatusTone::Neutral => (P::subtle(), P::ink3(), None),
    };
    let mut p = view()
        .flex_shrink_0()
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.0))
        .rounded(px(R::FULL))
        .bg(bg);
    if matches!(tone, StatusTone::Neutral) {
        p = p.border_1().border_color(P::line());
    }
    if let Some(dc) = dot {
        p = p.child(
            view()
                .flex_shrink_0()
                .w(px(6.0))
                .h(px(6.0))
                .rounded(px(R::FULL))
                .bg(dc),
        );
    }
    p.child(tsb(label, 11.0, fg).line_height(px(16.0)).truncate())
}

fn step_card(num: &'static str, title: String, children: Vec<View>) -> View {
    let badge = view()
        .flex_shrink_0()
        .w(px(20.0))
        .h(px(20.0))
        .rounded(px(R::FULL))
        .bg(P::surface())
        .border_1()
        .border_color(P::line_strong())
        .items_center()
        .justify_center()
        .child(tsb(num, 11.0, P::ink2()).tabular_nums());
    let hdr = ui_row(8.0).w_full().items_center().child(badge).child(
        tsb(title, 13.0, P::ink())
            .flex_1()
            .min_w(px(0.0))
            .line_height(px(18.0)),
    );
    let mut card = ui_col(10.0)
        .w_full()
        .p(px(14.0))
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(hdr);
    for ch in children {
        card = card.child(ch);
    }
    card
}

/// Compact 3-row progressive-disclosure card displayed on Workspace Overview.
pub(crate) fn workspace_enterprise_summary_card(
    store: ClientStore,
    vp: ViewportProfile,
    narrow_row: bool,
    is_owner: bool,
) -> View {
    let use_chevron = vp.width < 760.0;
    let body = dynamic(move || {
        let _loc = store.locale.get();
        let billing_hidden = store.is_mobile_store_billing_hidden();
        let initial_loading = store.sso_config.with(Option::is_none) && store.sso_busy.get();
        let (
            sso_entitled,
            wl_entitled,
            sso_has_draft,
            verified_cnt,
            total_domains,
            proto_raw,
            sso_enabled,
            sso_enforce,
            wl_title,
            wl_subtitle,
            wl_logo,
            wl_hide,
        ) = store.sso_config.with(|opt| match opt {
            Some(c) => {
                let draft = !c.email_domains.is_empty()
                    || !c.oidc_issuer.trim().is_empty()
                    || !c.saml_idp_entity_id.trim().is_empty();
                (
                    c.entitled_sso,
                    c.entitled_white_label,
                    draft,
                    c.verified_email_domains.len(),
                    c.email_domains.len(),
                    c.protocol.clone(),
                    c.enabled,
                    c.enforce_sso,
                    c.white_label_title.clone(),
                    c.white_label_subtitle.clone(),
                    c.white_label_logo_url.clone(),
                    c.white_label_hide_oarchat_brand,
                )
            }
            None => (
                true,
                true,
                false,
                0,
                0,
                store.sso_protocol.get_untracked(),
                false,
                false,
                String::new(),
                String::new(),
                String::new(),
                false,
            ),
        });
        let proto_lbl = if proto_raw == "saml" {
            store.tr("settingsSsoProtocolSaml")
        } else {
            store.tr("settingsSsoProtocolOidc")
        };
        let scim_cnt = store.scim_tokens.with(Vec::len);

        // SSO Row summary (strictly from committed `sso_config`, never dirty form drafts)
        let (sso_sub, sso_pill_lbl, sso_tone) = if initial_loading {
            (
                store.tr("settingsWorkspaceEnterpriseSsoSubUnconfigured"),
                store.tr("settingsWorkspaceStatusLoading"),
                StatusTone::Neutral,
            )
        } else if !sso_entitled {
            (
                if billing_hidden {
                    store.tr("settingsWorkspaceEnterpriseSsoSubUnconfigured")
                } else {
                    store.tr("settingsSsoPlanHint")
                },
                store.tr("settingsWorkspaceStatusUnavailable"),
                StatusTone::Neutral,
            )
        } else if sso_enabled {
            let v_s = verified_cnt.to_string();
            let t_s = total_domains.to_string();
            let key = if sso_enforce {
                "settingsWorkspaceEnterpriseSsoSubActiveEnforced"
            } else {
                "settingsWorkspaceEnterpriseSsoSubActive"
            };
            (
                store.tr_args(
                    key,
                    &[
                        ("protocol", &proto_lbl),
                        ("verified", &v_s),
                        ("total", &t_s),
                    ],
                ),
                store.tr("settingsWorkspaceStatusEnabled"),
                StatusTone::Green,
            )
        } else if sso_has_draft {
            (
                store.tr_args(
                    "settingsWorkspaceEnterpriseSsoSubDraft",
                    &[("protocol", &proto_lbl)],
                ),
                store.tr("settingsWorkspaceStatusDraft"),
                StatusTone::Amber,
            )
        } else {
            (
                store.tr("settingsWorkspaceEnterpriseSsoSubUnconfigured"),
                store.tr("settingsWorkspaceStatusNotConfigured"),
                StatusTone::Neutral,
            )
        };

        // SCIM Row summary
        let (scim_sub, scim_pill_lbl, scim_tone) = if initial_loading && scim_cnt == 0 {
            (
                store.tr("settingsWorkspaceEnterpriseScimSubEmpty"),
                store.tr("settingsWorkspaceStatusLoading"),
                StatusTone::Neutral,
            )
        } else if !sso_entitled {
            (
                if billing_hidden {
                    store.tr("settingsWorkspaceEnterpriseScimSubEmpty")
                } else {
                    store.tr("settingsSsoPlanHint")
                },
                store.tr("settingsWorkspaceStatusUnavailable"),
                StatusTone::Neutral,
            )
        } else if scim_cnt > 0 {
            let cnt_s = scim_cnt.to_string();
            (
                store.tr_args(
                    "settingsWorkspaceEnterpriseScimSubActive",
                    &[("count", &cnt_s)],
                ),
                store.tr("settingsWorkspaceStatusActive"),
                StatusTone::Green,
            )
        } else {
            (
                store.tr("settingsWorkspaceEnterpriseScimSubEmpty"),
                store.tr("settingsWorkspaceStatusNotConfigured"),
                StatusTone::Neutral,
            )
        };

        // White-Label Row summary (strictly from committed `sso_config`)
        let (wl_sub, wl_pill_lbl, wl_tone) = if initial_loading {
            (
                store.tr("settingsWorkspaceEnterpriseWhiteLabelSubDefault"),
                store.tr("settingsWorkspaceStatusLoading"),
                StatusTone::Neutral,
            )
        } else if !wl_entitled {
            (
                if billing_hidden {
                    store.tr("settingsWorkspaceEnterpriseWhiteLabelSubDefault")
                } else {
                    store.tr("settingsSsoWhiteLabelPlanHint")
                },
                store.tr("settingsWorkspaceStatusUnavailable"),
                StatusTone::Neutral,
            )
        } else if wl_hide {
            (
                store.tr("settingsWorkspaceEnterpriseWhiteLabelSubHidden"),
                store.tr("settingsWorkspaceStatusConfigured"),
                StatusTone::Accent,
            )
        } else if !wl_title.trim().is_empty()
            || !wl_subtitle.trim().is_empty()
            || !wl_logo.trim().is_empty()
        {
            (
                store.tr("settingsWorkspaceEnterpriseWhiteLabelSubConfigured"),
                store.tr("settingsWorkspaceStatusConfigured"),
                StatusTone::Accent,
            )
        } else {
            (
                store.tr("settingsWorkspaceEnterpriseWhiteLabelSubDefault"),
                store.tr("settingsWorkspaceStatusDefault"),
                StatusTone::Neutral,
            )
        };

        let make_trailing = |pill_lbl: String, tone: StatusTone, action_key: &'static str| {
            let mut tr = ui_row(8.0)
                .items_center()
                .child(status_pill(pill_lbl, tone));
            if !use_chevron {
                tr = tr.child(
                    view()
                        .flex_shrink_0()
                        .h(px(28.0))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line_strong())
                        .items_center()
                        .justify_center()
                        .child(tm(store.t(action_key), 12.0, P::ink())),
                );
            } else {
                tr = tr.child(tide_icon(I::ChevronRight, 15.0, P::ink3()));
            }
            tr
        };

        let rows = vec![
            notif_settings_row_with_leading(
                "ws-open-sso-row",
                Some(oarchat_icon_badge(I::KeyRound, 32.0)),
                store.tr("settingsWorkspaceEnterpriseSsoTitle"),
                Some(sso_sub),
                make_trailing(
                    sso_pill_lbl,
                    sso_tone,
                    if is_owner && sso_entitled {
                        "settingsWorkspaceActionConfigure"
                    } else {
                        "settingsWorkspaceActionView"
                    },
                ),
                narrow_row,
                Some(Box::new(move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    open_workspace_enterprise_subview(store, WsSub::Sso);
                })),
            ),
            notif_settings_row_with_leading(
                "ws-open-scim-row",
                Some(oarchat_icon_badge(I::RefreshCw, 32.0)),
                store.tr("settingsScimSectionTitle"),
                Some(scim_sub),
                make_trailing(
                    scim_pill_lbl,
                    scim_tone,
                    if sso_entitled {
                        "settingsWorkspaceActionManageTokens"
                    } else {
                        "settingsWorkspaceActionView"
                    },
                ),
                narrow_row,
                Some(Box::new(move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    open_workspace_enterprise_subview(store, WsSub::Scim);
                })),
            ),
            notif_settings_row_with_leading(
                "ws-open-whitelabel-row",
                Some(oarchat_icon_badge(I::Palette, 32.0)),
                store.tr("settingsWorkspaceEnterpriseWhiteLabelTitle"),
                Some(wl_sub),
                make_trailing(
                    wl_pill_lbl,
                    wl_tone,
                    if is_owner && wl_entitled {
                        "settingsWorkspaceActionCustomize"
                    } else {
                        "settingsWorkspaceActionView"
                    },
                ),
                narrow_row,
                Some(Box::new(move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    open_workspace_enterprise_subview(store, WsSub::WhiteLabel);
                })),
            ),
        ];

        let mut col = ui_col(8.0).w_full();
        if !sso_entitled && !billing_hidden {
            col = col.child(oarchat_dialog_banner(
                "sso-plan-required-banner",
                store.t("settingsSsoPlanHint"),
                BTone::Info,
            ));
        } else if !is_owner {
            col = col.child(oarchat_dialog_banner(
                "sso-owner-only-banner",
                store.t("settingsSsoOwnerOnlyHint"),
                BTone::Info,
            ));
        }
        col.child(notif_group_card(
            Some(store.t("settingsWorkspaceEnterpriseSectionTitle")),
            rows,
            narrow_row,
        ))
    });

    view()
        .test_id("workspace-sso-scim-section")
        .w_full()
        .child(body)
}

#[derive(Clone, Copy)]
struct SsoFieldCtx {
    store: ClientStore,
    vp: ViewportProfile,
    touch: bool,
    white_label: bool,
}

impl SsoFieldCtx {
    fn can_edit(self) -> bool {
        if self.white_label {
            workspace_can_edit_white_label(self.store)
        } else {
            workspace_can_edit_sso(self.store)
        }
    }
}

fn sso_styled_input(
    ctx: SsoFieldCtx,
    id: &str,
    sig: Signal<String>,
    ph: &str,
    masked: bool,
) -> Input {
    oarchat_ui::oarchat_input(id, sig, ph, ctx.vp, masked)
        .w_full()
        .disabled(move || !ctx.can_edit() || ctx.store.sso_busy.get())
        .opacity(move || {
            if ctx.can_edit() && !ctx.store.sso_busy.get() {
                1.0_f32
            } else {
                0.65_f32
            }
        })
}

fn sso_toggle_row(
    ctx: SsoFieldCtx,
    id: &'static str,
    sw_id: &'static str,
    lbl_key: &'static str,
    sub_key: Option<&'static str>,
    sig: Signal<bool>,
) -> View {
    let mut text_col = ui_col(2.0)
        .flex_1()
        .min_w(px(0.0))
        .child(tm(ctx.store.t(lbl_key), 13.0, P::ink()).line_height(px(20.0)));
    if let Some(sk) = sub_key {
        text_col = text_col.child(tc(ctx.store.t(sk), 11.0, P::ink3()).line_height(px(16.0)));
    }
    ui_pressable(id, move || {
        if ctx.can_edit() && !ctx.store.sso_busy.get_untracked() {
            sig.set(!sig.get_untracked());
        }
    })
    .w_full()
    .min_h(px(if ctx.touch { 44.0 } else { 36.0 }))
    .flex_row()
    .items_center()
    .justify_between()
    .gap(px(12.0))
    .opacity(move || {
        if ctx.can_edit() && !ctx.store.sso_busy.get() {
            1.0_f32
        } else {
            0.6_f32
        }
    })
    .child(text_col)
    .child(
        view()
            .flex_shrink_0()
            .child(oarchat_switch_visual(sw_id, sig)),
    )
}

/// Shared 3-step Enterprise SSO configuration form body (Desktop dialog + Mobile Level-4).
fn workspace_sso_form_body(store: ClientStore, vp: ViewportProfile, touch: bool) -> View {
    let sso_ctx = SsoFieldCtx {
        store,
        vp,
        touch,
        white_label: false,
    };
    let seg_h = if touch { 44.0 } else { 34.0 };
    let banner = dynamic(move || {
        let is_owner = workspace_is_owner(store);
        if workspace_sso_config_load_failed(store) {
            return sso_load_failed_retry_banner(store, vp, touch);
        }
        let sso_entitled = store
            .sso_config
            .with(|cfg| cfg.as_ref().is_none_or(|c| c.entitled_sso));
        if !sso_entitled && !store.is_mobile_store_billing_hidden() {
            oarchat_dialog_banner(
                "sso-dlg-plan-banner",
                store.t("settingsSsoPlanHint"),
                BTone::Info,
            )
        } else if !is_owner {
            oarchat_dialog_banner(
                "sso-dlg-readonly-banner",
                store.t("settingsSsoReadOnlyViewHint"),
                BTone::Info,
            )
        } else {
            view()
        }
    });

    // Step 1: Protocol & Enforcement
    let proto_tabs = dynamic(move || {
        let is_saml = store.sso_protocol.get() == "saml";
        let editable = workspace_can_edit_sso(store) && !store.sso_busy.get();
        let make_chip = |id: &str, key: &'static str, active: bool, target: &'static str| {
            let base = if editable {
                ui_pressable(id, move || store.sso_protocol.set(target.into()))
            } else {
                view().test_id(id).opacity(0.6)
            };
            let styled = base
                .flex_1()
                .h(px(seg_h))
                .px(px(12.0))
                .rounded(px(R::SM))
                .bg(if active {
                    P::selection_card_bg()
                } else {
                    P::subtle()
                });
            let styled = if active {
                styled.border(px(1.5)).border_color(P::selection_border())
            } else {
                styled.border_1().border_color(P::line_strong())
            };
            styled.items_center().justify_center().child(
                tsb(
                    store.t(key),
                    13.0,
                    if active { P::accent() } else { P::ink2() },
                )
                .line_height(px(18.0))
                .truncate(),
            )
        };
        ui_row(8.0)
            .w_full()
            .child(make_chip(
                "sso-proto-oidc",
                "settingsSsoProtocolOidc",
                !is_saml,
                "oidc",
            ))
            .child(make_chip(
                "sso-proto-saml",
                "settingsSsoProtocolSaml",
                is_saml,
                "saml",
            ))
    });
    let step1 = step_card(
        "1",
        store.tr("settingsSsoStep1Title"),
        vec![
            view().w_full().child(proto_tabs),
            sso_toggle_row(
                sso_ctx,
                "sso-toggle-enabled",
                "sso-enabled-switch",
                "settingsSsoEnabledLabel",
                None,
                store.sso_enabled,
            ),
            sso_toggle_row(
                sso_ctx,
                "sso-toggle-enforce",
                "sso-enforce-switch",
                "settingsSsoEnforceLabel",
                Some("settingsSsoEnforceSub"),
                store.sso_enforce,
            ),
        ],
    );

    // Step 2: Domains & DNS TXT Verification
    let domains_field = ui_col(4.0)
        .w_full()
        .child(tm(store.t("settingsSsoDomainsLabel"), 12.0, P::ink2()).line_height(px(18.0)))
        .child(sso_styled_input(
            sso_ctx,
            "sso-domains-input",
            store.sso_domains_input,
            store.t("settingsSsoDomainsPlaceholder"),
            false,
        ));
    let dns_box = dynamic(move || {
        let Some(cfg) = store.sso_config.get() else {
            return view();
        };
        if cfg.domain_verification_token.trim().is_empty() {
            return view();
        }
        let txt_val = cfg.domain_verification_token.clone();
        let txt_cp = txt_val.clone();
        let mut status_row = ui_row(6.0).w_full().flex_wrap();
        for vd in &cfg.verified_email_domains {
            status_row = status_row.child(status_pill(
                format!("{} · {}", vd, store.t("settingsSsoDomainVerifiedBadge")),
                StatusTone::Green,
            ));
        }
        for dom in &cfg.email_domains {
            if !cfg.verified_email_domains.iter().any(|v| v == dom) {
                status_row = status_row.child(status_pill(
                    format!("{} · {}", dom, store.t("settingsSsoDomainPendingBadge")),
                    StatusTone::Amber,
                ));
            }
        }
        let has_badges = !cfg.verified_email_domains.is_empty() || !cfg.email_domains.is_empty();
        let can_verify = workspace_is_owner(store) && cfg.entitled_sso && !store.sso_busy.get();
        let verify_btn = oarchat_action_button(
            "sso-verify-domains-btn",
            Some(I::Shield),
            store.t("settingsSsoVerifyDomainsBtn"),
            BVar::Secondary,
            ViewportProfile {
                is_touch: touch,
                ..vp
            },
            can_verify,
            false,
            false,
            move || live_api_ext::verify_workspace_sso_domains(store),
        );
        let mut box_v = ui_col(8.0)
            .test_id("sso-dns-verify-box")
            .w_full()
            .overflow_hidden()
            .child(
                tc(store.t("settingsSsoDomainVerifyHint"), 12.0, P::ink2())
                    .w_full()
                    .min_w(px(0.0))
                    .line_height(px(17.0)),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .p(px(8.0))
                    .rounded(px(R::SM))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .overflow_hidden()
                    .child(
                        tmono(txt_val, 12.0, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .line_height(px(17.0))
                            .truncate(),
                    )
                    .child(
                        surf_btn(
                            "sso-copy-dns-txt",
                            if touch { 44.0 } else { 30.0 },
                            10.0,
                            R::SM,
                            move || {
                                copy_clip(store, txt_cp.clone(), "settingsSsoTxtCopiedToast");
                            },
                        )
                        .flex_shrink_0()
                        .child(tm(
                            store.t("settingsSsoCopyTxtBtn"),
                            12.0,
                            P::ink(),
                        )),
                    ),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .child(if has_badges {
                        view().flex_1().min_w(px(120.0)).child(status_row)
                    } else {
                        view()
                    })
                    .child(view().flex_shrink_0().child(verify_btn)),
            );
        box_v = box_v.pt(px(2.0));
        box_v
    });
    let step2 = step_card(
        "2",
        store.tr("settingsSsoStep2Title"),
        vec![domains_field, view().w_full().child(dns_box)],
    );

    // Step 3: IdP Parameters (OIDC or SAML 2.0)
    let step3 = dynamic(move || {
        let is_saml = store.sso_protocol.get() == "saml";
        if is_saml {
            let saml_endpoints = dynamic(move || {
                let ws_slug = store
                    .active_workspace()
                    .map(|w| w.slug)
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "workspace".into());
                let base = store.api_base_url.get().trim_end_matches('/').to_string();
                let (meta_url, acs_url) = store.sso_config.with(|cfg| {
                    let meta = cfg
                        .as_ref()
                        .map(|c| c.saml_metadata_url.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| {
                            format!("{base}/v1/auth/sso/{ws_slug}/saml/metadata.xml")
                        });
                    let acs = cfg
                        .as_ref()
                        .map(|c| c.saml_acs_url.trim().to_string())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| format!("{base}/v1/auth/sso/{ws_slug}/saml/acs"));
                    (meta, acs)
                });
                let meta_cp = meta_url.clone();
                let acs_cp = acs_url.clone();
                let url_strip = |lbl_key: &'static str, btn_id: &str, url: String, cp: String| {
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t(lbl_key), 12.0, P::ink3()))
                        .child(
                            ui_row(8.0)
                                .w_full()
                                .p(px(8.0))
                                .rounded(px(R::SM))
                                .bg(P::surface())
                                .border_1()
                                .border_color(P::line())
                                .items_center()
                                .justify_between()
                                .overflow_hidden()
                                .child(
                                    tmono(url, 12.0, P::ink2())
                                        .flex_1()
                                        .min_w(px(0.0))
                                        .truncate(),
                                )
                                .child(
                                    surf_btn(
                                        btn_id,
                                        if touch { 44.0 } else { 30.0 },
                                        10.0,
                                        R::SM,
                                        move || {
                                            copy_clip(
                                                store,
                                                cp.clone(),
                                                "settingsSsoUrlCopiedToast",
                                            );
                                        },
                                    )
                                    .flex_shrink_0()
                                    .child(tm(
                                        store.t("settingsIntegrationsCopyUrlBtn"),
                                        12.0,
                                        P::ink(),
                                    )),
                                ),
                        )
                };
                ui_col(10.0)
                    .w_full()
                    .child(url_strip(
                        "settingsSsoSamlMetadataUrlLabel",
                        "sso-copy-metadata",
                        meta_url,
                        meta_cp,
                    ))
                    .child(url_strip(
                        "settingsSsoSamlAcsUrlLabel",
                        "sso-copy-acs",
                        acs_url,
                        acs_cp,
                    ))
            });

            let cert_input = input()
                .test_id("sso-saml-cert-pem")
                .multiline(true)
                .auto_correct(false)
                .submit_behavior(SubmitBehavior::Newline)
                .value(move || store.sso_saml_cert.get())
                .placeholder(
                    "-----BEGIN CERTIFICATE-----\n...\n-----END CERTIFICATE-----".to_string(),
                )
                .disabled(move || !workspace_can_edit_sso(store) || store.sso_busy.get())
                .w_full()
                .min_h(px(96.0))
                .max_h(px(160.0))
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px([R::SM, R::MD][touch as usize]))
                .bg(P::surface())
                .border_1()
                .border_color(P::line_strong())
                .hover(|s| s.border_color(P::ink4()))
                .focus(|s| s.border_color(P::accent()))
                .opacity(move || {
                    if workspace_can_edit_sso(store) && !store.sso_busy.get() {
                        1.0_f32
                    } else {
                        0.65_f32
                    }
                })
                .font_family(F::MONO)
                .text_size(px(12.0))
                .line_height(px(18.0))
                .text_color(P::ink())
                .on_change(move |next: &str| store.sso_saml_cert.set(next.to_string()));

            step_card(
                "3",
                store.tr("settingsSsoStep3SamlTitle"),
                vec![
                    view().w_full().child(saml_endpoints),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(
                            store.t("settingsSsoSamlIdpEntityLabel"),
                            12.0,
                            P::ink2(),
                        ))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-saml-idp-entity",
                            store.sso_saml_idp_entity,
                            "https://idp.example.com/metadata",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoSamlSsoUrlLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-saml-sso-url",
                            store.sso_saml_sso_url,
                            "https://idp.example.com/sso/saml",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoSamlCertLabel"), 12.0, P::ink2()))
                        .child(cert_input),
                ],
            )
        } else {
            let secret_inp = sso_styled_input(
                sso_ctx,
                "sso-oidc-client-secret",
                store.sso_oidc_client_secret,
                store.t("settingsSsoOidcSecretPlaceholder"),
                true,
            )
            .placeholder(move || {
                let has_sec = store
                    .sso_config
                    .with(|cfg| cfg.as_ref().is_some_and(|c| c.oidc_has_client_secret));
                store.tr(if has_sec {
                    "settingsSsoOidcSecretConfiguredPlaceholder"
                } else {
                    "settingsSsoOidcSecretPlaceholder"
                })
            });

            step_card(
                "3",
                store.tr("settingsSsoStep3OidcTitle"),
                vec![
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcIssuerLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-oidc-issuer",
                            store.sso_oidc_issuer,
                            "https://accounts.example.com",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcClientIdLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-oidc-client-id",
                            store.sso_oidc_client_id,
                            "oarchat-enterprise-client",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcSecretLabel"), 12.0, P::ink2()))
                        .child(secret_inp),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcAuthUrlLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-oidc-auth-url",
                            store.sso_oidc_auth_url,
                            "https://accounts.example.com/oauth2/authorize",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcTokenUrlLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-oidc-token-url",
                            store.sso_oidc_token_url,
                            "https://accounts.example.com/oauth2/token",
                            false,
                        )),
                    ui_col(4.0)
                        .w_full()
                        .child(tm(store.t("settingsSsoOidcJwksUriLabel"), 12.0, P::ink2()))
                        .child(sso_styled_input(
                            sso_ctx,
                            "sso-oidc-jwks-uri",
                            store.sso_oidc_jwks_uri,
                            "https://accounts.example.com/.well-known/jwks.json",
                            false,
                        )),
                ],
            )
        }
    });

    ui_col(12.0)
        .w_full()
        .child(banner)
        .child(step1)
        .child(step2)
        .child(step3)
}

/// Shared SCIM 2.0 Provisioning form body (Desktop dialog + Mobile Level-4).
fn workspace_scim_form_body(store: ClientStore, vp: ViewportProfile, touch: bool) -> View {
    let plan_banner = dynamic(move || {
        if workspace_sso_config_load_failed(store) {
            return sso_load_failed_retry_banner(store, vp, touch);
        }
        let entitled = store
            .sso_config
            .with(|cfg| cfg.as_ref().is_none_or(|c| c.entitled_sso));
        if !entitled && !store.is_mobile_store_billing_hidden() {
            oarchat_dialog_banner(
                "scim-plan-required-banner",
                store.t("settingsSsoPlanHint"),
                BTone::Info,
            )
        } else {
            view()
        }
    });

    let scim_endpoint_row = dynamic(move || {
        let scim_base = workspace_scim_base_url(store);
        let scim_cp = scim_base.clone();
        ui_row(8.0)
            .w_full()
            .p(px(10.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .overflow_hidden()
            .child(
                tmono(scim_base, 12.0, P::ink2())
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
            )
            .child(
                surf_btn(
                    "scim-copy-endpoint",
                    if touch { 44.0 } else { 30.0 },
                    10.0,
                    R::SM,
                    move || {
                        copy_clip(store, scim_cp.clone(), "settingsScimEndpointCopiedToast");
                    },
                )
                .flex_shrink_0()
                .child(tm(
                    store.t("settingsIntegrationsCopyUrlBtn"),
                    12.0,
                    P::ink(),
                )),
            )
    });

    let at_token_cap = computed(move || {
        store
            .scim_tokens
            .with(|l| l.len() >= MAX_SCIM_ACTIVE_TOKENS)
    });
    let scim_limit_banner = dynamic(move || {
        if workspace_can_manage_scim(store) && at_token_cap.get() {
            oarchat_dialog_banner(
                "scim-limit-banner",
                store.t("settingsScimTokenLimitReachedHint"),
                BTone::Info,
            )
        } else {
            view()
        }
    });

    let scim_iref = element_ref();
    let scim_composing = signal(false);
    let submit_scim_create = move || {
        if !workspace_can_manage_scim(store)
            || store.scim_busy.get_untracked()
            || at_token_cap.get_untracked()
        {
            return;
        }
        scim_iref.commit_composition();
        scim_composing.set(false);
        let nm = store.scim_token_name_input.get_untracked();
        live_api_ext::create_scim_token(store, nm);
    };

    let scim_name_input = oarchat_ui::oarchat_input(
        "scim-token-name-input",
        store.scim_token_name_input,
        store.t("settingsScimTokenNamePlaceholder"),
        vp,
        false,
    )
    .element_ref(&scim_iref)
    .w_full()
    .disabled(move || {
        !workspace_can_manage_scim(store) || store.scim_busy.get() || at_token_cap.get()
    })
    .opacity(move || {
        if workspace_can_manage_scim(store) && !store.scim_busy.get() && !at_token_cap.get() {
            1.0_f32
        } else {
            0.65_f32
        }
    })
    .on_composition_change(move |c: &Composition| scim_composing.set(c.composing))
    .on_key_down(move |ev: &KeyEvent| {
        if (ev.key == "Enter" || ev.key == "Return") && !ev.modifiers.shift && !scim_composing.get()
        {
            submit_scim_create();
        }
    });

    let scim_create_btn = dynamic(move || {
        let enabled =
            workspace_can_manage_scim(store) && !store.scim_busy.get() && !at_token_cap.get();
        let btn_var = if store
            .overlay
            .with(|ov| ov.is_some() && !matches!(ov, Some(Ov::WorkspaceScimTokens)))
        {
            BVar::Secondary
        } else {
            BVar::Primary
        };
        oarchat_action_button(
            "scim-create-token-btn",
            Some(I::KeyRound),
            store.t("settingsScimCreateTokenBtn"),
            btn_var,
            ViewportProfile {
                is_touch: touch,
                ..vp
            },
            enabled,
            false,
            false,
            submit_scim_create,
        )
    });

    let scim_created_banner = dynamic(move || {
        let Some(created_tok) = store.scim_last_created_token.get() else {
            return view();
        };
        let tok_cp = created_tok.clone();
        ui_col(8.0)
            .test_id("scim-created-token-banner")
            .w_full()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border(px(1.5))
            .border_color(P::selection_border())
            .overflow_hidden()
            .child(
                tsb(store.t("settingsScimOneTimeBannerHint"), 11.0, P::accent())
                    .w_full()
                    .min_w(px(0.0))
                    .line_height(px(16.0)),
            )
            .child(
                tmono(created_tok, 12.0, P::ink())
                    .w_full()
                    .min_w(px(0.0))
                    .line_height(px(17.0))
                    .truncate(),
            )
            .child(
                ui_row(8.0)
                    .w_full()
                    .flex_wrap()
                    .justify_end()
                    .child(
                        surf_btn(
                            "scim-dismiss-created-token",
                            if touch { 44.0 } else { 30.0 },
                            10.0,
                            R::SM,
                            move || store.scim_last_created_token.set(None),
                        )
                        .flex_shrink_0()
                        .child(tm(store.t("close"), 12.0, P::ink2())),
                    )
                    .child(
                        surf_btn(
                            "scim-copy-created-token",
                            if touch { 44.0 } else { 30.0 },
                            10.0,
                            R::SM,
                            move || {
                                copy_clip(store, tok_cp.clone(), "settingsScimTokenCopiedToast");
                            },
                        )
                        .flex_shrink_0()
                        .child(tm(
                            store.t("copyShortLabel"),
                            12.0,
                            P::ink(),
                        )),
                    ),
            )
    });

    let scim_tokens_list = dynamic(move || {
        let locale = store.locale.get();
        let scim_tokens = store.scim_tokens.get();
        let busy = store.scim_busy.get();
        let can_manage = workspace_can_manage_scim(store);
        let cnt_s = scim_tokens.len().to_string();
        let header = tm(
            store.tr_args("settingsScimActiveTokensHeader", &[("count", &cnt_s)]),
            12.0,
            P::ink3(),
        );
        if scim_tokens.is_empty() {
            return ui_col(6.0).w_full().child(header).child(
                view()
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .child(
                        tc(store.t("settingsScimEmptyHint"), 12.0, P::ink3())
                            .w_full()
                            .min_w(px(0.0))
                            .line_height(px(17.0)),
                    ),
            );
        }
        let mut list = ui_col(8.0).w_full().child(header);
        for tok in scim_tokens {
            let tid = tok.id;
            let tok_name = tok.name.clone();
            let used_label = match tok.last_used_at {
                Some(ts) => {
                    let formatted = format_local_short_datetime(locale, ts);
                    store.tr_args("settingsScimTokenLastUsed", &[("time", &formatted)])
                }
                None => store.tr("settingsScimTokenNeverUsed"),
            };
            let meta_line = format!("{}... · {}", tok.token_prefix, used_label);
            let revoke_btn = if busy || !can_manage {
                view()
                    .test_id(&format!("scim-revoke-{tid}"))
                    .flex_shrink_0()
                    .h(px(if touch { 44.0 } else { 30.0 }))
                    .px(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::red_soft())
                    .border_1()
                    .border_color(P::danger_border())
                    .items_center()
                    .justify_center()
                    .opacity(0.5)
                    .child(tm(store.t("siemRevokeBtn"), 12.0, P::red_text()))
            } else {
                ui_pressable(&format!("scim-revoke-{tid}"), move || {
                    store.overlay.set(Some(Ov::ConfirmRevokeScimToken {
                        token_id: tid,
                        name: tok_name.clone(),
                    }));
                })
                .flex_shrink_0()
                .h(px(if touch { 44.0 } else { 30.0 }))
                .px(px(10.0))
                .rounded(px(R::SM))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .hover(|s| s.opacity(0.92))
                .active(|s| s.opacity(0.82))
                .items_center()
                .justify_center()
                .child(tm(store.t("siemRevokeBtn"), 12.0, P::red_text()))
            };
            list = list.child(
                ui_row(8.0)
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .justify_between()
                    .overflow_hidden()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tm(tok.name, 13.0, P::ink())
                                    .line_height(px(18.0))
                                    .truncate(),
                            )
                            .child(tmono(meta_line, 11.0, P::ink3()).truncate()),
                    )
                    .child(revoke_btn),
            );
        }
        list
    });

    ui_col(12.0)
        .test_id("workspace-scim-section")
        .w_full()
        .child(plan_banner)
        .child(scim_limit_banner)
        .child(
            ui_col(4.0)
                .w_full()
                .child(tm(store.t("settingsScimEndpointLabel"), 12.0, P::ink3()))
                .child(scim_endpoint_row),
        )
        .child(
            ui_row(8.0)
                .w_full()
                .flex_wrap()
                .items_center()
                .child(view().flex_1().min_w(px(160.0)).child(scim_name_input))
                .child(view().flex_shrink_0().child(scim_create_btn)),
        )
        .child(scim_created_banner)
        .child(scim_tokens_list)
}

/// Shared White-Label Login studio body with live miniature sign-in preview.
fn workspace_white_label_form_body(
    store: ClientStore,
    vp: ViewportProfile,
    touch: bool,
    side_by_side: bool,
) -> View {
    let wl_ctx = SsoFieldCtx {
        store,
        vp,
        touch,
        white_label: true,
    };
    let banner = dynamic(move || {
        let is_owner = workspace_is_owner(store);
        if workspace_sso_config_load_failed(store) {
            return sso_load_failed_retry_banner(store, vp, touch);
        }
        let wl_blocked = store
            .sso_config
            .with(|cfg| cfg.as_ref().is_some_and(|c| !c.entitled_white_label));
        if wl_blocked && !store.is_mobile_store_billing_hidden() {
            oarchat_dialog_banner(
                "sso-wl-plan-hint",
                store.t("settingsSsoWhiteLabelPlanHint"),
                BTone::Info,
            )
        } else if !is_owner {
            oarchat_dialog_banner(
                "sso-wl-readonly-banner",
                store.t("settingsSsoWhiteLabelReadOnlyViewHint"),
                BTone::Info,
            )
        } else {
            view()
        }
    });

    let logo_err_banner = dynamic(move || {
        let raw = store.sso_wl_logo.get();
        if validate_white_label_logo_url(&raw).is_err() {
            oarchat_dialog_banner(
                "sso-wl-logo-url-error",
                store.t("settingsSsoWhiteLabelLogoInvalidUrl"),
                BTone::Error,
            )
        } else {
            view()
        }
    });

    let fields = ui_col(12.0)
        .w_full()
        .child(
            ui_col(4.0)
                .w_full()
                .child(tm(
                    store.t("settingsSsoWhiteLabelNameLabel"),
                    12.0,
                    P::ink2(),
                ))
                .child(sso_styled_input(
                    wl_ctx,
                    "sso-wl-title-input",
                    store.sso_wl_title,
                    store.t("settingsSsoWhiteLabelNameLabel"),
                    false,
                )),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(tm(
                    store.t("settingsSsoWhiteLabelSubLabel"),
                    12.0,
                    P::ink2(),
                ))
                .child(sso_styled_input(
                    wl_ctx,
                    "sso-wl-sub-input",
                    store.sso_wl_subtitle,
                    store.t("settingsSsoWhiteLabelSubLabel"),
                    false,
                )),
        )
        .child(
            ui_col(4.0)
                .w_full()
                .child(tm(
                    store.t("settingsSsoWhiteLabelLogoLabel"),
                    12.0,
                    P::ink2(),
                ))
                .child(sso_styled_input(
                    wl_ctx,
                    "sso-wl-logo-input",
                    store.sso_wl_logo,
                    "https://cdn.example.com/logo.png",
                    false,
                ))
                .child(logo_err_banner),
        )
        .child(sso_toggle_row(
            wl_ctx,
            "sso-wl-hide-brand-toggle",
            "sso-wl-hide-brand-switch",
            "settingsSsoWhiteLabelHideBrandLabel",
            None,
            store.sso_wl_hide_brand,
        ));

    let live_preview = dynamic(move || {
        let ws_fallback = store
            .active_workspace()
            .map(|w| w.name)
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "OarChat".to_string());
        let title_raw = store.sso_wl_title.get();
        let display_title = if title_raw.trim().is_empty() {
            ws_fallback
        } else {
            title_raw.trim().to_string()
        };
        let sub_raw = store.sso_wl_subtitle.get();
        let display_sub = if sub_raw.trim().is_empty() {
            store.tr("settingsSsoWhiteLabelPreviewFallbackSub")
        } else {
            sub_raw.trim().to_string()
        };
        let logo_raw = store.sso_wl_logo.get();
        let custom_logo_host = validate_white_label_logo_url(&logo_raw).ok().flatten();
        let hide_brand = store.sso_wl_hide_brand.get();

        let mut card = ui_col(8.0)
            .w_full()
            .p(px(16.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .items_center()
            .overflow_hidden()
            .child(workspace_monogram_badge(&display_title, 38.0, false))
            .child(
                tb(display_title, 14.0, P::ink())
                    .line_height(px(20.0))
                    .truncate(),
            )
            .child(tc(display_sub, 11.0, P::ink3()).line_height(px(16.0)));
        if let Some(host) = custom_logo_host {
            card = card.child(
                view()
                    .test_id("sso-wl-preview-logo-badge")
                    .max_w_full()
                    .overflow_hidden()
                    .child(status_pill(
                        store.tr_args("settingsSsoWhiteLabelPreviewCustomLogo", &[("host", &host)]),
                        StatusTone::Accent,
                    )),
            );
        }
        card = card
            .child(
                view()
                    .w_full()
                    .h(px(28.0))
                    .mt(px(4.0))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line()),
            )
            .child(
                view()
                    .w_full()
                    .h(px(30.0))
                    .rounded(px(R::XS))
                    .bg(P::brand_surface())
                    .items_center()
                    .justify_center()
                    .px(px(8.0))
                    .child(
                        tsb(
                            store.t("settingsSsoWhiteLabelPreviewCta"),
                            11.0,
                            P::on_brand(),
                        )
                        .truncate(),
                    ),
            );
        if !hide_brand {
            card = card.child(
                tc(
                    store.t("settingsSsoWhiteLabelPreviewPoweredBy"),
                    11.0,
                    P::ink4(),
                )
                .pt(px(2.0)),
            );
        }

        ui_col(10.0)
            .test_id("sso-wl-live-preview")
            .w_full()
            .p(px(14.0))
            .rounded(px(R::MD))
            .bg(P::canvas())
            .border_1()
            .border_color(P::line())
            .items_center()
            .overflow_hidden()
            .child(tsb(
                store.t("settingsSsoWhiteLabelPreviewTitle"),
                11.0,
                P::ink3(),
            ))
            .child(card)
    });

    let content = if side_by_side {
        ui_row(16.0)
            .w_full()
            .items_start()
            .child(view().flex_1().min_w(px(0.0)).child(fields))
            .child(view().flex_shrink_0().w(px(236.0)).child(live_preview))
    } else {
        ui_col(14.0).w_full().child(fields).child(live_preview)
    };

    ui_col(12.0)
        .test_id("sso-white-label-section")
        .w_full()
        .child(banner)
        .child(content)
}

/// Desktop centered dialog for Enterprise SSO (3-step editor).
pub(crate) fn overlay_workspace_sso(store: ClientStore, vp: ViewportProfile) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let close = move || {
        if !store.sso_busy.get_untracked() {
            store.close_overlay();
        }
    };
    let footer = dynamic(move || {
        let busy = store.sso_busy.get();
        let can_save = workspace_can_edit_sso(store) && !busy;
        ui_row(8.0)
            .child(oarchat_action_button(
                "dlg-sso-close",
                None,
                store.t("close"),
                BVar::Secondary,
                vp,
                !busy,
                false,
                false,
                close,
            ))
            .child(oarchat_action_button(
                "sso-save-btn",
                None,
                store.t("settingsSsoSaveBtn"),
                if store
                    .overlay
                    .with(|ov| ov.is_some() && !matches!(ov, Some(Ov::WorkspaceSsoConfig)))
                {
                    BVar::Secondary
                } else {
                    BVar::Primary
                },
                vp,
                can_save,
                false,
                false,
                move || live_api_ext::save_workspace_sso(store),
            ))
    });
    let sub = tc(
        store.tr("settingsWorkspaceEnterpriseSsoSubUnconfigured"),
        12.0,
        P::ink3(),
    )
    .line_height(px(18.0));
    oarchat_rich_dialog_reactive(
        "dlg-workspace-sso",
        Some((I::KeyRound, ITone::Accent)),
        store.tr("settingsWorkspaceEnterpriseSsoTitle"),
        Some(sub.into_element()),
        640.0,
        vp,
        move || !store.sso_busy.get(),
        close,
        workspace_sso_form_body(store, vp, touch),
        None,
        footer,
    )
}

/// Desktop centered dialog for SCIM 2.0 Provisioning tokens.
pub(crate) fn overlay_workspace_scim(store: ClientStore, vp: ViewportProfile) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let close = move || {
        if !store.scim_busy.get_untracked() {
            batch(|| {
                store.scim_last_created_token.set(None);
                store.scim_token_name_input.set(String::new());
            });
            store.close_overlay();
        }
    };
    let footer = dynamic(move || {
        let busy = store.scim_busy.get();
        oarchat_action_button(
            "dlg-scim-close",
            None,
            store.t("done"),
            BVar::Secondary,
            vp,
            !busy,
            false,
            false,
            close,
        )
    });
    let sub = tc(store.tr("settingsScimSectionSub"), 12.0, P::ink3()).line_height(px(18.0));
    oarchat_rich_dialog_reactive(
        "dlg-workspace-scim",
        Some((I::RefreshCw, ITone::Neutral)),
        store.tr("settingsScimSectionTitle"),
        Some(sub.into_element()),
        540.0,
        vp,
        move || !store.scim_busy.get(),
        close,
        workspace_scim_form_body(store, vp, touch),
        None,
        footer,
    )
}

/// Desktop centered dialog for White-Label Login studio with live preview.
pub(crate) fn overlay_workspace_white_label(store: ClientStore, vp: ViewportProfile) -> View {
    let touch = vp.is_touch || vp.is_compact_overlay();
    let side_by_side = !vp.is_compact_overlay() && vp.width >= 680.0;
    let close = move || {
        if !store.sso_busy.get_untracked() {
            store.close_overlay();
        }
    };
    let footer = dynamic(move || {
        let busy = store.sso_busy.get();
        let logo_valid = store
            .sso_wl_logo
            .with(|u| validate_white_label_logo_url(u).is_ok());
        let can_save = workspace_can_edit_white_label(store) && !busy && logo_valid;
        ui_row(8.0)
            .child(oarchat_action_button(
                "dlg-wl-close",
                None,
                store.t("close"),
                BVar::Secondary,
                vp,
                !busy,
                false,
                false,
                close,
            ))
            .child(oarchat_action_button(
                "sso-wl-save-btn",
                None,
                store.t("settingsSsoWhiteLabelSaveBtn"),
                if store
                    .overlay
                    .with(|ov| ov.is_some() && !matches!(ov, Some(Ov::WorkspaceWhiteLabel)))
                {
                    BVar::Secondary
                } else {
                    BVar::Primary
                },
                vp,
                can_save,
                false,
                false,
                move || live_api_ext::save_workspace_white_label(store),
            ))
    });
    let title_key = if store.is_mobile_store_billing_hidden_untracked() {
        "settingsWorkspaceEnterpriseWhiteLabelTitle"
    } else {
        "settingsSsoWhiteLabelTitle"
    };
    let sub = tc(
        store.tr("settingsWorkspaceEnterpriseWhiteLabelSubDefault"),
        12.0,
        P::ink3(),
    )
    .line_height(px(18.0));
    oarchat_rich_dialog_reactive(
        "dlg-workspace-white-label",
        Some((I::Palette, ITone::Neutral)),
        store.tr(title_key),
        Some(sub.into_element()),
        660.0,
        vp,
        move || !store.sso_busy.get(),
        close,
        workspace_white_label_form_body(store, vp, touch, side_by_side),
        None,
        footer,
    )
}

/// Mobile Level-4 drill-down screen (`MobileRoute::WorkspaceSubView` & compact `settings_view`).
pub fn mobile_workspace_subview(store: ClientStore) -> View {
    let hdr = dynamic(move || {
        let _loc = store.locale.get();
        let sub = store.workspace_subview.get().unwrap_or(WsSub::Sso);
        let ttl_key = match sub {
            WsSub::Sso => "settingsWorkspaceEnterpriseSsoTitle",
            WsSub::Scim => "settingsScimSectionTitle",
            WsSub::WhiteLabel => "settingsWorkspaceEnterpriseWhiteLabelTitle",
        };
        let ttl = tb(store.tr(ttl_key), T::TITLE, P::ink());
        let back_cb = move || {
            if store.is_workspace_subview_busy_untracked() {
                return;
            }
            store.pop_mobile_screen(move || {
                let _ = store.dismiss_workspace_subview();
            });
        };
        mobile_top_bar(store, "ws-subview-back", back_cb, ttl, None)
    });

    let body = dynamic(move || {
        let vp = store.viewport.get();
        let _loc = store.locale.get();
        let sub = store.workspace_subview.get().unwrap_or(WsSub::Sso);
        match sub {
            WsSub::Sso => workspace_sso_form_body(store, vp, true),
            WsSub::Scim => workspace_scim_form_body(store, vp, true),
            WsSub::WhiteLabel => workspace_white_label_form_body(store, vp, true, false),
        }
    });

    let sticky_footer = dynamic(move || {
        let vp = store.viewport.get();
        let _loc = store.locale.get();
        let sub = store.workspace_subview.get().unwrap_or(WsSub::Sso);
        let busy = store.sso_busy.get();
        let (btn_id, lbl_key, enabled, is_wl) = match sub {
            WsSub::Sso => (
                "sso-save-btn",
                "settingsSsoSaveBtn",
                workspace_can_edit_sso(store) && !busy,
                false,
            ),
            WsSub::WhiteLabel => {
                let logo_valid = store
                    .sso_wl_logo
                    .with(|u| validate_white_label_logo_url(u).is_ok());
                (
                    "sso-wl-save-btn",
                    "settingsSsoWhiteLabelSaveBtn",
                    workspace_can_edit_white_label(store) && !busy && logo_valid,
                    true,
                )
            }
            WsSub::Scim => return view(),
        };
        view()
            .flex_shrink_0()
            .w_full()
            .px(px(16.0))
            .pt(px(12.0))
            .pb(move || {
                let kb = keyboard_height().0.max(0.0);
                let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                px(if kb > 0.0 { 12.0 } else { 16.0 + sb })
            })
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .child(oarchat_action_button(
                btn_id,
                None,
                store.t(lbl_key),
                if store.overlay.get().is_some() {
                    BVar::Secondary
                } else {
                    BVar::Primary
                },
                ViewportProfile {
                    is_touch: true,
                    ..vp
                },
                enabled,
                true,
                false,
                move || {
                    if is_wl {
                        live_api_ext::save_workspace_white_label(store);
                    } else {
                        live_api_ext::save_workspace_sso(store);
                    }
                },
            ))
    });

    let wrap = view()
        .w_full()
        .pt(px(14.0))
        .pl(move || px(16.0 + store.viewport_chrome_memo.get().safe_left))
        .pr(move || px(16.0 + store.viewport_chrome_memo.get().safe_right))
        .pb(move || {
            let has_footer = !matches!(store.workspace_subview.get(), Some(WsSub::Scim));
            let kb = keyboard_height().0.max(0.0);
            let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
            px(if has_footer || kb > 0.0 {
                24.0
            } else {
                24.0 + sb
            })
        })
        .child(body);

    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(wrap);

    view()
        .test_id("mobile-workspace-subview")
        .size_full()
        .bg(P::canvas())
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .child(hdr)
        .child(sc)
        .child(sticky_footer)
}
