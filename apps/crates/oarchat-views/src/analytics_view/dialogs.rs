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
    match modal {
        AnalyticsModal::None => view().key("pulse-modal-none"),
        AnalyticsModal::CreateSite => {
            let name_in = oarchat_input(
                "pulse-create-name",
                an.create_name,
                &store.tr("pulseCreateSiteNamePlaceholder"),
                vp,
                false,
            );
            let dom_in = oarchat_input(
                "pulse-create-domains",
                an.create_domains,
                &store.tr("pulseCreateSiteDomainsPlaceholder"),
                vp,
                false,
            );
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

            let body = ui_col(12.0)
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
                .child(cf_row);

            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-create-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    dismiss,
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
                        move || analytics_api::create_site(store),
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-create",
                &store.tr("pulseCreateSiteTitle"),
                None,
                vp,
                || true,
                dismiss,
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

            let name_in = oarchat_input(
                "pulse-set-name",
                an.settings_name_in,
                &store.tr("pulseSettingsNameLabel"),
                vp,
                false,
            );
            let dom_in = oarchat_input(
                "pulse-set-domains",
                an.settings_domains_in,
                &store.tr("pulseSettingsDomainsLabel"),
                vp,
                false,
            );
            let ai_url_in = oarchat_input(
                "pulse-set-ai-url",
                an.settings_ai_base_in,
                "https://api.openai.com/v1",
                vp,
                false,
            );
            let ai_model_in = oarchat_input(
                "pulse-set-ai-model",
                an.settings_ai_model_in,
                "gpt-4o-mini",
                vp,
                false,
            );
            let ai_key_in = oarchat_input(
                "pulse-set-ai-key",
                an.settings_ai_key_in,
                "sk-...",
                vp,
                true,
            );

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
                .child(ai_key_in);

            if is_admin {
                body = body.child(ui_divider()).child(oarchat_button(
                    "pulse-set-delete-site",
                    store.tr("pulseSettingsDeleteSite"),
                    V::DangerSoft,
                    vp,
                    move || {
                        batch(|| {
                            an.settings_ai_key_in.set(String::new());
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
                dismiss,
            ));
            if is_admin {
                footer = footer.child(dynamic(move || {
                    oarchat_action_button(
                        "pulse-set-save",
                        None,
                        store.tr("pulseSettingsSave"),
                        V::Primary,
                        vp,
                        is_settings_ready(),
                        false,
                        false,
                        move || analytics_api::save_settings_draft(store),
                    )
                }));
            }

            oarchat_dialog_dismissible(
                "pulse-dialog-settings",
                &store.tr("pulseSettingsTitle"),
                None,
                vp,
                || true,
                dismiss,
                scroll_body,
                footer,
            )
        }
        AnalyticsModal::Embed => {
            let is_admin = store.is_workspace_admin_or_owner();
            let snippets_area = dynamic(move || {
                let site = an.active_site();
                let site_id = site
                    .as_ref()
                    .map_or_else(|| "site-id".to_string(), |s| s.id.clone());
                let cf_attr = if site.as_ref().is_some_and(|s| s.consent_free) {
                    r#" data-consent-free="true""#
                } else {
                    ""
                };
                let api_base = an.ingest_endpoint_base.get();
                let direct_snippet = format!(
                    r#"<script defer src="{api_base}/f.js" data-site="{site_id}" data-api="{api_base}"{cf_attr}></script>"#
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
                let upstream_origin = trimmed_api.strip_suffix("/_pulse").unwrap_or(trimmed_api);
                let caddy_snippet = format!(
                    "handle /_pulse/* {{\n  reverse_proxy {upstream_origin} {{\n    header_up Host {{upstream_hostport}}\n    header_up X-Oar-Proxy-Token \"{proxy_tok}\"\n    header_up X-Oar-Client-IP {{remote_host}}\n    header_up X-Oar-Client-HTTP-Version {{http.request.proto}}\n  }}\n}}"
                );

                ui_col(12.0)
                    .w_full()
                    .child(ui_txt(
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
                    .child(code_block_box(store, "pulse-copy-caddy", caddy_snippet, vp))
            });

            let mut body = ui_col(12.0).w_full().child(snippets_area);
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
                        move || analytics_api::rotate_proxy_secret(store),
                    )
                }));
            }

            let footer = ui_row(8.0).w_full().justify_end().child(oarchat_button(
                "pulse-embed-close",
                store.tr("pulseSettingsCancel"),
                V::Primary,
                vp,
                dismiss,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-embed",
                &store.tr("pulseEmbedTitle"),
                None,
                vp,
                || true,
                dismiss,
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

            let note_in = oarchat_input(
                "pulse-share-note",
                an.share_note,
                &store.tr("pulseShareChannelNote"),
                vp,
                false,
            );
            let body = ui_col(10.0).w_full().child(ch_picker).child(note_in);
            let footer = ui_row(8.0)
                .w_full()
                .justify_end()
                .child(oarchat_button(
                    "pulse-share-cancel",
                    store.tr("pulseSettingsCancel"),
                    V::Secondary,
                    vp,
                    dismiss,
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
                        move || analytics_api::share_card_to_channel(store),
                    )
                }));

            oarchat_dialog_dismissible(
                "pulse-dialog-share-ch",
                &store.tr("pulseShareChannelTitle"),
                None,
                vp,
                || true,
                dismiss,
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
                                move || analytics_api::toggle_public_share(store, true, true),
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
                                move || analytics_api::toggle_public_share(store, false, false),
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
                dismiss,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-public-share",
                &store.tr("pulseSharePublicTitle"),
                None,
                vp,
                || true,
                dismiss,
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
                                move || analytics_api::revoke_api_token(store, tid),
                            ));
                        }
                        col = col.child(row);
                    }
                }
                col
            });

            let mut body = ui_col(10.0).w_full().child(one_time_area);
            if is_admin {
                let name_in = oarchat_input(
                    "pulse-tok-name",
                    an.token_name_in,
                    &store.tr("pulseApiTokensNamePlaceholder"),
                    vp,
                    false,
                );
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
                                move || analytics_api::create_api_token(store),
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
                dismiss,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-tokens",
                &store.tr("pulseApiTokensTitle"),
                None,
                vp,
                || true,
                dismiss,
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
                dismiss,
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
            dismiss,
            move || analytics_api::delete_active_site(store),
        ),
        AnalyticsModal::ConfirmBlocklist {
            ip_subnet_hash,
            fp_hash,
            subnet_kind,
        } => {
            let ttl_in = oarchat_input("pulse-bl-ttl", an.blocklist_ttl_in, "24", vp, false);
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
                    dismiss,
                ))
                .child(oarchat_button(
                    "pulse-bl-confirm",
                    store.tr("pulseVisitorBlockBtn"),
                    V::Danger,
                    vp,
                    move || {
                        analytics_api::add_composite_blocklist(
                            store,
                            sub_c.clone(),
                            fp_c.clone(),
                            sk_c.clone(),
                        );
                    },
                ));

            oarchat_dialog_dismissible(
                "pulse-dialog-blocklist",
                &store.tr("pulseBlocklistAddTitle"),
                None,
                vp,
                || true,
                dismiss,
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
                                actions = actions.child(oarchat_button(
                                    "pulse-vis-block",
                                    store.tr("pulseVisitorBlockBtn"),
                                    V::DangerSoft,
                                    vp,
                                    move || {
                                        an.modal.set(AnalyticsModal::ConfirmBlocklist {
                                            ip_subnet_hash: sub_hash.clone(),
                                            fp_hash: fp_hash.clone(),
                                            subnet_kind: "v4_24".to_string(),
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
                dismiss,
            ));

            oarchat_dialog_dismissible(
                "pulse-dialog-visitor",
                &store.tr("pulseVisitorDetailTitle"),
                None,
                vp,
                || true,
                dismiss,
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
