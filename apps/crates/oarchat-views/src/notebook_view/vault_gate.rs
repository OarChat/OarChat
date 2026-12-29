use super::*;

#[allow(clippy::too_many_arguments)]
pub(super) fn nb_password_field(
    id: &str,
    eye_id: &str,
    store: ClientStore,
    val: Signal<String>,
    ph: &str,
    vp: oarchat_ui::ViewportProfile,
    auto_focus: bool,
    has_err: Signal<Option<String>>,
    on_submit: impl Fn() + 'static,
) -> View {
    nb_password_field_with_ref(
        id,
        eye_id,
        store,
        val,
        ph,
        vp,
        auto_focus,
        has_err,
        element_ref(),
        on_submit,
    )
}

#[allow(clippy::too_many_arguments)]
pub(super) fn nb_password_field_with_ref(
    id: &str,
    eye_id: &str,
    store: ClientStore,
    val: Signal<String>,
    ph: &str,
    vp: oarchat_ui::ViewportProfile,
    auto_focus: bool,
    has_err: Signal<Option<String>>,
    iref: ElementRef,
    on_submit: impl Fn() + 'static,
) -> View {
    let vis = signal(false);
    let composing = signal(false);
    let touch = vp.is_touch;
    let fh = if touch { 46.0 } else { 40.0 };
    let fr = if touch { 11.0 } else { R::MD };
    let bsz = T::scaled(
        if touch {
            T::BODY_MOBILE
        } else {
            T::BODY_DESKTOP
        },
        vp.text_scale,
    );
    let eye_sz = if touch { 44.0 } else { 28.0 };
    let tip = oarchat_tooltip(move || {
        SharedString::from(store.tr(if vis.get() {
            "nshAuthHide"
        } else {
            "nshAuthShow"
        }))
    });
    let eye = ui_pressable(eye_id, move || vis.set(!vis.get()))
        .flex_shrink_0()
        .w(px(eye_sz))
        .h(px(eye_sz))
        .rounded(px(R::XS))
        .tooltip(tip)
        .hover(|s| s.bg(P::subtle()))
        .active(|s| s.opacity(0.76))
        .items_center()
        .justify_center()
        .child(dynamic(move || {
            tide_icon(if vis.get() { I::EyeOff } else { I::Eye }, 15.0, P::ink3())
        }));

    let submit_ref = iref;
    let mut inp = input()
        .test_id(id)
        .element_ref(&iref)
        .cursor(Cursor::Text)
        .flex_1()
        .min_w(px(0.0))
        .h_full()
        .bg(P::transparent())
        .value(move || val.get())
        .placeholder(ph.to_string())
        .masked(move || !vis.get())
        .auto_capitalize(AutoCapitalize::None)
        .auto_correct(false)
        .submit_behavior(SubmitBehavior::Submit)
        .text_size(px(bsz))
        .text_color(P::ink())
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
        .on_change(move |s: &str| {
            val.set(s.to_string());
            if has_err.with_untracked(Option::is_some) {
                has_err.set(None);
            }
        })
        .on_submit(move |_: &str| {
            if composing.get_untracked() {
                return;
            }
            submit_ref.commit_composition();
            on_submit();
        });

    if auto_focus && !touch {
        let r = iref;
        nsh_core::element::after_answer(move || r.focus());
        inp = inp.auto_focus(true);
    }

    ui_row(4.0)
        .w_full()
        .h(px(fh))
        .pl(px(13.0))
        .pr(px(if touch { 2.0 } else { 6.0 }))
        .rounded(px(fr))
        .bg(P::surface())
        .border_1()
        .border_color(move || {
            if has_err.with(Option::is_some) {
                P::danger_border()
            } else {
                P::line_strong()
            }
        })
        .transition()
        .hover(move |s| {
            if has_err.with_untracked(Option::is_some) {
                s.border_color(P::red())
            } else {
                s.border_color(P::ink4())
            }
        })
        .focus_within(move |s| {
            if has_err.with_untracked(Option::is_some) {
                s.border_color(P::red())
            } else {
                s.border_color(P::accent())
            }
        })
        .items_center()
        .child(inp)
        .child(eye)
}

pub(super) fn nb_inline_error_row(
    id: &'static str,
    err_sig: Signal<Option<String>>,
) -> impl IntoElement {
    when(
        move || err_sig.with(Option::is_some),
        move || {
            ui_row(6.0)
                .test_id(id)
                .w_full()
                .pt(px(2.0))
                .items_start()
                .child(
                    view()
                        .pt(px(1.5))
                        .child(tide_icon(I::AlertCircle, 13.5, P::red())),
                )
                .child(
                    tc(
                        move || err_sig.get().unwrap_or_default(),
                        T::CAPTION,
                        P::red(),
                    )
                    .flex_1()
                    .line_height(px(18.0)),
                )
        },
    )
}

pub(super) fn render_vault_gate_surface(
    store: ClientStore,
    stage: NotebookVaultStage,
    compact: bool,
) -> View {
    let vp = store.viewport.get_untracked();

    let top_hdr = if compact {
        close_or_back_header_mobile(
            store,
            "notebook-page-header",
            store.t("notebookTitle"),
            view()
                .flex_shrink_0()
                .pr(px(8.0))
                .child(e2ee_badge_pill(store.t("notebookE2eePill"), false)),
        )
    } else {
        let quiet_e2ee_chip = ui_row(4.0)
            .flex_shrink_0()
            .h(px(20.0))
            .px(px(7.0))
            .rounded(px(R::FULL))
            .bg(P::subtle())
            .items_center()
            .child(tide_icon(I::Lock, 10.5, P::ink3()))
            .child(tm(store.t("notebookE2eePill"), 11.0, P::ink3()));
        ui_row(8.0)
            .test_id("notebook-desktop-gate-header")
            .flex_shrink_0()
            .w_full()
            .h(px(52.0))
            .px(px(20.0))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .overflow_hidden()
            .window_drag(true)
            .items_center()
            .justify_between()
            .child(
                ui_row(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(
                        tb(store.t("notebookTitle"), 15.0, P::ink())
                            .flex_1()
                            .min_w(px(0.0))
                            .line_height(px(19.0))
                            .truncate(),
                    )
                    .child(quiet_e2ee_chip),
            )
            .child(desktop_win_caption_spacer(store))
    };

    let card_body: View = match stage {
        NotebookVaultStage::Loading => ui_col(12.0)
            .w_full()
            .items_center()
            .py(px(28.0))
            .child(tide_icon(I::Lock, 24.0, P::accent()))
            .child(tc(store.t("notebookSyncing"), T::SUBHEAD, P::ink3()))
            .child(nb_inline_error_row(
                "nb-loading-err",
                store.notebook.error_text,
            ))
            .child(when(
                move || store.notebook.error_text.with(Option::is_some),
                move || {
                    dynamic(move || {
                        let retry_var = if store.overlay.get().is_some() {
                            OarChatButtonVariant::Secondary
                        } else {
                            OarChatButtonVariant::Primary
                        };
                        oarchat_button(
                            "notebook-loading-retry",
                            store.tr("updaterActionRetry"),
                            retry_var,
                            vp,
                            move || {
                                store.notebook.error_text.set(None);
                                notebook_api::hydrate_notebook(store);
                            },
                        )
                        .w_full()
                    })
                },
            )),

        NotebookVaultStage::Setup => render_setup_password_card(store),

        NotebookVaultStage::RecoveryOptional => render_optional_recovery_card(store),

        NotebookVaultStage::NewDeviceUnlock | NotebookVaultStage::BiometricLocked => {
            render_unlock_vault_card(store, stage == NotebookVaultStage::BiometricLocked)
        }

        NotebookVaultStage::Unlocked => view(),
    };

    let trust_floor = ui_row(6.0)
        .w_full()
        .max_w(px(360.0))
        .pt(px(20.0))
        .items_center()
        .justify_center()
        .child(tide_icon(I::Shield, 12.5, P::ink3()))
        .child(
            tc(store.t("notebookVaultTrustNote"), T::MICRO, P::ink3())
                .line_height(px(17.0))
                .text_center(),
        );

    let sc = scroll()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag);

    let hpad = if compact && vp.width < 360.0 {
        16.0
    } else {
        24.0
    };
    let centered = sc.child(
        view()
            .w_full()
            .min_h(relative(1.0))
            .px(px(hpad))
            .pt(px(if compact { 24.0 } else { 20.0 }))
            .pb(move || {
                if compact {
                    let kb = keyboard_height().0.max(0.0);
                    let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                    px(if kb > 0.0 { 20.0 + kb } else { 36.0 + sb })
                } else {
                    px(64.0)
                }
            })
            .items_center()
            .justify_center()
            .child(
                ui_col(0.0)
                    .w_full()
                    .max_w(px(if compact { 400.0 } else { 360.0 }))
                    .items_center()
                    .child(card_body)
                    .child(trust_floor),
            ),
    );

    view()
        .size_full()
        .flex_col()
        .bg(P::surface())
        .child(top_hdr)
        .child(centered)
}

pub(super) fn render_setup_password_card(store: ClientStore) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();

    let strength_bar = dynamic(move || {
        let pw = nb.pw_input.get();
        let assessment = notebook_crypto::evaluate_passphrase_strength(&pw);
        let (lbl_key, active_color) = match assessment.strength {
            PassphraseStrength::Empty => ("notebookPasswordPlaceholder", P::ink3()),
            PassphraseStrength::Weak => ("notebookStrengthWeak", P::red()),
            PassphraseStrength::Fair => ("notebookStrengthFair", P::amber_text()),
            PassphraseStrength::Good => ("notebookStrengthGood", P::accent()),
            PassphraseStrength::Strong => ("notebookStrengthStrong", P::green()),
        };
        let bars_row = (1..=4u8).fold(ui_row(4.0).w_full(), |r, idx| {
            let filled = idx <= assessment.bars;
            r.child(
                view()
                    .flex_1()
                    .h(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(if filled { active_color } else { P::well() }),
            )
        });
        ui_col(6.0)
            .w_full()
            .child(bars_row)
            .child(tc(store.tr(lbl_key), T::MICRO, active_color))
    });

    let pw_field = oarchat_dialog_field(
        store.tr("notebookPasswordLabel"),
        None,
        nb_password_field(
            "notebook-setup-pw",
            "notebook-setup-pw-eye",
            store,
            nb.pw_input,
            store.t("notebookPasswordPlaceholder"),
            vp,
            true,
            nb.error_text,
            move || {},
        ),
    );

    let pw2_field = oarchat_dialog_field(
        store.tr("notebookPasswordConfirmLabel"),
        None,
        nb_password_field(
            "notebook-setup-pw2",
            "notebook-setup-pw2-eye",
            store,
            nb.pw_confirm_input,
            store.t("notebookPasswordConfirmPlaceholder"),
            vp,
            false,
            nb.error_text,
            move || {
                if nb.busy.get_untracked() {
                    return;
                }
                let pw = nb.pw_input.get_untracked();
                let pw2 = nb.pw_confirm_input.get_untracked();
                if pw != pw2 {
                    // When `pw2` is non-empty, `pw_mismatch_hint` is already
                    // shown live right below `pw2_field`; only write
                    // `nb.error_text` when `pw2` is empty so two identical
                    // error lines never stack (W4a-F11).
                    if pw2.is_empty() {
                        nb.error_text
                            .set(Some(store.tr("notebookPasswordMismatch")));
                    }
                    return;
                }
                if nb.pw_ack.get_untracked()
                    && notebook_crypto::evaluate_passphrase_strength(&pw).acceptable
                {
                    notebook_api::submit_vault_setup(store);
                }
            },
        ),
    );

    let pw_mismatch_hint = when(
        move || {
            let pw2 = nb.pw_confirm_input.get();
            !pw2.is_empty() && nb.pw_input.get() != pw2 && nb.error_text.with(Option::is_none)
        },
        move || {
            ui_row(5.0)
                .test_id("notebook-setup-pw-mismatch")
                .w_full()
                .items_center()
                .child(tide_icon(I::AlertCircle, 12.0, P::red()))
                .child(
                    tc(store.t("notebookPasswordMismatch"), T::MICRO, P::red())
                        .line_height(px(16.0)),
                )
        },
    );

    let ack_row = ui_pressable("notebook-setup-ack", move || {
        nb.pw_ack.set(!nb.pw_ack.get_untracked());
    })
    .w_full()
    .min_h(px(44.0))
    .px(px(10.0))
    .py(px(8.0))
    .rounded(px(R::SM))
    .bg(P::subtle())
    .border_1()
    .border_color(P::line())
    .flex_row()
    .items_center()
    .gap(px(10.0))
    .child(dynamic(move || {
        let on = nb.pw_ack.get();
        center_v(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(if on { P::brand_surface() } else { P::surface() })
                .border_1()
                .border_color(if on {
                    P::brand_surface()
                } else {
                    P::line_strong()
                }),
        )
        .child(when(
            move || on,
            move || tide_icon(I::Check, 12.0, P::on_brand()),
        ))
    }))
    .child(
        tc(store.t("notebookPasswordAck"), T::CAPTION, P::ink2())
            .flex_1()
            .line_height(px(18.0)),
    );

    let submit_btn = dynamic(move || {
        let busy = nb.busy.get();
        let pw = nb.pw_input.get();
        let pw2 = nb.pw_confirm_input.get();
        let ok = !busy
            && nb.pw_ack.get()
            && notebook_crypto::evaluate_passphrase_strength(&pw).acceptable
            && pw == pw2;
        let lbl = if busy {
            store.tr("notebookPasswordDeriving")
        } else {
            store.tr("notebookPasswordSubmit")
        };
        let submit_var = if store.overlay.get().is_some() {
            OarChatButtonVariant::Secondary
        } else {
            OarChatButtonVariant::Primary
        };
        oarchat_button("notebook-setup-submit", lbl, submit_var, vp, move || {
            if ok {
                notebook_api::submit_vault_setup(store);
            }
        })
        .w_full()
        .opacity(if ok { 1.0 } else { 0.48 })
    });

    ui_col(16.0)
        .w_full()
        .child(
            ui_col(0.0)
                .w_full()
                .pb(px(2.0))
                .items_center()
                .child(
                    center_v(
                        view()
                            .w(px(48.0))
                            .h(px(48.0))
                            .rounded(px(14.0))
                            .bg(P::green_soft())
                            .border_1()
                            .border_color(P::green_border()),
                    )
                    .child(tide_icon(I::Shield, 21.0, P::green())),
                )
                .child(
                    tb(store.t("notebookVaultSetupTitle"), 20.0, P::ink())
                        .mt(px(14.0))
                        .line_height(px(26.0))
                        .text_center(),
                )
                .child(
                    tc(store.t("notebookVaultSetupSub"), 13.0, P::ink3())
                        .mt(px(5.0))
                        .text_center()
                        .line_height(px(20.0)),
                ),
        )
        .child(pw_field)
        .child(strength_bar)
        .child(pw2_field)
        .child(pw_mismatch_hint)
        .child(nb_inline_error_row("nb-vault-err-banner", nb.error_text))
        .child(ack_row)
        .child(submit_btn)
}

pub(super) fn render_optional_recovery_card(store: ClientStore) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let code_str = nb.pending_recovery_code.get_untracked().unwrap_or_default();
    let code_copy = code_str.clone();

    let ack_row = ui_pressable("notebook-recovery-ack", move || {
        nb.rec_ack.set(!nb.rec_ack.get_untracked());
    })
    .w_full()
    .min_h(px(44.0))
    .px(px(10.0))
    .py(px(8.0))
    .rounded(px(R::SM))
    .bg(P::subtle())
    .border_1()
    .border_color(P::line())
    .flex_row()
    .items_center()
    .gap(px(10.0))
    .child(dynamic(move || {
        let on = nb.rec_ack.get();
        center_v(
            view()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(5.0))
                .bg(if on { P::brand_surface() } else { P::surface() })
                .border_1()
                .border_color(if on {
                    P::brand_surface()
                } else {
                    P::line_strong()
                }),
        )
        .child(when(
            move || on,
            move || tide_icon(I::Check, 12.0, P::on_brand()),
        ))
    }))
    .child(
        tc(store.t("notebookRecoveryAck"), T::CAPTION, P::ink2())
            .flex_1()
            .line_height(px(18.0)),
    );

    let finish_btn = dynamic(move || {
        let busy = nb.busy.get();
        let enabled = nb.rec_ack.get() && !busy;
        let finish_var = if store.overlay.get().is_some() {
            OarChatButtonVariant::Secondary
        } else {
            OarChatButtonVariant::Primary
        };
        oarchat_button(
            "notebook-recovery-finish",
            store.tr("notebookRecoveryFinish"),
            finish_var,
            vp,
            move || {
                if enabled {
                    notebook_api::finish_recovery_step(store, true);
                }
            },
        )
        .w_full()
        .opacity(if enabled { 1.0 } else { 0.48 })
    });

    // Optional escape hatch per user requirement ("不强制"):
    let skip_btn = dynamic(move || {
        let busy = nb.busy.get();
        oarchat_button(
            "notebook-skip-recovery-btn",
            store.tr("notebookRecoverySkipOptional"),
            OarChatButtonVariant::Ghost,
            vp,
            move || {
                if !busy {
                    notebook_api::finish_recovery_step(store, false);
                }
            },
        )
        .w_full()
        .opacity(if busy { 0.48 } else { 1.0 })
    });

    ui_col(16.0)
        .w_full()
        .child(
            ui_col(0.0)
                .w_full()
                .pb(px(2.0))
                .items_center()
                .child(
                    center_v(
                        view()
                            .w(px(48.0))
                            .h(px(48.0))
                            .rounded(px(14.0))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border()),
                    )
                    .child(tide_icon(I::KeyRound, 21.0, P::accent())),
                )
                .child(
                    tb(store.t("notebookRecoveryTitle"), 20.0, P::ink())
                        .mt(px(14.0))
                        .line_height(px(26.0))
                        .text_center(),
                )
                .child(
                    tc(store.t("notebookRecoverySub"), 13.0, P::ink3())
                        .mt(px(5.0))
                        .text_center()
                        .line_height(px(20.0)),
                ),
        )
        .child(
            center_v(
                view()
                    .w_full()
                    .px(px(12.0))
                    .py(px(14.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line_strong()),
            )
            .child(
                tb(code_str, 13.0, P::ink())
                    .font_family(oarchat_theme::TideFontFamilies::MONO)
                    .select_text(),
            ),
        )
        .child(
            oarchat_button(
                "notebook-recovery-copy",
                store.tr("notebookRecoveryCopy"),
                OarChatButtonVariant::Secondary,
                vp,
                move || {
                    copy_notebook_text(store, code_copy.clone(), "notebookRecoveryCopied");
                },
            )
            .w_full(),
        )
        .child(ack_row)
        .child(nb_inline_error_row("nb-vault-err-banner", nb.error_text))
        .child(finish_btn)
        .child(skip_btn)
}

pub(super) fn render_unlock_vault_card(store: ClientStore, biometric_ready: bool) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();

    let submit_pw = move || {
        if !nb.busy.get_untracked() {
            notebook_api::submit_vault_unlock_password(store);
        }
    };

    let forgot_link = ui_pressable("notebook-forgot-btn", move || {
        nb.error_text.set(None);
        store.overlay.set(Some(Ov::NotebookForgotPassword));
    })
    .min_h(px(if vp.is_touch { 44.0 } else { 20.0 }))
    .px(px(if vp.is_touch { 6.0 } else { 2.0 }))
    .rounded(px(R::XS))
    .items_center()
    .justify_center()
    .hover(|s| s.opacity(0.75))
    .child(tm(store.t("notebookForgotBtn"), T::MICRO, P::accent()));

    let pw_header = ui_row(8.0)
        .w_full()
        .items_center()
        .justify_between()
        .child(tm(store.t("notebookPasswordLabel"), 12.0, P::ink2()))
        .child(forgot_link);

    let pw_field = ui_col(6.0)
        .w_full()
        .child(pw_header)
        .child(nb_password_field(
            "notebook-unlock-pw",
            "notebook-unlock-pw-eye",
            store,
            nb.pw_input,
            store.t("notebookUnlockPasswordPlaceholder"),
            vp,
            !biometric_ready,
            nb.error_text,
            submit_pw,
        ))
        .child(nb_inline_error_row("nb-vault-err-banner", nb.error_text));

    let primary_action = if biometric_ready {
        view().w_full().child(dynamic(move || {
            let bio_var = if store.overlay.get().is_some() {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            };
            oarchat_action_button(
                "notebook-bio-unlock-btn",
                Some(I::Fingerprint),
                store.tr("notebookUnlockBioBtn"),
                bio_var,
                vp,
                true,
                true,
                false,
                move || notebook_api::trigger_biometric_vault_unlock(store),
            )
        }))
    } else {
        view().w_full().child(dynamic(move || {
            let busy = nb.busy.get();
            let lbl = if busy {
                store.tr("notebookPasswordDeriving")
            } else {
                store.tr("notebookUnlockSubmit")
            };
            let unlock_var = if store.overlay.get().is_some() {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            };
            oarchat_button("notebook-unlock-submit", lbl, unlock_var, vp, submit_pw).w_full()
        }))
    };

    let bio_divider = ui_row(10.0)
        .w_full()
        .py(px(2.0))
        .items_center()
        .child(view().flex_1().child(ui_divider()))
        .child(tc(store.t("notebookUnlockOrPassword"), T::MICRO, P::ink3()))
        .child(view().flex_1().child(ui_divider()));

    let pw_submit_secondary = when(
        move || biometric_ready,
        move || {
            oarchat_button(
                "notebook-unlock-submit-alt",
                store.tr("notebookUnlockSubmit"),
                OarChatButtonVariant::Secondary,
                vp,
                submit_pw,
            )
            .w_full()
        },
    );

    let header = ui_col(0.0)
        .w_full()
        .pb(px(4.0))
        .items_center()
        .child(
            center_v(
                view()
                    .w(px(48.0))
                    .h(px(48.0))
                    .rounded(px(14.0))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border()),
            )
            .child(tide_icon(
                if biometric_ready {
                    I::Fingerprint
                } else {
                    I::Lock
                },
                21.0,
                P::accent(),
            )),
        )
        .child(
            tb(store.t("notebookUnlockTitle"), 20.0, P::ink())
                .mt(px(14.0))
                .line_height(px(26.0))
                .text_center(),
        )
        .child(
            tc(
                if biometric_ready {
                    store.t("notebookUnlockBioSub")
                } else {
                    store.t("notebookUnlockNewDeviceSub")
                },
                13.0,
                P::ink3(),
            )
            .mt(px(5.0))
            .text_center()
            .line_height(px(20.0)),
        );

    let mut card = ui_col(16.0)
        .test_id("notebook-unlock-card")
        .w_full()
        .child(header);
    if biometric_ready {
        card = card
            .child(primary_action)
            .child(bio_divider)
            .child(pw_field)
            .child(pw_submit_secondary);
    } else {
        card = card.child(pw_field).child(primary_action);
    }
    card
}

/* =========================================================================
2. DESKTOP 3-PANE FLOATING ISLAND WORKSPACE
========================================================================= */
