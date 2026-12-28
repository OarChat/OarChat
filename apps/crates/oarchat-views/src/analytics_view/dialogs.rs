//! Centered Dialogs & Destructive Confirmations for OarChat Pulse.
//!
//! Strictly complies with `DESIGN_SYSTEM.md §7`:
//! - All forms & destructive confirmations use centered `oarchat_dialog_dismissible` or
//!   `oarchat_confirm_dialog` (Cancel auto-focused on destructive actions).
//! - Settings dialog edits ONLY rollback-safe draft signals; Cancel discards cleanly.
//! - Zero hardcoded colors, zero raw CJK, `.bounces(false)` on all scrolls.

use crate::analytics_api;
use crate::analytics_state::AnalyticsModal;
use crate::state::ClientStore;
use nsh_core::element::ClipboardWrite;
use nsh_core::prelude::*;
use oarchat_theme::{OpsToastTone, TideRadius as R, TideTypography as T};
use oarchat_ui::{
    OarChatButtonVariant as V, TideAdaptivePalette as P, TideIcon as I, ViewportProfile,
    oarchat_action_button, oarchat_button, oarchat_confirm_dialog, oarchat_dialog_dismissible,
    oarchat_input, oarchat_switch, tide_icon, ui_card, ui_col, ui_divider, ui_pressable, ui_row,
    ui_txt,
};

fn copy_text(store: ClientStore, val: String) {
    let write = set_clipboard_text(val);
    crate::live_api::spawn_app(async move {
        if !matches!(write.await, ClipboardWrite::Failed) {
            store.show_toast(store.tr("pulseCopySuccess"), OpsToastTone::Info);
        }
    });
}

fn escape_html_attr(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_caddy_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c.is_control() => {}
            _ => out.push(ch),
        }
    }
    out
}

fn sanitize_caddy_upstream(s: &str) -> String {
    s.chars()
        .filter(|&c| !c.is_whitespace() && !c.is_control() && !matches!(c, '{' | '}' | '"' | '\''))
        .collect()
}

fn build_alert_channel_picker(
    store: ClientStore,
    id_prefix: &'static str,
    target_sig: Signal<Option<uuid::Uuid>>,
    vp: ViewportProfile,
) -> AnyElement {
    let min_row_h = if vp.is_touch { 44.0 } else { 32.0 };
    dynamic(move || {
        let channels = store.ordered_regular_channels();
        let selected = target_sig
            .get()
            .filter(|cid| channels.iter().any(|c| c.id == *cid));
        let mut list = ui_col(4.0).w_full();

        let none_active = selected.is_none();
        list = list.child(
            ui_pressable(&format!("{id_prefix}-none"), move || {
                target_sig.set(None);
            })
            .w_full()
            .min_h(px(min_row_h))
            .px(px(10.0))
            .rounded(px(R::SM))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .bg(if none_active {
                P::accent_soft()
            } else {
                P::subtle()
            })
            .child(ui_txt(
                store.tr("pulseAlertChannelNone"),
                T::SUBHEAD,
                if none_active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                },
                if none_active { P::accent() } else { P::ink2() },
            )),
        );

        for ch in &channels {
            let cid = ch.id;
            let active = Some(cid) == selected;
            list = list.child(
                ui_pressable(&format!("{id_prefix}-{cid}"), move || {
                    target_sig.set(Some(cid));
                })
                .w_full()
                .min_h(px(min_row_h))
                .px(px(10.0))
                .rounded(px(R::SM))
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .bg(if active {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .child(tide_icon(I::Hash, 14.0, P::ink3()))
                .child(ui_txt(
                    ch.name.clone(),
                    T::SUBHEAD,
                    if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    },
                    if active { P::accent() } else { P::ink() },
                )),
            );
        }

        scroll()
            .max_h(px(140.0))
            .w_full()
            .bounces(false)
            .child(list)
    })
}

fn build_two_option_pills(
    id_prefix: &'static str,
    target_sig: Signal<String>,
    opt_a: (&'static str, String),
    opt_b: (&'static str, String),
    vp: ViewportProfile,
) -> AnyElement {
    let min_h = if vp.is_touch { 44.0 } else { 32.0 };
    dynamic(move || {
        let cur = target_sig.get().to_ascii_lowercase();
        let (val_a, ref label_a) = opt_a;
        let (val_b, ref label_b) = opt_b;
        let a_active = cur != val_b;
        let make_pill = |id: String, val: &'static str, label: String, active: bool| {
            ui_pressable(&id, move || {
                target_sig.set(val.to_string());
            })
            .flex_1()
            .min_h(px(min_h))
            .px(px(10.0))
            .rounded(px(R::SM))
            .border_1()
            .border_color(if active {
                P::selection_border()
            } else {
                P::line()
            })
            .bg(if active { P::surface() } else { P::subtle() })
            .items_center()
            .justify_center()
            .child(ui_txt(
                label,
                T::CAPTION,
                if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                },
                if active { P::ink() } else { P::ink2() },
            ))
        };
        ui_row(8.0)
            .w_full()
            .child(make_pill(
                format!("{id_prefix}-{val_a}"),
                val_a,
                label_a.clone(),
                a_active,
            ))
            .child(make_pill(
                format!("{id_prefix}-{val_b}"),
                val_b,
                label_b.clone(),
                !a_active,
            ))
    })
}

fn code_block_box(store: ClientStore, id: &str, code: String, vp: ViewportProfile) -> View {
    let for_copy = code.clone();
    let copy_btn = oarchat_button(id, store.tr("pulseCopy"), V::Secondary, vp, move || {
        copy_text(store, for_copy.clone())
    });
    ui_col(8.0)
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::code_surface())
        .border_1()
        .border_color(P::line())
        .child(
            text(code)
                .text_size(px(T::CAPTION))
                .line_height(px(T::CAPTION_LINE_HEIGHT_PX))
                .text_color(P::ink())
                .selectable(true),
        )
        .child(ui_row(8.0).justify_end().child(copy_btn))
}

/// Returns `AnyElement` directly (mirroring `panels::active_overlay_layer`) without a 0pt-tall
/// `Position::Relative` wrapper view so every `.absolute().inset_0()` modal fills the viewport cleanly (Critical #5).
///
/// Outer `dynamic` subscribes ONLY to `an.modal` + locale + coarse layout flags and constructs
/// modal shells inside `untracked(...)` so fine-grained state/input changes never replay dialog
/// entrance animations or blur focused text inputs (Round-2 Low #21 & #22).
pub fn render_analytics_modal(store: ClientStore) -> AnyElement {
    let layout_key = computed(move || {
        let vf = store.viewport_flags_memo.get();
        let chrome = store.viewport_chrome_memo.get();
        (
            vf.is_touch,
            vf.is_compact_overlay,
            vf.text_scale_pct,
            chrome.controls_side,
        )
    });
    dynamic(move || {
        let is_guest = store.is_workspace_guest();
        let modal = store.analytics.modal.get();
        let (_lk, _loc) = (layout_key.get(), store.locale.get());
        if is_guest {
            store.analytics.clear_for_guest_downgrade();
            return view().key("pulse-modal-none");
        }
        if modal == AnalyticsModal::None {
            return view().key("pulse-modal-none");
        }
        let vp = store.viewport.get_untracked();
        let disc = std::mem::discriminant(&modal);
        let key = match &modal {
            AnalyticsModal::ConfirmBlocklist {
                ip_subnet_hash,
                fp_hash,
                ..
            } => format!("pulse-modal-bl-{ip_subnet_hash}-{fp_hash}"),
            AnalyticsModal::ConfirmRevokeToken(tid) => format!("pulse-modal-rev-tok-{tid}"),
            AnalyticsModal::ConfirmDeleteFunnel(fid) => format!("pulse-modal-del-fn-{fid}"),
            _ => format!("pulse-modal-{disc:?}"),
        };

        // Bind Escape key like `panels::active_overlay_layer` so pressing Esc closes the active
        // Pulse dialog with full secret/draft cleanup without leaking to underlying UI (Round-2 Low #21).
        on_key_with(
            "Escape",
            KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            },
            move |_| {
                if !store.is_escape_consumed_untracked() && store.analytics.dismiss_active_modal() {
                    store.mark_escape_consumed();
                }
            },
        );

        untracked(|| render_modal_content(store, vp, modal)).key(key)
    })
}

fn render_modal_content(store: ClientStore, vp: ViewportProfile, modal: AnalyticsModal) -> View {
    let an = store.analytics;
    let dismiss = move || {
        an.dismiss_active_modal();
    };
    let close = move || {
        an.close_modal();
    };
    match modal {
        AnalyticsModal::None => view().key("pulse-modal-none"),
        AnalyticsModal::CreateSite => {
            let name_ref = element_ref();
            let dom_ref = element_ref();
            let name_in = oarchat_input(
                "pulse-create-name",
                an.create_name,
                &store.tr("pulseCreateSiteNamePlaceholder"),
                vp,
                false,
            )
            .element_ref(&name_ref);
            let dom_in = oarchat_input(
                "pulse-create-domains",
                an.create_domains,
                &store.tr("pulseCreateSiteDomainsPlaceholder"),
                vp,
                false,
            )
            .element_ref(&dom_ref);
            let cf_row = ui_row(10.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    ui_col(2.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(ui_txt(
                            store.tr("pulseSettingsConsentFreeLabel"),
                            T::SUBHEAD,
                            FontWeight::MEDIUM,
                            P::ink(),
                        ))
                        .child(ui_txt(
                            store.tr("pulseSettingsConsentFreeDesc"),
                            T::CAPTION,
                            FontWeight::NORMAL,
                            P::ink3(),
                        )),
                )
                .child(oarchat_switch(
                    "pulse-create-cf",
                    an.create_consent_free,
                    |_| {},
                ));

            let body = scroll().max_h(px(420.0)).w_full().bounces(false).child(
                ui_col(12.0)
                    .w_full()
                    .child(ui_txt(
                        store.tr("pulseSettingsNameLabel"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ))
                    .child(name_in)
                    .child(ui_txt(
                        store.tr("pulseSettingsDomainsLabel"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ))
                    .child(dom_in)
                    .child(cf_row)
                    .child(ui_divider())
                    .child(ui_txt(
                        store.tr("pulseAlertChannelLabel"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::ink2(),
                    ))
                    .child(build_alert_channel_picker(
                        store,
                        "pulse-create-alert-ch",
                        an.create_linked_channel_id,
                        vp,
                    ))
                    .child(
                        ui_row(10.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .child(ui_txt(
                                store.tr("pulsePushAlertsLabel"),
                                T::SUBHEAD,
                                FontWeight::MEDIUM,
                                P::ink(),
                            ))
                            .child(oarchat_switch(
                                "pulse-create-push-alerts",
                                an.create_push_alerts,
                                |_| {},
                            )),
                    ),
            );

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-create-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    close,
                ))
                .child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-create-submit",
                        None,
                        store.tr("pulseCreateSiteSubmit"),
                        V::Primary,
                        vp,
                        !an.create_site_busy.get(),
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            dom_ref.commit_composition();
                            analytics_api::create_site(store);
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-create",
                &store.tr("pulseCreateSiteTitle"),
                None,
                vp,
                || true,
                close,
                body,
                footer,
            )
        }
        AnalyticsModal::CreateFunnel => {
            let fname_ref = element_ref();
            let fsteps_ref = element_ref();
            let fname_in = oarchat_input(
                "pulse-funnel-name",
                an.funnel_name_in,
                &store.tr("pulseFunnelNamePlaceholder"),
                vp,
                false,
            )
            .element_ref(&fname_ref);
            let fsteps_in = oarchat_input(
                "pulse-funnel-steps",
                an.funnel_steps_in,
                &store.tr("pulseFunnelStepsPlaceholder"),
                vp,
                false,
            )
            .multiline(true)
            .submit_behavior(SubmitBehavior::Newline)
            .min_h(px(76.0))
            .py(px(8.0))
            .element_ref(&fsteps_ref);

            let body = ui_col(12.0)
                .w_full()
                .child(ui_txt(
                    store.tr("pulseFunnelNameLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(fname_in)
                .child(ui_txt(
                    store.tr("pulseFunnelStepsLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(fsteps_in);

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-funnel-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    close,
                ))
                .child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-funnel-submit",
                        None,
                        store.tr("pulseFunnelCreateSubmit"),
                        V::Primary,
                        vp,
                        !an.funnel_busy.get(),
                        false,
                        false,
                        move || {
                            fname_ref.commit_composition();
                            fsteps_ref.commit_composition();
                            analytics_api::create_funnel(store);
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-create-funnel",
                &store.tr("pulseFunnelCreateTitle"),
                None,
                vp,
                || true,
                close,
                body,
                footer,
            )
        }
        AnalyticsModal::Settings => {
            let is_admin = store.is_workspace_admin_or_owner();
            let is_settings_ready = move || {
                let live = store.live_mode.get();
                if !live {
                    return true;
                }
                let active_site_id = an.active_site_id.get();
                let loaded_draft_id = an.settings_draft_loaded_site_id.get();
                let fetched_settings = an.site_settings.get();
                active_site_id.as_deref().is_some_and(|sid| {
                    loaded_draft_id.as_deref() == Some(sid)
                        && fetched_settings
                            .as_ref()
                            .is_some_and(|st| st.site_id == sid)
                })
            };

            let name_ref = element_ref();
            let dom_ref = element_ref();
            let tz_ref = element_ref();
            let adclient_ref = element_ref();
            let ag_timeout_ref = element_ref();
            let retain_ref = element_ref();
            let ai_url_ref = element_ref();
            let ai_model_ref = element_ref();
            let ai_key_ref = element_ref();

            let name_in = oarchat_input(
                "pulse-set-name",
                an.settings_name_in,
                &store.tr("pulseSettingsNameLabel"),
                vp,
                false,
            )
            .element_ref(&name_ref);
            let dom_in = oarchat_input(
                "pulse-set-domains",
                an.settings_domains_in,
                &store.tr("pulseSettingsDomainsLabel"),
                vp,
                false,
            )
            .element_ref(&dom_ref);
            let tz_in = oarchat_input(
                "pulse-set-timezone",
                an.settings_timezone_in,
                "UTC",
                vp,
                false,
            )
            .element_ref(&tz_ref);
            let adclient_in = oarchat_input(
                "pulse-set-adclient",
                an.settings_adclient_in,
                "ca-pub-0000000000000000",
                vp,
                false,
            )
            .element_ref(&adclient_ref);
            let ag_timeout_in = oarchat_input(
                "pulse-set-adguard-timeout",
                an.settings_adguard_timeout_in,
                "350",
                vp,
                false,
            )
            .element_ref(&ag_timeout_ref);
            let retain_in = oarchat_input(
                "pulse-set-retain-days",
                an.settings_retain_days_in,
                "90",
                vp,
                false,
            )
            .element_ref(&retain_ref);
            let ai_url_in = oarchat_input(
                "pulse-set-ai-url",
                an.settings_ai_base_in,
                "https://api.openai.com/v1",
                vp,
                false,
            )
            .element_ref(&ai_url_ref);
            let ai_model_in = oarchat_input(
                "pulse-set-ai-model",
                an.settings_ai_model_in,
                "gpt-4o-mini",
                vp,
                false,
            )
            .element_ref(&ai_model_ref);
            let ai_key_in = oarchat_input(
                "pulse-set-ai-key",
                an.settings_ai_key_in,
                "sk-...",
                vp,
                true,
            )
            .element_ref(&ai_key_ref);

            // Fixed-height status slot keeps inputs anchored and prevents blur/layout jump when `/settings` loads (Round-2 Low #22).
            let loading_slot = view().w_full().min_h(px(18.0)).child(dynamic(move || {
                if let Some(err_msg) = an.settings_error.get() {
                    ui_row(8.0)
                        .test_id("pulse-settings-load-error")
                        .w_full()
                        .p(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::red_soft())
                        .border_1()
                        .border_color(P::danger_border())
                        .items_center()
                        .justify_between()
                        .child(
                            ui_txt(err_msg, T::CAPTION, FontWeight::MEDIUM, P::red_text())
                                .flex_1()
                                .min_w(px(0.0)),
                        )
                        .child(oarchat_button(
                            "pulse-settings-retry",
                            store.tr("pulseRetry"),
                            V::Secondary,
                            vp,
                            move || analytics_api::load_site_settings_for_modal(store),
                        ))
                } else if !is_settings_ready() {
                    view().w_full().child(ui_txt(
                        store.tr("pulseLoadingSettings"),
                        T::CAPTION,
                        FontWeight::MEDIUM,
                        P::amber_text(),
                    ))
                } else {
                    view().h(px(0.0))
                }
            }));

            let mut body = ui_col(10.0)
                .w_full()
                .child(loading_slot)
                .child(ui_txt(
                    store.tr("pulseSettingsNameLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(name_in)
                .child(ui_txt(
                    store.tr("pulseSettingsDomainsLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(dom_in)
                .child(ui_txt(
                    store.tr("pulseSettingsTimezoneLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(tz_in)
                .child(ui_txt(
                    store.tr("pulseSettingsAdclientLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(adclient_in)
                .child(ui_txt(
                    store.tr("pulseSettingsAdguardTimeoutLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ag_timeout_in)
                .child(ui_txt(
                    store.tr("pulseSettingsRetainDaysLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(retain_in)
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(
                            ui_col(2.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .child(ui_txt(
                                    store.tr("pulseSettingsConsentFreeLabel"),
                                    T::SUBHEAD,
                                    FontWeight::MEDIUM,
                                    P::ink(),
                                ))
                                .child(ui_txt(
                                    store.tr("pulseSettingsConsentFreeDesc"),
                                    T::CAPTION,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                )),
                        )
                        .child(oarchat_switch(
                            "pulse-set-cf",
                            an.settings_consent_free_in,
                            |_| {},
                        )),
                )
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("pulseSettingsHoneypotLabel"),
                            T::SUBHEAD,
                            FontWeight::MEDIUM,
                            P::ink(),
                        ))
                        .child(oarchat_switch(
                            "pulse-set-hp",
                            an.settings_honeypot_in,
                            |_| {},
                        )),
                )
                .child(ui_divider())
                .child(ui_txt(
                    store.tr("pulseAlertChannelLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(build_alert_channel_picker(
                    store,
                    "pulse-set-alert-ch",
                    an.settings_linked_channel_id_in,
                    vp,
                ))
                .child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(ui_txt(
                            store.tr("pulsePushAlertsLabel"),
                            T::SUBHEAD,
                            FontWeight::MEDIUM,
                            P::ink(),
                        ))
                        .child(oarchat_switch(
                            "pulse-set-push-alerts",
                            an.settings_push_alerts_in,
                            |_| {},
                        )),
                )
                .child(ui_divider())
                .child(ui_txt(
                    store.tr("pulseSettingsAiProviderLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(build_two_option_pills(
                    "pulse-set-ai-provider",
                    an.settings_ai_provider_in,
                    ("openai", store.tr("pulseSettingsAiProviderOpenai")),
                    ("anthropic", store.tr("pulseSettingsAiProviderAnthropic")),
                    vp,
                ))
                .child(ui_txt(
                    store.tr("pulseSettingsAiLangLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(build_two_option_pills(
                    "pulse-set-ai-lang",
                    an.settings_ai_lang_in,
                    ("en", store.tr("pulseSettingsAiLangEn")),
                    ("zh", store.tr("pulseSettingsAiLangZh")),
                    vp,
                ))
                .child(ui_txt(
                    store.tr("pulseSettingsAiBaseUrlLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ai_url_in)
                .child(ui_txt(
                    store.tr("pulseSettingsAiModelLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ai_model_in)
                .child(ui_txt(
                    store.tr("pulseSettingsAiKeyLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ai_key_in)
                .child(dynamic(move || {
                    let has_saved_key = an
                        .site_settings
                        .get()
                        .zip(an.active_site_id.get())
                        .is_some_and(|(st, sid)| st.site_id == sid && st.ai_has_api_key);
                    if has_saved_key {
                        ui_col(6.0)
                            .w_full()
                            .child(ui_txt(
                                store.tr("pulseSettingsAiKeySavedHint"),
                                T::CAPTION,
                                FontWeight::NORMAL,
                                P::green_text(),
                            ))
                            .child(
                                ui_row(8.0)
                                    .w_full()
                                    .items_center()
                                    .justify_between()
                                    .child(ui_txt(
                                        store.tr("pulseSettingsAiKeyClearLabel"),
                                        T::SUBHEAD,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    ))
                                    .child(oarchat_switch(
                                        "pulse-set-clear-ai-key",
                                        an.settings_clear_ai_key_in,
                                        |_| {},
                                    )),
                            )
                    } else {
                        view().h(px(0.0))
                    }
                }));

            if is_admin {
                body = body.child(ui_divider()).child(oarchat_button(
                    "pulse-set-delete-site",
                    store.tr("pulseSettingsDeleteSite"),
                    V::DangerSoft,
                    vp,
                    move || {
                        batch(|| {
                            an.settings_ai_key_in.set(String::new());
                            an.settings_clear_ai_key_in.set(false);
                            an.settings_draft_loaded_site_id.set(None);
                            an.modal.set(AnalyticsModal::ConfirmDeleteSite);
                        });
                    },
                ));
            }

            let scroll_body = scroll()
                .max_h(px(420.0))
                .w_full()
                .bounces(false)
                .child(body);

            let mut footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-set-cancel",
                store.tr("pulseSettingsCancel"),
                V::Secondary,
                vp,
                close,
            ));
            if is_admin {
                footer = footer.child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-set-save",
                        None,
                        store.tr("pulseSettingsSave"),
                        V::Primary,
                        vp,
                        is_settings_ready() && !an.save_settings_busy.get(),
                        false,
                        false,
                        move || {
                            name_ref.commit_composition();
                            dom_ref.commit_composition();
                            tz_ref.commit_composition();
                            adclient_ref.commit_composition();
                            ag_timeout_ref.commit_composition();
                            retain_ref.commit_composition();
                            ai_url_ref.commit_composition();
                            ai_model_ref.commit_composition();
                            ai_key_ref.commit_composition();
                            analytics_api::save_settings_draft(store);
                        },
                    )
                }));
            }

            oarchat_dialog_dismissible(
                "pulse-dialog-settings",
                &store.tr("pulseSettingsTitle"),
                None,
                vp,
                || true,
                close,
                scroll_body,
                footer,
            )
        }
        AnalyticsModal::Embed => {
            let is_admin = store.is_workspace_admin_or_owner();
            let spa_row = ui_row(8.0)
                .w_full()
                .items_center()
                .justify_between()
                .child(ui_txt(
                    store.tr("pulseEmbedSpaLabel"),
                    T::SUBHEAD,
                    FontWeight::MEDIUM,
                    P::ink(),
                ))
                .child(oarchat_switch(
                    "pulse-embed-spa",
                    an.embed_spa_enabled,
                    |_| {},
                ));
            let snippets_area = dynamic(move || {
                let site = an.active_site();
                let st = an.site_settings.get();
                let spa_on = an.embed_spa_enabled.get();
                let site_id = site
                    .as_ref()
                    .map_or_else(|| "site-id".to_string(), |s| s.id.clone());
                let is_cf = site.as_ref().is_some_and(|s| s.consent_free);
                let cf_attr = if is_cf {
                    r#" data-consent-free="true""#
                } else {
                    ""
                };
                let spa_attr = if spa_on { r#" data-spa="true""# } else { "" };
                let hp_off = !is_cf
                    && st
                        .as_ref()
                        .filter(|x| x.site_id == site_id)
                        .is_some_and(|x| !x.honeypot_enabled);
                let hp_attr = if hp_off {
                    r#" data-honeypot="off""#
                } else {
                    ""
                };
                let ag_mode = site.as_ref().map_or("off", |s| s.adguard_mode.as_str());
                let adclient = site
                    .as_ref()
                    .and_then(|s| s.adclient.as_deref())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let ag_timeout = st
                    .as_ref()
                    .filter(|x| x.site_id == site_id)
                    .map(|x| x.adguard_timeout_ms)
                    .unwrap_or(350);
                let mut ag_attrs = String::new();
                let mut need_adclient_hint = false;
                if !is_cf && ag_mode != "off" {
                    if let Some(ac) = adclient {
                        let ag_mode_esc = escape_html_attr(ag_mode);
                        let ac_esc = escape_html_attr(ac);
                        ag_attrs.push_str(&format!(
                            r#" data-adguard="{ag_mode_esc}" data-adclient="{ac_esc}""#
                        ));
                        if ag_timeout != 350 {
                            ag_attrs.push_str(&format!(r#" data-adguard-timeout="{ag_timeout}""#));
                        }
                    } else {
                        need_adclient_hint = true;
                    }
                }
                let api_base = an.ingest_endpoint_base.get();
                let api_base_esc = escape_html_attr(&api_base);
                let site_id_esc = escape_html_attr(&site_id);
                let direct_snippet = format!(
                    r#"<script defer src="{api_base_esc}/f.js" data-site="{site_id_esc}" data-api="{api_base_esc}"{cf_attr}{spa_attr}{hp_attr}{ag_attrs}></script>"#
                );
                let proxy_tok = if is_admin {
                    an.last_created_proxy_secret
                        .get()
                        .filter(|(sid, _)| sid == &site_id)
                        .map(|(_, secret)| secret)
                        .unwrap_or_else(|| "prx_ROTATE_TO_VIEW_SECRET".to_string())
                } else {
                    "prx_ADMIN_ONLY_SECRET".to_string()
                };
                // Strip trailing `/_pulse` so Caddy `reverse_proxy` receives ONLY the upstream origin,
                // and use `handle /_pulse/*` (never `handle_path`) so single-port & dedicated-port both work (Round-2 Medium #14).
                let trimmed_api = api_base.trim_end_matches('/');
                let upstream_origin = sanitize_caddy_upstream(
                    trimmed_api.strip_suffix("/_pulse").unwrap_or(trimmed_api),
                );
                let proxy_tok_esc = escape_caddy_quoted(&proxy_tok);
                let caddy_snippet = format!(
                    "handle /_pulse/* {{\n  reverse_proxy {upstream_origin} {{\n    header_up Host {{upstream_hostport}}\n    header_up X-Oar-Proxy-Token \"{proxy_tok_esc}\"\n    header_up X-Oar-Client-IP {{remote_host}}\n    header_up X-Oar-Client-HTTP-Version {{http.request.proto}}\n  }}\n}}"
                );

                let mut col = ui_col(12.0).w_full();
                if need_adclient_hint {
                    col = col.child(
                        view()
                            .w_full()
                            .p(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::amber_soft())
                            .border_1()
                            .border_color(P::amber_border())
                            .child(ui_txt(
                                store.tr("pulseEmbedAdguardNeedClientHint"),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::amber_text(),
                            )),
                    );
                }
                col.child(ui_txt(
                    store.tr("pulseEmbedDirectTitle"),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(code_block_box(
                    store,
                    "pulse-copy-direct",
                    direct_snippet,
                    vp,
                ))
                .child(ui_txt(
                    store.tr("pulseEmbedCaddyTitle"),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::ink2(),
                ))
                .child(code_block_box(
                    store,
                    "pulse-copy-caddy",
                    caddy_snippet,
                    vp,
                ))
            });

            let mut body = ui_col(12.0).w_full().child(spa_row).child(snippets_area);
            if is_admin {
                body = body.child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-rotate-proxy-secret",
                        None,
                        store.tr("pulseEmbedRotateSecret"),
                        V::Secondary,
                        vp,
                        !an.proxy_secret_busy.get(),
                        false,
                        false,
                        move || an.modal.set(AnalyticsModal::ConfirmRotateProxySecret),
                    )
                }));
            }

            let footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-embed-close",
                store.tr("pulseSettingsCancel"),
                V::Primary,
                vp,
                close,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-embed",
                &store.tr("pulseEmbedTitle"),
                None,
                vp,
                || true,
                close,
                scroll()
                    .max_h(px(420.0))
                    .w_full()
                    .bounces(false)
                    .child(body),
                footer,
            )
        }
        AnalyticsModal::ShareChannel => {
            let ch_picker = dynamic(move || {
                // Only regular workspace channels (no DMs), scrollable without `.take(8)` cap (Item #50).
                let channels = store.ordered_regular_channels();
                let selected_ch = an
                    .share_channel_id
                    .get()
                    .filter(|cid| channels.iter().any(|c| c.id == *cid))
                    .or_else(|| {
                        let act = store.active_channel_id.get();
                        channels
                            .iter()
                            .find(|c| c.id == act)
                            .or_else(|| channels.first())
                            .map(|c| c.id)
                    });

                let mut ch_list = ui_col(4.0).w_full();
                for ch in &channels {
                    let cid = ch.id;
                    let active = Some(cid) == selected_ch;
                    ch_list = ch_list.child(
                        ui_pressable(&format!("pulse-share-ch-{cid}"), move || {
                            an.share_channel_id.set(Some(cid));
                        })
                        .w_full()
                        .min_h(px(if vp.is_touch { 44.0 } else { 32.0 }))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .bg(if active {
                            P::accent_soft()
                        } else {
                            P::subtle()
                        })
                        .child(tide_icon(I::Hash, 14.0, P::ink3()))
                        .child(ui_txt(
                            ch.name.clone(),
                            T::SUBHEAD,
                            if active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::NORMAL
                            },
                            if active { P::accent() } else { P::ink() },
                        )),
                    );
                }

                scroll()
                    .max_h(px(220.0))
                    .w_full()
                    .bounces(false)
                    .child(ch_list)
            });

            let note_ref = element_ref();
            let note_in = oarchat_input(
                "pulse-share-note",
                an.share_note,
                &store.tr("pulseShareChannelNote"),
                vp,
                false,
            )
            .element_ref(&note_ref);
            let body = ui_col(10.0).w_full().child(ch_picker).child(note_in);
            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-share-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    close,
                ))
                .child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-share-send",
                        None,
                        store.tr("pulseShareChannelSend"),
                        V::Primary,
                        vp,
                        !an.share_card_busy.get(),
                        false,
                        false,
                        move || {
                            note_ref.commit_composition();
                            analytics_api::share_card_to_channel(store);
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-share-ch",
                &store.tr("pulseShareChannelTitle"),
                None,
                vp,
                || true,
                close,
                body,
                footer,
            )
        }
        AnalyticsModal::PublicShare => {
            let is_admin = store.is_workspace_admin_or_owner();
            let body = dynamic(move || {
                let site = an.active_site();
                let host_ok = an.public_host.get().is_some();
                let enabled = site.as_ref().is_some_and(|s| s.public_share_enabled);
                let url = site.as_ref().and_then(|s| s.public_share_url.clone());

                let mut col = ui_col(12.0).w_full();
                if !host_ok {
                    col = col.child(ui_txt(
                        store.tr("pulseSharePublicNeedHost"),
                        T::SUBHEAD,
                        FontWeight::NORMAL,
                        P::ink2(),
                    ));
                } else if let Some(share_url) = url {
                    col = col.child(code_block_box(store, "pulse-copy-pub-url", share_url, vp));
                } else if !is_admin && !enabled {
                    col = col.child(ui_txt(
                        store.tr("pulseSharePublicDisabledMember"),
                        T::SUBHEAD,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                }
                if host_ok && is_admin {
                    let pub_busy = an.public_share_busy.get();
                    let row = if enabled {
                        ui_row(8.0)
                            .child(oarchat_action_button(
                                "pulse-pub-rotate",
                                None,
                                store.tr("pulseSharePublicRotate"),
                                V::Secondary,
                                vp,
                                !pub_busy,
                                false,
                                false,
                                move || an.modal.set(AnalyticsModal::ConfirmRotatePublicShare),
                            ))
                            .child(oarchat_action_button(
                                "pulse-pub-disable",
                                None,
                                store.tr("pulseSharePublicDisable"),
                                V::DangerSoft,
                                vp,
                                !pub_busy,
                                false,
                                false,
                                move || an.modal.set(AnalyticsModal::ConfirmDisablePublicShare),
                            ))
                    } else {
                        ui_row(8.0).child(oarchat_action_button(
                            "pulse-pub-enable",
                            None,
                            store.tr("pulseSharePublicEnable"),
                            V::Primary,
                            vp,
                            !pub_busy,
                            false,
                            false,
                            move || analytics_api::toggle_public_share(store, true, false),
                        ))
                    };
                    col = col.child(row);
                }
                col
            });

            let footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-pub-close",
                store.tr("pulseSettingsCancel"),
                V::Secondary,
                vp,
                close,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-public-share",
                &store.tr("pulseSharePublicTitle"),
                None,
                vp,
                || true,
                close,
                body,
                footer,
            )
        }
        AnalyticsModal::ApiTokens => {
            let is_admin = store.is_workspace_admin_or_owner();
            let one_time_area = dynamic(move || {
                if let Some(tok) = an.last_created_token.get() {
                    ui_col(8.0)
                        .w_full()
                        .child(ui_txt(
                            store.tr("pulseApiTokensOneTime"),
                            T::CAPTION,
                            FontWeight::SEMIBOLD,
                            P::green_text(),
                        ))
                        .child(code_block_box(store, "pulse-copy-api-tok", tok, vp))
                } else {
                    view().h(px(0.0))
                }
            });

            let list_area = dynamic(move || {
                let tokens = an.api_tokens.get();
                let mut col = ui_col(8.0).w_full();
                if tokens.is_empty() {
                    col = col.child(ui_txt(
                        store.tr("pulseApiTokensEmpty"),
                        T::CAPTION,
                        FontWeight::NORMAL,
                        P::ink3(),
                    ));
                } else {
                    for t in tokens {
                        let tid = t.id;
                        let mut row = ui_row(8.0)
                            .w_full()
                            .items_center()
                            .justify_between()
                            .p(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .child(
                                ui_col(2.0)
                                    .child(ui_txt(t.name, T::SUBHEAD, FontWeight::MEDIUM, P::ink()))
                                    .child(ui_txt(
                                        format!("{}••••", t.token_prefix),
                                        T::CAPTION,
                                        FontWeight::NORMAL,
                                        P::ink3(),
                                    )),
                            );
                        if is_admin {
                            row = row.child(oarchat_button(
                                &format!("pulse-tok-rev-{tid}"),
                                store.tr("pulseApiTokensRevoke"),
                                V::DangerSoft,
                                vp,
                                move || an.modal.set(AnalyticsModal::ConfirmRevokeToken(tid)),
                            ));
                        }
                        col = col.child(row);
                    }
                }
                col
            });

            let mut body = ui_col(10.0).w_full().child(one_time_area);
            if is_admin {
                let tok_name_ref = element_ref();
                let name_in = oarchat_input(
                    "pulse-tok-name",
                    an.token_name_in,
                    &store.tr("pulseApiTokensNamePlaceholder"),
                    vp,
                    false,
                )
                .element_ref(&tok_name_ref);
                body = body.child(
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .child(view().flex_1().min_w(px(0.0)).child(name_in))
                        .child(dynamic(move || {
                            oarchat_action_button(
                                "pulse-tok-create",
                                None,
                                store.tr("pulseApiTokensCreate"),
                                V::Primary,
                                vp,
                                !an.create_token_busy.get(),
                                false,
                                false,
                                move || {
                                    tok_name_ref.commit_composition();
                                    analytics_api::create_api_token(store);
                                },
                            )
                        })),
                );
            }
            body = body.child(list_area);

            let footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-tok-close",
                store.tr("pulseSettingsCancel"),
                V::Secondary,
                vp,
                close,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-tokens",
                &store.tr("pulseApiTokensTitle"),
                None,
                vp,
                || true,
                close,
                scroll()
                    .max_h(px(380.0))
                    .w_full()
                    .bounces(false)
                    .child(body),
                footer,
            )
        }
        AnalyticsModal::ConfirmEndShadow => {
            let mode = an
                .active_site_untracked()
                .map_or_else(|| "balanced".to_string(), |s| s.adguard_mode);
            oarchat_confirm_dialog(
                "pulse-confirm-end-shadow",
                &store.tr("pulseAdguardEndShadowConfirmTitle"),
                &store.tr("pulseAdguardEndShadowConfirmBody"),
                &store.tr("pulseSettingsCancel"),
                &store.tr("pulseAdguardEndShadow"),
                true,
                vp,
                close,
                move || analytics_api::update_adguard_mode(store, &mode, true),
            )
        }
        AnalyticsModal::ConfirmDeleteSite => oarchat_confirm_dialog(
            "pulse-confirm-delete-site",
            &store.tr("pulseSettingsDeleteConfirmTitle"),
            &store.tr("pulseSettingsDeleteConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseSettingsDeleteSite"),
            true,
            vp,
            close,
            move || analytics_api::delete_active_site(store),
        ),
        AnalyticsModal::ConfirmRotateProxySecret => oarchat_confirm_dialog(
            "pulse-confirm-rotate-secret",
            &store.tr("pulseRotateSecretConfirmTitle"),
            &store.tr("pulseRotateSecretConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseEmbedRotateSecret"),
            true,
            vp,
            dismiss,
            move || analytics_api::rotate_proxy_secret(store),
        ),
        AnalyticsModal::ConfirmRevokeToken(tid) => oarchat_confirm_dialog(
            "pulse-confirm-revoke-token",
            &store.tr("pulseRevokeTokenConfirmTitle"),
            &store.tr("pulseRevokeTokenConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseApiTokensRevoke"),
            true,
            vp,
            dismiss,
            move || analytics_api::revoke_api_token(store, tid),
        ),
        AnalyticsModal::ConfirmRotatePublicShare => oarchat_confirm_dialog(
            "pulse-confirm-rotate-share",
            &store.tr("pulseRotateShareConfirmTitle"),
            &store.tr("pulseRotateShareConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseSharePublicRotate"),
            true,
            vp,
            dismiss,
            move || analytics_api::toggle_public_share(store, true, true),
        ),
        AnalyticsModal::ConfirmDisablePublicShare => oarchat_confirm_dialog(
            "pulse-confirm-disable-share",
            &store.tr("pulseDisableShareConfirmTitle"),
            &store.tr("pulseDisableShareConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseSharePublicDisable"),
            true,
            vp,
            dismiss,
            move || analytics_api::toggle_public_share(store, false, false),
        ),
        AnalyticsModal::ConfirmDeleteFunnel(fid) => oarchat_confirm_dialog(
            "pulse-confirm-delete-funnel",
            &store.tr("pulseFunnelDeleteConfirmTitle"),
            &store.tr("pulseFunnelDeleteConfirmBody"),
            &store.tr("pulseSettingsCancel"),
            &store.tr("pulseFunnelDeleteBtn"),
            true,
            vp,
            close,
            move || analytics_api::delete_funnel(store, fid),
        ),
        AnalyticsModal::ConfirmBlocklist {
            ip_subnet_hash,
            fp_hash,
            subnet_kind,
        } => {
            let ttl_ref = element_ref();
            let ttl_in = oarchat_input("pulse-bl-ttl", an.blocklist_ttl_in, "24", vp, false)
                .element_ref(&ttl_ref);
            let body = ui_col(10.0)
                .w_full()
                .child(ui_txt(
                    store.tr("pulseBlocklistAddBody"),
                    T::SUBHEAD,
                    FontWeight::NORMAL,
                    P::ink2(),
                ))
                .child(ui_txt(
                    format!("{ip_subnet_hash} + {fp_hash}"),
                    T::CAPTION,
                    FontWeight::SEMIBOLD,
                    P::red_text(),
                ))
                .child(ui_txt(
                    store.tr("pulseBlocklistTtlLabel"),
                    T::CAPTION,
                    FontWeight::MEDIUM,
                    P::ink2(),
                ))
                .child(ttl_in);
            let sub_c = ip_subnet_hash;
            let fp_c = fp_hash;
            let sk_c = subnet_kind;
            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-bl-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    close,
                ))
                .child(dynamic(move || {
                    let sub_inner = sub_c.clone();
                    let fp_inner = fp_c.clone();
                    let sk_inner = sk_c.clone();
                    oarchat_action_button(
                        "pulse-bl-confirm",
                        None,
                        store.tr("pulseVisitorBlockBtn"),
                        V::Danger,
                        vp,
                        !an.blocklist_busy.get(),
                        false,
                        false,
                        move || {
                            ttl_ref.commit_composition();
                            analytics_api::add_composite_blocklist(
                                store,
                                sub_inner.clone(),
                                fp_inner.clone(),
                                sk_inner.clone(),
                            );
                        },
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-blocklist",
                &store.tr("pulseBlocklistAddTitle"),
                None,
                vp,
                || true,
                close,
                body,
                footer,
            )
        }
        AnalyticsModal::VisitorDetail => {
            let is_admin = store.is_workspace_admin_or_owner();
            let body = dynamic(move || {
                let active_sid = an.active_site_id.get();
                let detail = an
                    .visitor_detail
                    .get()
                    .filter(|d| active_sid.as_deref() == Some(d.site_id.as_str()));
                match detail {
                    Some(d) => {
                        let v = d.visitor;
                        let mut col = ui_col(10.0).w_full().child(
                            ui_card(10.0, R::MD)
                                .bg(P::subtle())
                                .child(ui_txt(
                                    format!(
                                        "{} · {} {} · {}",
                                        v.visitor_id,
                                        store.tr("pulseMetricScore"),
                                        v.bot_score,
                                        v.verdict
                                    ),
                                    T::SUBHEAD,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                ))
                                .child(ui_txt(
                                    format!(
                                        "{} · {} · {}",
                                        v.country, v.asn_label, v.user_agent_summary
                                    ),
                                    T::CAPTION,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                )),
                        );
                        if !v.flags.is_empty() {
                            col = col.child(ui_txt(
                                v.flags.join(" · "),
                                T::CAPTION,
                                FontWeight::MEDIUM,
                                P::amber_text(),
                            ));
                        }
                        for ev in d.timeline.into_iter().take(25) {
                            col = col.child(
                                ui_row(8.0)
                                    .w_full()
                                    .justify_between()
                                    .py(px(4.0))
                                    .child(ui_txt(
                                        format!("{} {}", ev.kind, ev.path),
                                        T::CAPTION,
                                        FontWeight::MEDIUM,
                                        P::ink(),
                                    ))
                                    .child(ui_txt(
                                        ev.meta,
                                        T::CAPTION,
                                        FontWeight::NORMAL,
                                        P::ink3(),
                                    )),
                            );
                        }
                        let vid_share = v.visitor_id.clone();
                        let mut actions = ui_row(8.0).w_full().flex_wrap().child(oarchat_button(
                            "pulse-vis-share",
                            store.tr("pulseVisitorShareBtn"),
                            V::Secondary,
                            vp,
                            move || {
                                batch(|| {
                                    an.share_card_kind.set("visitor_evidence".to_string());
                                    an.share_visitor_id.set(Some(vid_share.clone()));
                                    an.modal.set(AnalyticsModal::ShareChannel);
                                });
                            },
                        ));
                        if is_admin {
                            if let Some(sub_hash) = v.ip_subnet_hash.filter(|s| !s.is_empty()) {
                                let fp_hash = v.fp_hash.unwrap_or_else(|| "*".to_string());
                                let subnet_kind =
                                    v.subnet_kind.unwrap_or_else(|| "v4_24".to_string());
                                actions = actions.child(oarchat_button(
                                    "pulse-vis-block",
                                    store.tr("pulseVisitorBlockBtn"),
                                    V::DangerSoft,
                                    vp,
                                    move || {
                                        an.modal.set(AnalyticsModal::ConfirmBlocklist {
                                            ip_subnet_hash: sub_hash.clone(),
                                            fp_hash: fp_hash.clone(),
                                            subnet_kind: subnet_kind.clone(),
                                        });
                                    },
                                ));
                            } else {
                                actions = actions.child(ui_txt(
                                    store.tr("pulseVisitorBlockDisabled"),
                                    T::CAPTION,
                                    FontWeight::NORMAL,
                                    P::ink3(),
                                ));
                            }
                        }
                        col.child(actions)
                    }
                    None => ui_col(8.0).w_full().child(ui_txt(
                        store.tr("pulseLoading"),
                        T::SUBHEAD,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )),
                }
            });

            let footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-vis-close",
                store.tr("pulseSettingsCancel"),
                V::Primary,
                vp,
                close,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-visitor",
                &store.tr("pulseVisitorDetailTitle"),
                None,
                vp,
                || true,
                close,
                scroll()
                    .max_h(px(420.0))
                    .w_full()
                    .bounces(false)
                    .child(body),
                footer,
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_html_attr_escapes_all_special_characters() {
        assert_eq!(
            escape_html_attr(r#"ca-pub-1"><script>alert('x')&1</script>"#),
            "ca-pub-1&quot;&gt;&lt;script&gt;alert(&#x27;x&#x27;)&amp;1&lt;/script&gt;"
        );
        assert_eq!(
            escape_html_attr("https://app.oarchat.com/_pulse"),
            "https://app.oarchat.com/_pulse"
        );
    }

    #[test]
    fn caddy_snippet_sanitizers_preserve_valid_values_and_block_breakout() {
        assert_eq!(
            sanitize_caddy_upstream("https://app.oarchat.com"),
            "https://app.oarchat.com"
        );
        assert_eq!(
            sanitize_caddy_upstream("https://app.oarchat.com\n} evil {"),
            "https://app.oarchat.comevil"
        );
        assert_eq!(
            escape_caddy_quoted("prx_live_secret_xyz987"),
            "prx_live_secret_xyz987"
        );
        assert_eq!(
            escape_caddy_quoted("prx_\"bad\\\nline"),
            "prx_\\\"bad\\\\line"
        );
    }
}
