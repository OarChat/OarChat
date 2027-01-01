use super::*;
use oarchat_ui::{
    GALLERY_SLIDE_GAP, GallerySwipeRelease, GallerySwipeState, oarchat_rich_dialog_reactive,
};

pub(crate) fn render_notebook_overlay(store: ClientStore, ov: &Ov) -> Option<View> {
    let vp = store.viewport.get_untracked();
    let nb = store.notebook;
    let close = move || {
        nb.error_text.set(None);
        nb.pw_old_input.set(String::new());
        nb.pw_input.set(String::new());
        nb.pw_confirm_input.set(String::new());
        nb.rec_input.set(String::new());
        nb.change_pw_expanded.set(false);
        nb.pending_recovery_code.set(None);
        nb.reset_security_dialog_state();
        store.overlay.set(None);
    };

    match ov {
        Ov::NotebookSecurity => Some(render_security_dialog(store, vp, close)),
        Ov::NotebookForgotPassword => Some(render_forgot_dialog(store, vp, close)),
        Ov::NotebookShare(nid) => Some(render_share_dialog(store, *nid, vp, close)),
        Ov::NotebookNewTemplate => Some(render_new_template_dialog(store, vp, close)),
        Ov::NotebookMoreSheet(nid) => Some(render_more_sheet(store, *nid, vp, close)),
        Ov::NotebookFolderEditor {
            folder_id,
            preset_parent_id: _,
            auto_move_note_id,
        } => Some(render_folder_editor_dialog(
            store,
            *folder_id,
            *auto_move_note_id,
            vp,
            close,
        )),
        Ov::ConfirmDeleteNotebookFolder(fid) => {
            let id = *fid;
            let fname = nb
                .find_folder_untracked(id)
                .map(|f| f.payload.name)
                .unwrap_or_default();
            let direct_cnt = nb.notes.with_untracked(|ns| {
                ns.iter()
                    .filter(|n| !n.is_trashed() && n.folder_id == Some(id))
                    .count()
            });
            let del_title = store.tr_args("notebookFolderDeleteTitle", &[("name", &fname)]);
            let del_body = store.tr_plural("notebookFolderDeleteBody", direct_cnt as i64, &[]);
            Some(oarchat_confirm_dialog(
                "nb-confirm-delete-folder",
                &del_title,
                &del_body,
                store.t("cancel"),
                store.t("notebookFolderDeleteBtn"),
                true,
                vp,
                close,
                move || {
                    store.overlay.set(None);
                    notebook_api::delete_encrypted_folder(store, id);
                },
            ))
        }
        Ov::NotebookMoveToFolder(nid) => {
            Some(render_move_to_folder_overlay(store, *nid, vp, close))
        }
        Ov::NotebookFolderActionsSheet(fid) => Some(nb_ctx::render_mobile_folder_actions_sheet(
            store, *fid, vp, close,
        )),
        Ov::NotebookImageLightbox { items, index } => Some(render_notebook_image_lightbox(
            store,
            items.clone(),
            *index,
            close,
        )),
        Ov::ConfirmTrashNotebookNote(nid) => {
            let id = *nid;
            Some(oarchat_confirm_dialog(
                "nb-confirm-trash",
                store.t("notebookTrashConfirmTitle"),
                store.t("notebookTrashConfirmBody"),
                store.t("cancel"),
                store.t("notebookActionMoveTrash"),
                true,
                vp,
                close,
                move || {
                    store.overlay.set(None);
                    notebook_api::move_note_to_trash(store, id);
                },
            ))
        }
        Ov::ConfirmDestroyNotebookNote(nid) => {
            let id = *nid;
            Some(oarchat_confirm_dialog(
                "nb-confirm-destroy",
                store.t("notebookDestroyConfirmTitle"),
                store.t("notebookDestroyConfirmBody"),
                store.t("cancel"),
                store.t("notebookActionDestroy"),
                true,
                vp,
                close,
                move || {
                    store.overlay.set(None);
                    notebook_api::destroy_note_forever(store, id);
                },
            ))
        }
        Ov::ConfirmDeleteNotebookBlock { note_id, block_id } => {
            let nid = *note_id;
            let bid = block_id.clone();
            Some(oarchat_confirm_dialog(
                "nb-confirm-delete-block",
                store.t("notebookDeleteBlockConfirmTitle"),
                store.t("notebookDeleteBlockConfirmBody"),
                store.t("cancel"),
                store.t("delete"),
                true,
                vp,
                close,
                move || {
                    store.overlay.set(None);
                    notebook_api::remove_block_from_note(store, nid, &bid);
                    store.show_toast(store.tr("notebookCtxDeletedBlockToast"), OpsToastTone::Info);
                },
            ))
        }
        Ov::ConfirmDeleteNotebookImage {
            note_id,
            block_id,
            image_id,
        } => {
            let nid = *note_id;
            let bid = block_id.clone();
            let iid = image_id.clone();
            Some(oarchat_confirm_dialog(
                "nb-confirm-delete-image",
                store.t("notebookDeleteImageConfirmTitle"),
                store.t("notebookDeleteImageConfirmBody"),
                store.t("cancel"),
                store.t("delete"),
                true,
                vp,
                close,
                move || {
                    store.overlay.set(None);
                    notebook_api::remove_image_from_block(store, nid, &bid, &iid);
                },
            ))
        }
        Ov::ConfirmResetNotebookVault => Some(oarchat_confirm_dialog(
            "nb-confirm-reset-vault",
            store.t("notebookResetConfirmTitle"),
            store.t("notebookResetConfirmBody"),
            store.t("cancel"),
            store.t("notebookForgotResetBtn"),
            true,
            vp,
            close,
            move || {
                notebook_api::reset_notebook_vault(store);
            },
        )),
        _ => None,
    }
}

pub(super) fn render_security_dialog(
    store: ClientStore,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let compact = vp.is_compact_overlay();
    let touch = vp.is_touch || compact;
    let stack_controls = compact || vp.width < 460.0;
    let row_title_sz = T::scaled(
        if touch {
            T::BODY_MOBILE
        } else {
            T::BODY_DESKTOP
        },
        vp.text_scale,
    );
    let row_title_lh = T::scaled_line_height(if touch { 21.0 } else { 20.0 }, vp.text_scale);
    let row_sub_sz = T::scaled(T::CAPTION, vp.text_scale);
    let row_sub_lh = T::scaled_line_height(17.5, vp.text_scale);
    let micro_sz = T::scaled(T::MICRO, vp.text_scale);
    let row_min_h = if touch { 52.0 } else { 46.0 };
    let row_px = if compact { 12.0 } else { 14.0 };
    let row_py = if touch { 11.0 } else { 10.0 };
    let privacy_open = signal(false);
    let has_uncopied_rec_untracked = move || {
        nb.pending_recovery_code.with_untracked(Option::is_some)
            && !nb.security_recovery_copied.get_untracked()
    };
    let request_close = move || {
        if nb.busy.get_untracked() {
            return;
        }
        if has_uncopied_rec_untracked() {
            nb.security_pending_lock_after_uncopied.set(false);
            nb.security_confirm_uncopied_close_open.set(true);
        } else {
            close();
        }
    };

    let hbg = row_hover_wash();
    let pbg = row_press_wash();
    let interactive_row = move |id: &str, cb: Box<dyn Fn() + 'static>| {
        let mut r = ui_pressable(id, cb)
            .w_full()
            .min_h(px(row_min_h))
            .px(px(row_px))
            .py(px(row_py))
            .bg(P::transparent())
            .active(move |s| s.opacity(1.0).bg(pbg))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(10.0));
        if !touch {
            r = r.hover(move |s| s.bg(hbg));
        }
        r
    };

    let row_icon = |ic: I, color: AdaptiveColor| {
        center_v(
            view()
                .flex_shrink_0()
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(R::SM))
                .bg(P::surface())
                .border_1()
                .border_color(P::line()),
        )
        .child(tide_icon(ic, 15.0, color))
    };

    let pw_header_row = interactive_row(
        "nb-sec-toggle-chpw",
        Box::new(move || {
            if nb.busy.get_untracked() {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            let next = !nb.change_pw_expanded.get_untracked();
            if !next {
                nb.error_text.set(None);
                nb.pw_old_input.set(String::new());
                nb.pw_input.set(String::new());
                nb.pw_confirm_input.set(String::new());
            }
            nb.change_pw_expanded.set(next);
        }),
    )
    .child(
        ui_row(10.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(row_icon(I::KeyRound, P::ink2()))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tm(store.t("notebookPasswordLabel"), row_title_sz, P::ink())
                            .line_height(px(row_title_lh))
                            .truncate(),
                    )
                    .child(
                        tc(
                            store.t("notebookSecurityPasswordSub"),
                            row_sub_sz,
                            P::ink3(),
                        )
                        .line_height(px(row_sub_lh)),
                    ),
            ),
    )
    .child(dynamic(move || {
        let open = nb.change_pw_expanded.get();
        ui_row(4.0)
            .flex_shrink_0()
            .items_center()
            .child(
                tm(
                    store.tr(if open {
                        "notebookSecurityCollapse"
                    } else {
                        "notebookSecurityChangePwShort"
                    }),
                    row_sub_sz,
                    if open { P::ink2() } else { P::accent() },
                )
                .line_height(px(row_sub_lh)),
            )
            .child(tide_icon(
                if open {
                    I::ChevronDown
                } else {
                    I::ChevronRight
                },
                15.0,
                P::ink3(),
            ))
    }));

    let change_pw_section = dynamic(move || {
        if !nb.change_pw_expanded.get() {
            return view();
        }
        let old_ref = element_ref();
        let new_ref = element_ref();
        let new2_ref = element_ref();
        let submit_pw = move || {
            if nb.busy.get_untracked() {
                return;
            }
            old_ref.commit_composition();
            new_ref.commit_composition();
            new2_ref.commit_composition();
            notebook_api::submit_change_vault_password(store);
        };
        let cancel_pw = move || {
            if nb.busy.get_untracked() {
                return;
            }
            nb.error_text.set(None);
            nb.pw_old_input.set(String::new());
            nb.pw_input.set(String::new());
            nb.pw_confirm_input.set(String::new());
            nb.change_pw_expanded.set(false);
        };
        ui_col(10.0)
            .test_id("nb-sec-chpw-panel")
            .w_full()
            .px(px(row_px))
            .py(px(12.0))
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .child(oarchat_dialog_field(
                store.tr("notebookSecurityOldPw"),
                None,
                nb_password_field_with_ref(
                    "nb-sec-old-pw",
                    "nb-sec-old-pw-eye",
                    store,
                    nb.pw_old_input,
                    &store.tr("notebookSecurityOldPw"),
                    vp,
                    !touch,
                    nb.error_text,
                    old_ref,
                    submit_pw,
                ),
            ))
            .child(oarchat_dialog_field(
                store.tr("notebookSecurityNewPw"),
                None,
                nb_password_field_with_ref(
                    "nb-sec-new-pw",
                    "nb-sec-new-pw-eye",
                    store,
                    nb.pw_input,
                    &store.tr("notebookPasswordPlaceholder"),
                    vp,
                    false,
                    nb.error_text,
                    new_ref,
                    submit_pw,
                ),
            ))
            .child(oarchat_dialog_field(
                store.tr("notebookPasswordConfirmLabel"),
                None,
                nb_password_field_with_ref(
                    "nb-sec-new-pw2",
                    "nb-sec-new-pw2-eye",
                    store,
                    nb.pw_confirm_input,
                    &store.tr("notebookPasswordConfirmPlaceholder"),
                    vp,
                    false,
                    nb.error_text,
                    new2_ref,
                    submit_pw,
                ),
            ))
            .child(nb_inline_error_row("nb-sec-err-banner", nb.error_text))
            .child(
                tc(store.t("notebookSecurityChangeHint"), micro_sz, P::ink3())
                    .line_height(px(T::scaled_line_height(16.0, vp.text_scale))),
            )
            .child(dynamic(move || {
                let busy = nb.busy.get();
                ui_row(8.0)
                    .w_full()
                    .justify_end()
                    .pt(px(2.0))
                    .child(oarchat_action_button(
                        "nb-sec-cancel-pw",
                        None,
                        store.tr("cancel"),
                        OarChatButtonVariant::Ghost,
                        vp,
                        !busy,
                        false,
                        false,
                        cancel_pw,
                    ))
                    .child(oarchat_action_button(
                        "nb-sec-save-pw",
                        None,
                        store.tr(if busy {
                            "notebookPasswordDeriving"
                        } else {
                            "save"
                        }),
                        OarChatButtonVariant::Primary,
                        vp,
                        !busy,
                        false,
                        false,
                        submit_pw,
                    ))
            }))
    });

    let biometric_section = when(
        move || nb.biometric_available.get(),
        move || {
            ui_col(0.0).w_full().child(ui_divider()).child(
                ui_row(10.0)
                    .w_full()
                    .min_h(px(row_min_h))
                    .px(px(row_px))
                    .py(px(row_py))
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(10.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .child(row_icon(I::Fingerprint, P::ink2()))
                            .child(
                                ui_col(2.0)
                                    .flex_1()
                                    .min_w(px(0.0))
                                    .child(
                                        tm(
                                            store.t("notebookSecurityBiometric"),
                                            row_title_sz,
                                            P::ink(),
                                        )
                                        .line_height(px(row_title_lh))
                                        .truncate(),
                                    )
                                    .child(
                                        tc(
                                            store.t("notebookSecurityBiometricSub"),
                                            row_sub_sz,
                                            P::ink3(),
                                        )
                                        .line_height(px(row_sub_lh)),
                                    ),
                            ),
                    )
                    .child(oarchat_switch(
                        "nb-sec-bio-switch",
                        nb.touch_id_enabled,
                        move |next| notebook_api::set_touch_id_enabled(store, next),
                    )),
            )
        },
    );

    let recovery_row = interactive_row(
        "nb-sec-regen-rec",
        Box::new(move || {
            if nb.busy.get_untracked() {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            if nb.has_recovery_code.get_untracked()
                || nb.pending_recovery_code.with_untracked(Option::is_some)
            {
                nb.security_confirm_regen_open.set(true);
            } else {
                notebook_api::regenerate_recovery_code(store);
            }
        }),
    )
    .child(
        ui_row(10.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(row_icon(I::RefreshCw, P::ink2()))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tm(
                            store.t("notebookSecurityRecoveryLabel"),
                            row_title_sz,
                            P::ink(),
                        )
                        .line_height(px(row_title_lh))
                        .truncate(),
                    )
                    .child(
                        tc(
                            move || {
                                if nb.has_recovery_code.get() {
                                    store.tr("notebookSecurityRecoverySetSub")
                                } else {
                                    store.tr("notebookSecurityRecoveryUnsetSub")
                                }
                            },
                            row_sub_sz,
                            P::ink3(),
                        )
                        .line_height(px(row_sub_lh)),
                    ),
            ),
    )
    .child(dynamic(move || {
        let has_rec = nb.has_recovery_code.get();
        ui_row(4.0)
            .flex_shrink_0()
            .items_center()
            .child(
                tm(
                    store.tr(if has_rec {
                        "notebookSecurityRecoveryRegenShort"
                    } else {
                        "notebookSecurityRecoveryGenerateShort"
                    }),
                    row_sub_sz,
                    P::accent(),
                )
                .line_height(px(row_sub_lh)),
            )
            .child(tide_icon(I::ChevronRight, 15.0, P::ink3()))
    }));

    let recovery_display = dynamic(move || {
        let Some(code) = nb.pending_recovery_code.get() else {
            return view();
        };
        let copy_c = code.clone();
        ui_col(8.0)
            .test_id("nb-sec-recovery-card")
            .w_full()
            .px(px(row_px))
            .py(px(12.0))
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .child(
                ui_row(8.0)
                    .w_full()
                    .p(px(10.0))
                    .rounded(px(R::SM))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .items_center()
                    .justify_between()
                    .child(
                        tb(code, T::scaled(13.0, vp.text_scale), P::ink())
                            .font_family(oarchat_theme::TideFontFamilies::MONO)
                            .tabular_nums()
                            .select_text()
                            .flex_1()
                            .min_w(px(0.0)),
                    ),
            )
            .child({
                let warn_txt = tc(
                    store.t("notebookSecurityRecoveryOnceWarn"),
                    micro_sz,
                    P::amber_text(),
                )
                .line_height(px(T::scaled_line_height(16.0, vp.text_scale)));
                let copy_btn = oarchat_action_button(
                    "nb-sec-copy-rec",
                    Some(I::Copy),
                    store.tr("notebookRecoveryCopy"),
                    OarChatButtonVariant::Secondary,
                    vp,
                    true,
                    stack_controls,
                    false,
                    move || {
                        let copied_code = copy_c.clone();
                        let write = nsh_core::element::set_clipboard_text(copy_c.clone());
                        crate::live_api::spawn_app(async move {
                            if matches!(write.await, nsh_core::element::ClipboardWrite::Failed) {
                                store
                                    .show_toast(store.tr("toastCopyFailed"), OpsToastTone::Warning);
                            } else {
                                // Store-owned signal never panics after dialog unmount (W6-01),
                                // and verify the copied string still matches the current code
                                // so a stale async write cannot mark a regenerated code copied.
                                if nb.pending_recovery_code.with_untracked(|cur| {
                                    cur.as_deref() == Some(copied_code.as_str())
                                }) {
                                    nb.security_recovery_copied.set(true);
                                }
                                store.show_toast(
                                    store.tr("notebookRecoveryCopied"),
                                    OpsToastTone::Success,
                                );
                            }
                        });
                    },
                );
                if stack_controls {
                    ui_col(8.0).w_full().child(warn_txt).child(copy_btn)
                } else {
                    ui_row(8.0)
                        .w_full()
                        .items_center()
                        .justify_between()
                        .child(warn_txt.flex_1().min_w(px(0.0)))
                        .child(copy_btn)
                }
            })
    });

    let access_group = ui_col(6.0)
        .w_full()
        .child(
            view().px(px(4.0)).child(
                ui_txt(
                    store.t("notebookSecuritySectionAccess"),
                    micro_sz,
                    FontWeight::SEMIBOLD,
                    P::ink3(),
                )
                .line_height(px(T::scaled_line_height(15.0, vp.text_scale))),
            ),
        )
        .child(
            ui_col(0.0)
                .w_full()
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(pw_header_row)
                .child(change_pw_section)
                .child(biometric_section)
                .child(ui_divider())
                .child(recovery_row)
                .child(recovery_display),
        );

    let fp_str = nb.key_fingerprint.get_untracked();
    let privacy_header = interactive_row(
        "nb-sec-privacy-toggle",
        Box::new(move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            privacy_open.set(!privacy_open.get_untracked());
        }),
    )
    .child(
        ui_row(10.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .child(row_icon(I::Lock, P::green()))
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tm(
                            store.t("notebookSecurityPrivacyTitle"),
                            row_title_sz,
                            P::ink(),
                        )
                        .line_height(px(row_title_lh))
                        .truncate(),
                    )
                    .child(
                        tc(store.t("notebookSecurityPrivacySub"), row_sub_sz, P::ink3())
                            .line_height(px(row_sub_lh)),
                    ),
            ),
    )
    .child(dynamic(move || {
        tide_icon(
            if privacy_open.get() {
                I::ChevronDown
            } else {
                I::ChevronRight
            },
            15.0,
            P::ink3(),
        )
    }));

    let privacy_body = dynamic(move || {
        if !privacy_open.get() {
            return view();
        }
        let fp_copy = fp_str.clone();
        let copy_sz = if touch { 44.0 } else { 28.0 };
        let copy_fp_btn = center_v(with_icon_btn_feedback_store(
            ui_pressable("nb-sec-copy-fp", move || {
                copy_notebook_text(store, fp_copy.clone(), "toastCopiedClipboard");
            })
            .flex_shrink_0()
            .w(px(copy_sz))
            .h(px(copy_sz))
            .rounded(px(R::SM))
            .tooltip(oarchat_tooltip(store.tr("copyText"))),
            store,
        ))
        .child(tide_icon(I::Copy, 14.0, P::ink3()));

        let scope_item = |ic: I,
                          ic_color: AdaptiveColor,
                          title_k: &'static str,
                          body_k: &'static str| {
            ui_row(8.0)
                .w_full()
                .items_start()
                .child(
                    view()
                        .flex_shrink_0()
                        .pt(px(2.0))
                        .child(tide_icon(ic, 14.0, ic_color)),
                )
                .child(
                    ui_col(3.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .child(
                            ui_txt(store.t(title_k), row_sub_sz, FontWeight::SEMIBOLD, P::ink())
                                .line_height(px(row_sub_lh)),
                        )
                        .child(
                            tc(store.t(body_k), row_sub_sz, P::ink2())
                                .line_height(px(T::scaled_line_height(18.5, vp.text_scale))),
                        ),
                )
        };

        ui_col(12.0)
            .test_id("nb-sec-privacy-panel")
            .w_full()
            .px(px(row_px))
            .py(px(12.0))
            .bg(P::surface())
            .border_t_1()
            .border_color(P::line())
            .child(scope_item(
                I::Shield,
                P::green(),
                "notebookSecurityServerHiddenTitle",
                "notebookSecurityServerHiddenList",
            ))
            .child(ui_divider())
            .child(scope_item(
                I::Info,
                P::ink3(),
                "notebookSecurityServerVisibleTitle",
                "notebookSecurityServerVisibleList",
            ))
            .child(ui_divider())
            .child(
                ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(
                                tm(
                                    store.t("notebookSecurityFingerprintLabel"),
                                    micro_sz,
                                    P::ink3(),
                                )
                                .line_height(px(T::scaled_line_height(15.0, vp.text_scale))),
                            )
                            .child(
                                tm(fp_str.clone(), row_sub_sz, P::ink())
                                    .font_family(oarchat_theme::TideFontFamilies::MONO)
                                    .tabular_nums()
                                    .line_height(px(row_sub_lh)),
                            ),
                    )
                    .child(copy_fp_btn),
            )
    });

    let privacy_group = ui_col(0.0)
        .w_full()
        .rounded(px(R::MD))
        .bg(P::subtle())
        .border_1()
        .border_color(P::line())
        .overflow_hidden()
        .child(privacy_header)
        .child(privacy_body);

    let body = ui_col(14.0)
        .w_full()
        .child(dynamic(move || {
            if nb.change_pw_expanded.get() {
                return view();
            }
            let Some(err) = nb.error_text.get() else {
                return view();
            };
            oarchat_dialog_banner("nb-sec-err-banner", err, OarChatDialogBannerTone::Error)
        }))
        .child(access_group)
        .child(privacy_group);

    let lock_btn = dynamic(move || {
        let busy = nb.busy.get();
        oarchat_action_button(
            "nb-sec-lock-now",
            Some(I::Lock),
            store.tr("notebookSecurityLockNow"),
            OarChatButtonVariant::Secondary,
            vp,
            !busy,
            compact,
            false,
            move || {
                if nb.busy.get_untracked() {
                    return;
                }
                if has_uncopied_rec_untracked() {
                    nb.security_pending_lock_after_uncopied.set(true);
                    nb.security_confirm_uncopied_close_open.set(true);
                } else {
                    close();
                    notebook_api::lock_vault_now(store);
                }
            },
        )
    });
    let done_btn = dynamic(move || {
        let pw_open = nb.change_pw_expanded.get();
        let busy = nb.busy.get();
        oarchat_action_button(
            "nb-sec-done",
            None,
            store.tr("notebookDoneBtn"),
            if pw_open {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            },
            vp,
            !busy,
            compact,
            false,
            request_close,
        )
    });

    let header_sub = ui_row(6.0)
        .items_center()
        .child(
            view()
                .flex_shrink_0()
                .w(px(6.5))
                .h(px(6.5))
                .rounded(px(R::FULL))
                .bg(P::green_dot()),
        )
        .child(
            tc(store.t("notebookSecurityHeaderSub"), row_sub_sz, P::ink3())
                .flex_1()
                .min_w(px(0.0))
                .line_height(px(row_sub_lh))
                .truncate(),
        )
        .into_element();

    let sec_dialog = oarchat_rich_dialog_reactive(
        "nb-security-dialog",
        Some((I::Shield, OarChatDialogIconTone::Accent)),
        store.tr("notebookSecurityTitle"),
        Some(header_sub),
        468.0,
        vp,
        move || {
            !nb.busy.get()
                && !nb.security_confirm_regen_open.get()
                && !nb.security_confirm_uncopied_close_open.get()
        },
        request_close,
        body,
        Some(lock_btn.into_element()),
        done_btn,
    );
    // `Escape` & Android hardware back route through `request_cancel_active_overlay()`
    // in `state.rs` using the store-owned `security_*` signals (W6-01, W6-02).
    view()
        .absolute()
        .inset_0()
        .child(sec_dialog)
        .child(when(
            move || nb.security_confirm_regen_open.get(),
            move || {
                oarchat_confirm_dialog(
                    "nb-confirm-regen-recovery",
                    store.t("notebookSecurityRegenConfirmTitle"),
                    store.t("notebookSecurityRegenConfirmBody"),
                    store.t("cancel"),
                    store.t("notebookSecurityRecoveryRegenShort"),
                    true,
                    vp,
                    move || nb.security_confirm_regen_open.set(false),
                    move || {
                        nb.security_confirm_regen_open.set(false);
                        nb.security_recovery_copied.set(false);
                        notebook_api::regenerate_recovery_code(store);
                    },
                )
            },
        ))
        .child(when(
            move || nb.security_confirm_uncopied_close_open.get(),
            move || {
                oarchat_confirm_dialog(
                    "nb-confirm-uncopied-recovery",
                    store.t("notebookSecurityUncopiedCloseTitle"),
                    store.t("notebookSecurityUncopiedCloseBody"),
                    store.t("cancel"),
                    store.t("notebookSecurityUncopiedCloseConfirm"),
                    true,
                    vp,
                    move || {
                        nb.security_confirm_uncopied_close_open.set(false);
                        nb.security_pending_lock_after_uncopied.set(false);
                    },
                    move || {
                        nb.security_confirm_uncopied_close_open.set(false);
                        let do_lock = nb.security_pending_lock_after_uncopied.get_untracked();
                        nb.security_pending_lock_after_uncopied.set(false);
                        close();
                        if do_lock {
                            notebook_api::lock_vault_now(store);
                        }
                    },
                )
            },
        ))
}

pub(super) fn render_forgot_dialog(
    store: ClientStore,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let guarded_close = move || {
        if !nb.busy.get_untracked() {
            close();
        }
    };
    let rec_ref = element_ref();
    let rec_composing = signal(false);
    let submit_recovery = move || {
        if nb.busy.get_untracked() {
            return;
        }
        rec_ref.commit_composition();
        notebook_api::submit_recovery_code_unlock(store);
    };
    let rec_input_el = oarchat_input(
        "nb-forgot-code-input",
        nb.rec_input,
        store.t("notebookForgotCodePlaceholder"),
        vp,
        false,
    )
    .element_ref(&rec_ref)
    .auto_correct(false)
    .auto_capitalize(AutoCapitalize::None)
    .submit_behavior(SubmitBehavior::Submit)
    .on_composition_change(move |c: &Composition| rec_composing.set(c.composing))
    .on_change(move |s: &str| {
        nb.rec_input.set(s.to_string());
        if nb.error_text.with_untracked(Option::is_some) {
            nb.error_text.set(None);
        }
    })
    .on_submit(move |_: &str| {
        if rec_composing.get_untracked() {
            return;
        }
        submit_recovery();
    });

    let err_slot = dynamic(move || {
        let Some(err) = nb.error_text.get() else {
            return view();
        };
        view().w_full().pt(px(8.0)).child(oarchat_dialog_banner(
            "nb-forgot-err-banner",
            err,
            OarChatDialogBannerTone::Error,
        ))
    });
    let body = ui_col(12.0)
        .w_full()
        .child(
            ui_col(8.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .child(tb(store.t("notebookForgotCodeTitle"), T::SUBHEAD, P::ink()))
                .child(ui_col(0.0).w_full().child(rec_input_el).child(err_slot))
                .child(dynamic(move || {
                    let busy = nb.busy.get();
                    oarchat_action_button(
                        "nb-forgot-code-submit",
                        None,
                        store.tr(if busy {
                            "notebookPasswordDeriving"
                        } else {
                            "notebookForgotCodeSubmit"
                        }),
                        OarChatButtonVariant::Primary,
                        vp,
                        !busy,
                        false,
                        false,
                        submit_recovery,
                    )
                })),
        )
        .child(
            ui_col(8.0)
                .w_full()
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::red_soft())
                .border_1()
                .border_color(P::danger_border())
                .child(tb(
                    store.t("notebookForgotResetTitle"),
                    T::SUBHEAD,
                    P::red(),
                ))
                .child(
                    tc(store.t("notebookForgotResetSub"), T::CAPTION, P::ink2())
                        .line_height(px(18.0)),
                )
                .child(dynamic(move || {
                    let busy = nb.busy.get();
                    oarchat_action_button(
                        "nb-forgot-reset-btn",
                        None,
                        store.tr("notebookForgotResetBtn"),
                        OarChatButtonVariant::DangerSoft,
                        vp,
                        !busy,
                        false,
                        false,
                        move || {
                            if !nb.busy.get_untracked() {
                                store.overlay.set(Some(Ov::ConfirmResetNotebookVault));
                            }
                        },
                    )
                })),
        );

    let footer = ui_row(8.0).w_full().justify_end().child(dynamic(move || {
        let busy = nb.busy.get();
        oarchat_action_button(
            "nb-forgot-close",
            None,
            store.tr("cancel"),
            OarChatButtonVariant::Secondary,
            vp,
            !busy,
            false,
            false,
            guarded_close,
        )
    }));

    oarchat_rich_dialog_reactive(
        "nb-forgot-dialog",
        Some((I::KeyRound, OarChatDialogIconTone::Neutral)),
        store.tr("notebookForgotTitle"),
        None,
        460.0,
        vp,
        move || !nb.busy.get(),
        guarded_close,
        body,
        None,
        footer,
    )
}

pub(super) fn render_share_dialog(
    store: ClientStore,
    note_id: Uuid,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let note_snap = nb.find_any_note(note_id);
    let is_owner = note_snap.as_ref().is_some_and(|n| {
        store
            .current_user_id
            .get_untracked()
            .is_none_or(|me| me == n.owner_id)
    });
    if !is_owner
        || note_snap.as_ref().is_none_or(|n| {
            n.is_trashed()
                || n.is_locked_hidden()
                || (store.live_mode.get_untracked() && n.dek.is_none())
        })
    {
        nsh_core::element::after_answer(close);
        return view();
    }
    // Reactively auto-close if the target note is trashed, deleted, or re-locked
    // remotely while the Share dialog is open (W5-09).
    let closed_for_missing = stored(false);
    effect(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes_len_memo.get();
        let still_valid = nb.notes.with_untracked(|all| {
            all.iter().find(|n| n.id == note_id).is_some_and(|n| {
                let owner_ok = store
                    .current_user_id
                    .get_untracked()
                    .is_none_or(|me| me == n.owner_id);
                owner_ok
                    && !n.is_trashed()
                    && !n.is_locked_hidden()
                    && !(store.live_mode.get_untracked() && n.dek.is_none())
            })
        });
        if !still_valid && !closed_for_missing.get() {
            closed_for_missing.replace(true);
            nsh_core::element::after_answer(move || {
                close();
                store.show_toast(store.tr("errNotFound"), OpsToastTone::Warning);
            });
        }
    });
    let orig_scope = note_snap
        .as_ref()
        .map_or_else(|| "private".to_string(), |n| n.scope.clone());
    let orig_ch_id = note_snap.as_ref().and_then(|n| n.channel_id);
    let note_title = note_snap
        .as_ref()
        .map(|n| n.payload.title.trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| store.tr("notebookUntitled"));

    let avail_channels: Vec<(Uuid, String)> = untracked(|| {
        store
            .ordered_regular_channels()
            .into_iter()
            .map(|c| (c.id, c.name))
            .collect()
    });
    let has_avail_channels = !avail_channels.is_empty();
    let initial_ch_id: Option<Uuid> = nb
        .share_selected_channel_id
        .get_untracked()
        .filter(|cid| avail_channels.iter().any(|(id, _)| id == cid))
        .or_else(|| {
            let active = store.active_channel_id.get_untracked();
            avail_channels
                .iter()
                .find(|(id, _)| *id == active)
                .map(|(id, _)| *id)
        })
        .or_else(|| avail_channels.first().map(|(id, _)| *id));
    nsh_core::element::after_answer(move || {
        nb.share_selected_channel_id.set(initial_ch_id);
        if !has_avail_channels && nb.share_selected_scope.get_untracked() == "channel" {
            nb.share_selected_scope.set("private".to_string());
        }
        if let Some(cid) = initial_ch_id {
            notebook_api::fetch_channel_member_keys(store, cid);
        }
    });

    let channel_name_of = move |cid: Option<Uuid>| -> String {
        cid.and_then(|id| {
            store.channels.with_untracked(|chs| {
                chs.iter()
                    .find(|c| c.id == id && c.kind != "dm" && c.kind != "direct")
                    .map(|c| c.name.clone())
            })
        })
        .unwrap_or_default()
    };
    let cur_status_text = if orig_scope == "channel" {
        let cname = channel_name_of(orig_ch_id);
        if cname.is_empty() {
            store.tr("notebookShareChannelGeneric")
        } else {
            store.tr_args("notebookShareCurrentChannel", &[("channel", &cname)])
        }
    } else {
        store.tr("notebookShareCurrentPrivate")
    };
    let header_sub = ui_txt(
        format!("{note_title} · {cur_status_text}"),
        12.0,
        FontWeight::NORMAL,
        P::ink3(),
    )
    .line_height(px(17.0))
    .truncate()
    .into_element();

    let make_opt_card = move |id: &'static str,
                              scope_val: &'static str,
                              enabled: bool,
                              title_el: View,
                              desc: String| {
        let sel = computed(move || enabled && nb.share_selected_scope.get() == scope_val);
        let radio = center_v(
            view()
                .flex_shrink_0()
                .w(px(18.0))
                .h(px(18.0))
                .mt(px(2.0))
                .rounded(px(R::FULL))
                .border(px(1.5))
                .bg(move || {
                    if sel.get() {
                        P::brand_surface()
                    } else {
                        P::surface()
                    }
                })
                .border_color(move || {
                    if sel.get() {
                        P::brand_surface()
                    } else {
                        P::line_strong()
                    }
                }),
        )
        .child(when(
            move || sel.get(),
            move || tide_icon(I::Check, 11.0, P::on_brand()),
        ));
        let mut card = ui_pressable(id, move || {
            if !enabled {
                return;
            }
            store.trigger_haptic(nsh_core::Haptic::Selection);
            nb.share_selected_scope.set(scope_val.to_string());
        })
        .w_full()
        .min_h(px(if vp.is_touch { 56.0 } else { 48.0 }))
        .p(px(12.0))
        .rounded(px(R::MD))
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
        .bg(move || {
            if sel.get() {
                P::accent_soft()
            } else {
                P::subtle()
            }
        })
        .border_1()
        .border_color(move || {
            if sel.get() {
                P::accent_border()
            } else {
                P::line()
            }
        })
        .flex_row()
        .items_start()
        .gap(px(10.0))
        .child(radio)
        .child(
            ui_col(3.0)
                .flex_1()
                .min_w(px(0.0))
                .child(title_el)
                .child(tc(desc, T::CAPTION, P::ink2()).line_height(px(18.0))),
        );
        if enabled {
            card = card
                .hover(move |s| {
                    s.border_color(move || {
                        if sel.get() {
                            P::accent_border()
                        } else {
                            P::line_strong()
                        }
                    })
                })
                .active(|s| s.opacity(0.86));
        } else {
            card = card.opacity(0.5);
        }
        card
    };

    let private_title = view().child(tb(store.tr("notebookSharePrivate"), T::SUBHEAD, P::ink()));
    let channel_title = view().child(dynamic(move || {
        let sel_cid = nb.share_selected_channel_id.get();
        let cname = channel_name_of(sel_cid);
        let lbl = if !cname.is_empty() {
            store.tr_args("notebookShareChannel", &[("channel", &cname)])
        } else {
            store.tr("notebookShareChannelGeneric")
        };
        tb(lbl, T::SUBHEAD, P::ink())
    }));

    let avail_for_picker = avail_channels.clone();
    let channel_section = dynamic(move || {
        if nb.share_selected_scope.get() != "channel" {
            return view();
        }
        let mut col = ui_col(10.0).w_full();

        if !avail_for_picker.is_empty() {
            let chip_h = if vp.is_touch { 44.0 } else { 30.0 };
            let chips = avail_for_picker.iter().enumerate().fold(
                view()
                    .test_id("nb-share-channel-picker")
                    .w_full()
                    .flex_row()
                    .flex_wrap()
                    .gap(px(6.0)),
                |wrap, (idx, (cid, cname))| {
                    let cid_val = *cid;
                    let cname_lbl = cname.clone();
                    let is_sel =
                        computed(move || nb.share_selected_channel_id.get() == Some(cid_val));
                    wrap.child(
                        ui_pressable(&format!("nb-share-ch-{idx}"), move || {
                            if nb.share_selected_channel_id.get_untracked() != Some(cid_val) {
                                store.trigger_haptic(nsh_core::Haptic::Selection);
                                nb.share_selected_channel_id.set(Some(cid_val));
                                notebook_api::fetch_channel_member_keys(store, cid_val);
                            }
                        })
                        .min_h(px(chip_h))
                        .px(px(if vp.is_touch { 12.0 } else { 10.0 }))
                        .rounded(px(R::FULL))
                        .cursor(Cursor::Pointer)
                        .bg(move || {
                            if is_sel.get() {
                                P::accent_soft()
                            } else {
                                P::surface()
                            }
                        })
                        .border_1()
                        .border_color(move || {
                            if is_sel.get() {
                                P::accent_border()
                            } else {
                                P::line()
                            }
                        })
                        .hover(move |s| {
                            s.bg(move || {
                                if is_sel.get() {
                                    P::accent_soft()
                                } else {
                                    P::subtle()
                                }
                            })
                            .border_color(move || {
                                if is_sel.get() {
                                    P::accent_border()
                                } else {
                                    P::line_strong()
                                }
                            })
                        })
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(tide_icon(I::Hash, 11.5, move || {
                            if is_sel.get() { P::accent() } else { P::ink3() }
                        }))
                        .child(
                            tm(
                                cname_lbl,
                                if vp.is_touch { 13.0 } else { 12.0 },
                                move || {
                                    if is_sel.get() { P::accent() } else { P::ink2() }
                                },
                            )
                            .line_height(px(17.0)),
                        ),
                    )
                },
            );
            col = col.child(
                ui_col(6.0)
                    .w_full()
                    .child(tm(store.t("notebookSharePickChannel"), T::MICRO, P::ink3()))
                    .child(chips),
            );
        }

        // Reactive member E2EE readiness panel — re-renders live when async
        // member keys arrive or when user switches the target channel.
        let members_card = view()
            .test_id("nb-share-members-list")
            .w_full()
            .p(px(12.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .child(dynamic(move || {
                let loading = nb.channel_member_keys_loading.get();
                let members = nb.channel_member_keys.get();
                if loading {
                    return ui_row(6.0)
                        .w_full()
                        .items_center()
                        .child(tide_icon(I::Clock, 13.0, P::ink3()))
                        .child(tc(
                            store.t("notebookShareMembersLoading"),
                            T::CAPTION,
                            P::ink3(),
                        ));
                }
                let total = members.len();
                let ready = members
                    .iter()
                    .filter(|m| !m.x25519_public_key_b64.trim().is_empty())
                    .count();
                let badge_txt = store.tr_args(
                    "notebookShareMembersReadyBadge",
                    &[("ready", &ready.to_string()), ("total", &total.to_string())],
                );
                let header_row = ui_row(8.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(tm(
                        store.t("notebookShareMembersTitle"),
                        T::MICRO,
                        P::ink2(),
                    ))
                    .child(
                        view()
                            .px(px(7.0))
                            .py(px(2.0))
                            .rounded(px(R::FULL))
                            .bg(if ready > 0 {
                                P::green_soft()
                            } else {
                                P::surface()
                            })
                            .border_1()
                            .border_color(if ready > 0 {
                                P::green_border()
                            } else {
                                P::line()
                            })
                            .child(tm(
                                badge_txt,
                                11.0,
                                if ready > 0 { P::green() } else { P::ink3() },
                            )),
                    );

                if members.is_empty() {
                    return ui_col(6.0).w_full().child(header_row).child(
                        tc(store.t("notebookShareMembersEmpty"), T::CAPTION, P::ink3())
                            .line_height(px(18.0)),
                    );
                }

                let chips = members.into_iter().fold(
                    view().w_full().flex_row().flex_wrap().gap(px(6.0)),
                    |wrap, m| {
                        let has_key = !m.x25519_public_key_b64.trim().is_empty();
                        let mut pill = ui_row(4.0)
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(R::FULL))
                            .bg(if has_key {
                                P::green_soft()
                            } else {
                                P::surface()
                            })
                            .border_1()
                            .border_color(if has_key {
                                P::green_border()
                            } else {
                                P::line()
                            })
                            .items_center()
                            .child(tide_icon(
                                if has_key { I::Lock } else { I::Clock },
                                11.0,
                                if has_key { P::green() } else { P::ink3() },
                            ))
                            .child(tm(
                                m.display_name,
                                T::MICRO,
                                if has_key { P::ink() } else { P::ink2() },
                            ));
                        if !has_key {
                            pill = pill.child(tc(
                                store.t("notebookShareMemberPending"),
                                11.0,
                                P::ink3(),
                            ));
                        }
                        wrap.child(pill)
                    },
                );

                let mut inner = ui_col(8.0).w_full().child(header_row).child(chips);
                if ready < total {
                    inner = inner.child(
                        tc(store.t("notebookSharePendingHint"), 11.0, P::ink3())
                            .line_height(px(16.0)),
                    );
                }
                inner
            }));
        col = col.child(members_card);

        // Optional toggle to also post an encrypted card to the selected channel.
        let send_card_row = ui_row(12.0)
            .test_id("nb-share-send-card-row")
            .w_full()
            .min_h(px(if vp.is_touch { 52.0 } else { 44.0 }))
            .px(px(12.0))
            .py(px(10.0))
            .rounded(px(R::MD))
            .bg(P::subtle())
            .border_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(dynamic(move || {
                        let cname = channel_name_of(nb.share_selected_channel_id.get());
                        tm(
                            store.tr_args("notebookShareSendToggleTitle", &[("channel", &cname)]),
                            if vp.is_touch { 14.0 } else { 13.0 },
                            P::ink(),
                        )
                        .line_height(px(18.0))
                    }))
                    .child(
                        tc(store.t("notebookShareSendToggleSub"), 11.0, P::ink3())
                            .line_height(px(16.0)),
                    ),
            )
            .child(oarchat_switch(
                "nb-share-send-card-switch",
                nb.share_send_card,
                |_| {},
            ));
        col.child(send_card_row)
    });

    let body = ui_col(10.0)
        .w_full()
        .child(make_opt_card(
            "nb-share-opt-private",
            "private",
            true,
            private_title,
            store.tr("notebookSharePrivateDesc"),
        ))
        .child(make_opt_card(
            "nb-share-opt-channel",
            "channel",
            has_avail_channels,
            channel_title,
            store.tr("notebookShareChannelDesc"),
        ))
        .child(channel_section);

    let orig_scope_footer = orig_scope;
    let stack_footer = vp.is_compact_overlay() && (vp.width <= 440.0 || vp.text_scale > 1.1);
    let footer = dynamic(move || {
        let is_ch = nb.share_selected_scope.get() == "channel";
        let sel_cid = nb.share_selected_channel_id.get();
        let want_send = nb.share_send_card.get();
        let members_loading = nb.channel_member_keys_loading.get();
        let cname = channel_name_of(sel_cid);
        let can_save = !is_ch
            || (has_avail_channels && sel_cid.is_some() && !cname.is_empty() && !members_loading);
        let primary_label = if is_ch {
            if want_send && !cname.is_empty() {
                store.tr_args("notebookShareSendCard", &[("channel", &cname)])
            } else {
                store.tr("notebookShareSaveOnly")
            }
        } else if orig_scope_footer == "channel" {
            store.tr("notebookShareSavePrivate")
        } else {
            store.tr("done")
        };
        let is_noop_private = !is_ch && orig_scope_footer == "private";
        let cancel_btn = oarchat_action_button(
            "nb-share-cancel",
            None,
            store.tr("cancel"),
            OarChatButtonVariant::Secondary,
            vp,
            true,
            stack_footer,
            false,
            close,
        );
        let save_btn = oarchat_action_button(
            "nb-share-save",
            None,
            primary_label,
            OarChatButtonVariant::Primary,
            vp,
            can_save,
            stack_footer,
            false,
            move || {
                if !can_save {
                    return;
                }
                let valid_now = nb.notes.with_untracked(|all| {
                    all.iter().find(|n| n.id == note_id).is_some_and(|n| {
                        !n.is_trashed()
                            && !n.is_locked_hidden()
                            && !(store.live_mode.get_untracked() && n.dek.is_none())
                    })
                });
                if !valid_now {
                    close();
                    store.show_toast(store.tr("errNotFound"), OpsToastTone::Warning);
                    return;
                }
                if is_noop_private {
                    close();
                    return;
                }
                notebook_api::share_note_and_send_card(
                    store,
                    note_id,
                    if is_ch {
                        "channel".to_string()
                    } else {
                        "private".to_string()
                    },
                    if is_ch { sel_cid } else { None },
                    is_ch && want_send,
                );
            },
        );
        if stack_footer {
            ui_col(8.0).w_full().child(save_btn).child(cancel_btn)
        } else {
            ui_row(8.0)
                .w_full()
                .justify_end()
                .child(view().flex_shrink_0().child(cancel_btn))
                .child(
                    view()
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .max_w(px(280.0))
                        .child(save_btn),
                )
        }
    });

    oarchat_rich_dialog(
        "nb-share-dialog",
        Some((I::Share, OarChatDialogIconTone::Accent)),
        store.tr("notebookShareTitle"),
        Some(header_sub),
        468.0,
        vp,
        true,
        close,
        body,
        None,
        footer,
    )
}

pub(super) fn render_new_template_dialog(
    store: ClientStore,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    nb_ctx::render_responsive_new_note_overlay(store, vp, close)
}

pub(super) fn render_more_sheet(
    store: ClientStore,
    note_id: Uuid,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    nb_ctx::render_responsive_note_more_overlay(store, note_id, vp, close)
}

pub(super) fn collect_ordered_folders(
    all: &[DecryptedNotebookFolder],
) -> Vec<(DecryptedNotebookFolder, usize)> {
    NotebookClientState::ordered_folders_with_depth(all)
}

pub(super) fn render_folder_editor_dialog(
    store: ClientStore,
    editing_id: Option<Uuid>,
    auto_move_note_id: Option<Uuid>,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let touch = vp.is_touch || vp.is_compact_overlay();
    let is_edit = editing_id.is_some();
    let composing = signal(false);
    let name_ref = element_ref();

    let submit_from_enter = {
        let r = name_ref;
        move || {
            if composing.get_untracked() {
                return;
            }
            r.commit_composition();
            let name = nb.folder_editor_name.get_untracked();
            let parent = nb.folder_editor_parent.get_untracked();
            let color = nb.folder_editor_color.get_untracked();
            let ok = if let Some(fid) = editing_id {
                notebook_api::update_encrypted_folder(store, fid, name, parent, color)
            } else {
                notebook_api::create_encrypted_folder(store, name, parent, color, auto_move_note_id)
                    .is_some()
            };
            if ok {
                close();
            }
        }
    };
    let submit_from_button = {
        let r = name_ref;
        move || {
            // Clicking the submit button commits any active IME preedit instead
            // of silently ignoring the click.
            r.commit_composition();
            let name = nb.folder_editor_name.get_untracked();
            let parent = nb.folder_editor_parent.get_untracked();
            let color = nb.folder_editor_color.get_untracked();
            let ok = if let Some(fid) = editing_id {
                notebook_api::update_encrypted_folder(store, fid, name, parent, color)
            } else {
                notebook_api::create_encrypted_folder(store, name, parent, color, auto_move_note_id)
                    .is_some()
            };
            if ok {
                close();
            }
        }
    };

    // 5th parameter of `oarchat_input` is `masked: bool` — folder names must
    // NEVER be masked! Apply desktop auto_focus cleanly via `.auto_focus(!touch)`.
    let mut name_inp = oarchat_input(
        "nb-folder-name-input",
        nb.folder_editor_name,
        store.t("notebookFolderNamePlaceholder"),
        vp,
        false,
    )
    .element_ref(&name_ref)
    .submit_behavior(SubmitBehavior::Submit)
    .on_composition_change(move |c: &Composition| composing.set(c.composing))
    .on_change(move |s: &str| {
        nb.folder_editor_name.set(s.to_string());
        if nb.folder_editor_error.with_untracked(Option::is_some) {
            nb.folder_editor_error.set(None);
        }
    })
    .on_submit(move |_: &str| submit_from_enter());
    if !touch {
        let r = name_ref;
        nsh_core::element::after_answer(move || r.focus());
        name_inp = name_inp.auto_focus(true);
    }

    let name_field = oarchat_dialog_field(
        store.tr("notebookFolderNameLabel"),
        None,
        ui_col(4.0)
            .w_full()
            .child(name_inp)
            .child(nb_inline_error_row(
                "nb-folder-editor-err",
                nb.folder_editor_error,
            )),
    );

    let parent_list = dynamic(move || {
        let all_folders = nb.folders.get();
        if editing_id.is_some_and(|eid| !all_folders.iter().any(|f| f.id == eid)) {
            nsh_core::element::after_answer(move || {
                close();
                store.show_toast(store.tr("errNotFound"), OpsToastTone::Warning);
            });
            return view();
        }
        let ordered = collect_ordered_folders(&all_folders);
        let valid_parents: Vec<(DecryptedNotebookFolder, usize)> = ordered
            .into_iter()
            .filter(|(f, _)| {
                NotebookClientState::can_assign_folder_parent(&all_folders, editing_id, Some(f.id))
            })
            .collect();
        if nb
            .folder_editor_parent
            .get_untracked()
            .is_some_and(|pid| !valid_parents.iter().any(|(f, _)| f.id == pid))
        {
            nsh_core::element::after_answer(move || {
                nb.folder_editor_parent.set(None);
            });
        }
        let row_h = if touch { 44.0 } else { 34.0 };
        let has_choices = !valid_parents.is_empty();
        if !has_choices {
            // Sole option (creating first folder or no eligible parent): render a calm,
            // borderless neutral inset row with zero heavy selection box.
            oarchat_dialog_field(
                store.tr("notebookFolderParentLabel"),
                None,
                ui_row(8.0)
                    .test_id("nb-folder-parent-root")
                    .w_full()
                    .min_h(px(row_h))
                    .px(px(12.0))
                    .rounded(px(R::MD))
                    .bg(P::subtle())
                    .border_1()
                    .border_color(P::line())
                    .items_center()
                    .child(tide_icon(I::BookOpen, 14.0, P::ink3()))
                    .child(
                        tm(store.t("notebookFolderRootOption"), 13.0, P::ink2())
                            .flex_1()
                            .min_w(px(0.0))
                            .line_height(px(18.0))
                            .truncate(),
                    ),
            )
        } else {
            let pbg = row_press_wash();
            let mut list = ui_col(0.0).w_full();
            let root_sel = computed(move || nb.folder_editor_parent.get().is_none());
            list = list.child(
                ui_pressable("nb-folder-parent-root", move || {
                    if touch {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                    }
                    nb.folder_editor_parent.set(None);
                    nb.folder_editor_error.set(None);
                })
                .key("nb-parent-root")
                .w_full()
                .min_h(px(row_h))
                .px(px(12.0))
                .bg(move || {
                    if root_sel.get() {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    }
                })
                .hover(move |s| {
                    s.bg(move || {
                        if root_sel.get() {
                            P::accent_soft_hover()
                        } else {
                            P::subtle()
                        }
                    })
                })
                .active(move |s| s.opacity(1.0).bg(pbg))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    ui_row(8.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .items_center()
                        .child(tide_icon(I::BookOpen, 14.0, move || {
                            if root_sel.get() {
                                P::accent()
                            } else {
                                P::ink3()
                            }
                        }))
                        .child(view().flex_1().min_w(px(0.0)).child(dynamic(move || {
                            let s = root_sel.get();
                            ui_txt(
                                store.t("notebookFolderRootOption"),
                                13.0,
                                if s {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if s { P::accent() } else { P::ink() },
                            )
                            .line_height(px(18.0))
                            .truncate()
                        }))),
                )
                .child(when(
                    move || root_sel.get(),
                    move || tide_icon(I::Check, 14.5, P::accent()),
                )),
            );

            for (cand, depth) in valid_parents {
                let cid = cand.id;
                let cname = cand.payload.name.clone();
                let ccol = nb_ctx::folder_color_adaptive(cand.payload.color);
                let sel = computed(move || nb.folder_editor_parent.get() == Some(cid));
                list = list
                    .child(
                        view()
                            .key(format!("nb-parent-div-{cid}"))
                            .w_full()
                            .pl(px(12.0))
                            .child(ui_divider()),
                    )
                    .child(
                        ui_pressable(&format!("nb-folder-parent-{cid}"), move || {
                            if touch {
                                store.trigger_haptic(nsh_core::Haptic::Selection);
                            }
                            nb.folder_editor_parent.set(Some(cid));
                            nb.folder_editor_error.set(None);
                        })
                        .key(format!("nb-parent-{cid}"))
                        .w_full()
                        .min_h(px(row_h))
                        .pl(px(12.0 + ((depth + 1) as f32) * 14.0))
                        .pr(px(12.0))
                        .bg(move || {
                            if sel.get() {
                                P::accent_soft()
                            } else {
                                P::transparent()
                            }
                        })
                        .hover(move |s| {
                            s.bg(move || {
                                if sel.get() {
                                    P::accent_soft_hover()
                                } else {
                                    P::subtle()
                                }
                            })
                        })
                        .active(move |s| s.opacity(1.0).bg(pbg))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            ui_row(8.0)
                                .flex_1()
                                .min_w(px(0.0))
                                .overflow_hidden()
                                .items_center()
                                .child(tide_icon(I::Folder, 14.0, ccol))
                                .child(view().flex_1().min_w(px(0.0)).child(dynamic(move || {
                                    let s = sel.get();
                                    ui_txt(
                                        cname.clone(),
                                        13.0,
                                        if s {
                                            FontWeight::SEMIBOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        },
                                        if s { P::accent() } else { P::ink() },
                                    )
                                    .line_height(px(18.0))
                                    .truncate()
                                }))),
                        )
                        .child(when(
                            move || sel.get(),
                            move || tide_icon(I::Check, 14.5, P::accent()),
                        )),
                    );
            }

            let max_list_h = if touch { 132.0 } else { 156.0 };
            oarchat_dialog_field(
                store.tr("notebookFolderParentLabel"),
                None,
                view()
                    .test_id("nb-folder-parent-list")
                    .w_full()
                    .max_h(px(max_list_h))
                    .rounded(px(R::MD))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .overflow_hidden()
                    .child(
                        scroll()
                            .w_full()
                            .max_h(px(max_list_h - 2.0))
                            .bounces(false)
                            .oarchat_vertical_scroll(false)
                            .child(list),
                    ),
            )
        }
    });

    let color_picker = {
        let swatch_h = if touch { 44.0 } else { 34.0 };
        let swatch_px = if touch { 6.0 } else { 8.0 };
        let swatch_fs = T::scaled(if touch { 12.0 } else { 12.5 }, vp.text_scale);
        let make_swatch = |idx: usize, color: NotebookFolderColor| {
            let sel = computed(move || nb.folder_editor_color.get() == color);
            let tint = nb_ctx::folder_color_adaptive(color);
            let lbl_key = nb_ctx::folder_color_label_key(color);
            ui_pressable(&format!("nb-folder-color-{idx}"), move || {
                if touch {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                }
                nb.folder_editor_color.set(color);
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(swatch_h))
            .px(px(swatch_px))
            .rounded(px(R::SM))
            .bg(move || if sel.get() { P::surface() } else { P::subtle() })
            .border(move || px(if sel.get() { 1.5 } else { 1.0 }))
            .border_color(move || {
                if sel.get() {
                    P::selection_border()
                } else {
                    P::line()
                }
            })
            .hover(move |s| s.bg(move || if sel.get() { P::surface() } else { P::well() }))
            .flex_row()
            .items_center()
            .justify_center()
            .gap(px(4.5))
            .overflow_hidden()
            .child(tide_icon(I::Folder, 13.5, tint))
            .child(
                tm(store.t(lbl_key), swatch_fs, P::ink())
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .truncate(),
            )
        };
        let row1 = ui_row(6.0)
            .w_full()
            .child(make_swatch(0, NotebookFolderColor::ALL[0]))
            .child(make_swatch(1, NotebookFolderColor::ALL[1]))
            .child(make_swatch(2, NotebookFolderColor::ALL[2]));
        let row2 = ui_row(6.0)
            .w_full()
            .child(make_swatch(3, NotebookFolderColor::ALL[3]))
            .child(make_swatch(4, NotebookFolderColor::ALL[4]))
            .child(make_swatch(5, NotebookFolderColor::ALL[5]));
        oarchat_dialog_field(
            store.tr("notebookFolderColorLabel"),
            None,
            ui_col(6.0).w_full().child(row1).child(row2),
        )
    };

    let e2ee_note = ui_row(6.0)
        .w_full()
        .items_start()
        .child(
            view()
                .pt(px(2.0))
                .child(tide_icon(I::Shield, 12.0, P::green())),
        )
        .child(
            tc(store.t("notebookFolderE2eeFootnote"), T::MICRO, P::ink3())
                .flex_1()
                .line_height(px(16.0)),
        );

    let body = ui_col(11.0)
        .w_full()
        .child(name_field)
        .child(parent_list)
        .child(color_picker)
        .child(e2ee_note);

    let footer = ui_row(8.0)
        .w_full()
        .justify_end()
        .child(oarchat_button(
            "nb-folder-editor-cancel",
            store.tr("cancel"),
            OarChatButtonVariant::Secondary,
            vp,
            close,
        ))
        .child(oarchat_button(
            "nb-folder-editor-submit",
            store.tr(if is_edit {
                "notebookFolderSaveBtn"
            } else {
                "notebookFolderCreateBtn"
            }),
            OarChatButtonVariant::Primary,
            vp,
            submit_from_button,
        ));

    oarchat_rich_dialog(
        "nb-folder-editor-dialog",
        Some((I::Folder, OarChatDialogIconTone::Accent)),
        store.tr(if is_edit {
            "notebookFolderEditTitle"
        } else {
            "notebookFolderCreateTitle"
        }),
        None,
        444.0,
        vp,
        true,
        close,
        body,
        None,
        footer,
    )
}

pub(super) fn render_move_to_folder_overlay(
    store: ClientStore,
    note_id: Uuid,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let Some(initial_note) = nb.find_any_note(note_id).filter(|n| !n.is_trashed()) else {
        nsh_core::element::after_answer(close);
        return view();
    };
    let initial_title = if initial_note.payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        initial_note.payload.title.clone()
    };

    if vp.is_compact_overlay() || vp.is_touch {
        return view().absolute().inset_0().child(dynamic(move || {
            let _ = nb.struct_rev.get();
            let _ = nb.notes_len_memo.get();
            let all_folders = nb.folders.get();
            let Some(note) = nb.notes.with_untracked(|all| {
                all.iter()
                    .find(|n| n.id == note_id && !n.is_trashed())
                    .cloned()
            }) else {
                nsh_core::element::after_answer(close);
                return view();
            };
            let current_folder = note.folder_id;
            let note_title = if note.payload.title.trim().is_empty() {
                store.tr("notebookUntitled")
            } else {
                note.payload.title.clone()
            };
            let ordered = collect_ordered_folders(&all_folders);
            let counts = nb.folder_counts_memo.get();

            let mut rows = vec![
                SheetRow::action(
                    "nb-mv-unfiled",
                    I::Inbox,
                    store.tr("notebookFolderMoveRemove"),
                    move || {
                        close();
                        notebook_api::move_note_to_folder(store, note_id, None);
                    },
                )
                .with_selected(current_folder.is_none()),
            ];

            for (f, depth) in ordered {
                let fid = f.id;
                let fcol = nb_ctx::folder_color_adaptive(f.payload.color);
                let cnt = counts.get(&fid).copied().unwrap_or(0);
                let mut row = SheetRow::action(
                    format!("nb-mv-folder-{fid}"),
                    I::Folder,
                    f.payload.name,
                    move || {
                        if nb.find_folder_untracked(fid).is_none() {
                            store.show_toast(store.tr("errNotFound"), OpsToastTone::Warning);
                            return;
                        }
                        close();
                        notebook_api::move_note_to_folder(store, note_id, Some(fid));
                    },
                )
                .with_icon_color(fcol)
                .with_indent((depth as f32) * 16.0)
                .with_selected(current_folder == Some(fid));
                if cnt > 0 {
                    row = row.with_trailing(cnt.to_string());
                }
                rows.push(row);
            }

            let spec = BottomSheetSpec::new("nb-move-folder-sheet")
                .header(SheetHeader {
                    thumb: None,
                    icon: Some((I::Folder, SheetBadgeTone::Accent)),
                    title: store.tr("notebookFolderMoveTitle"),
                    subtitle: Some(note_title),
                    close_id: Some("nb-move-folder-sheet-close".to_string()),
                    close_label: store.tr("close"),
                })
                .group(rows)
                .group(vec![
                    SheetRow::action(
                        "nb-mv-create-new",
                        I::Plus,
                        store.tr("notebookFolderMoveNewBtn"),
                        move || {
                            close();
                            nb_ctx::open_folder_editor_overlay(store, None, None, Some(note_id));
                        },
                    )
                    .with_badge_tone(SheetBadgeTone::Accent),
                ])
                .footnote(store.tr("notebookFolderE2eeFootnote"));

            let safe_insets = move || {
                let c = store.viewport_chrome_memo.get();
                (c.safe_left, c.safe_right, c.safe_bottom)
            };
            oarchat_bottom_sheet_overlay(
                Some("nb-move-folder-sheet-backdrop"),
                Some("nb-move-folder-sheet-scrim"),
                spec,
                vp,
                safe_insets,
                close,
            )
        }));
    }

    // Desktop centered compact dialog (reactive to remote folder/note updates):
    let pbg = row_press_wash();
    let reactive_list = dynamic(move || {
        let _ = nb.struct_rev.get();
        let _ = nb.notes_len_memo.get();
        let all_folders = nb.folders.get();
        let Some(note) = nb.notes.with_untracked(|all| {
            all.iter()
                .find(|n| n.id == note_id && !n.is_trashed())
                .cloned()
        }) else {
            nsh_core::element::after_answer(close);
            return view();
        };
        let current_folder = note.folder_id;
        let ordered = collect_ordered_folders(&all_folders);
        let counts = nb.folder_counts_memo.get();

        let mut list = ui_col(0.0).w_full();
        let unfiled_active = current_folder.is_none();
        list = list.child(
            ui_pressable("nb-mv-unfiled", move || {
                close();
                notebook_api::move_note_to_folder(store, note_id, None);
            })
            .key("nb-mv-unfiled")
            .w_full()
            .min_h(px(36.0))
            .px(px(12.0))
            .bg(if unfiled_active {
                P::accent_soft()
            } else {
                P::transparent()
            })
            .hover(move |s| {
                s.bg(if unfiled_active {
                    P::accent_soft_hover()
                } else {
                    P::subtle()
                })
            })
            .active(move |s| s.opacity(1.0).bg(pbg))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                ui_row(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(tide_icon(
                        I::Inbox,
                        14.0,
                        if unfiled_active {
                            P::accent()
                        } else {
                            P::ink3()
                        },
                    ))
                    .child(
                        ui_txt(
                            store.t("notebookFolderMoveRemove"),
                            13.0,
                            if unfiled_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            },
                            if unfiled_active {
                                P::accent()
                            } else {
                                P::ink()
                            },
                        )
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                    ),
            )
            .child(when(
                move || unfiled_active,
                move || tide_icon(I::Check, 14.0, P::accent()),
            )),
        );

        for (f, depth) in ordered {
            let fid = f.id;
            let is_cur = current_folder == Some(fid);
            let fcol = nb_ctx::folder_color_adaptive(f.payload.color);
            let cnt = counts.get(&fid).copied().unwrap_or(0);
            list = list
                .child(
                    view()
                        .key(format!("nb-mv-div-{fid}"))
                        .w_full()
                        .pl(px(12.0))
                        .child(ui_divider()),
                )
                .child(
                    ui_pressable(&format!("nb-mv-folder-{fid}"), move || {
                        if nb.find_folder_untracked(fid).is_none() {
                            store.show_toast(store.tr("errNotFound"), OpsToastTone::Warning);
                            return;
                        }
                        close();
                        notebook_api::move_note_to_folder(store, note_id, Some(fid));
                    })
                    .key(format!("nb-mv-{fid}"))
                    .w_full()
                    .min_h(px(36.0))
                    .pl(px(12.0 + (depth as f32) * 16.0))
                    .pr(px(12.0))
                    .bg(if is_cur {
                        P::accent_soft()
                    } else {
                        P::transparent()
                    })
                    .hover(move |s| {
                        s.bg(if is_cur {
                            P::accent_soft_hover()
                        } else {
                            P::subtle()
                        })
                    })
                    .active(move |s| s.opacity(1.0).bg(pbg))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.0))
                    .child(
                        ui_row(8.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .items_center()
                            .child(tide_icon(I::Folder, 14.0, fcol))
                            .child(
                                ui_txt(
                                    f.payload.name,
                                    13.0,
                                    if is_cur {
                                        FontWeight::SEMIBOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    },
                                    if is_cur { P::accent() } else { P::ink() },
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                            ),
                    )
                    .child(
                        ui_row(6.0)
                            .flex_shrink_0()
                            .items_center()
                            .child(tm(cnt.to_string(), T::MICRO, P::ink3()).tabular_nums())
                            .child(when(
                                move || is_cur,
                                move || tide_icon(I::Check, 14.0, P::accent()),
                            )),
                    ),
                );
        }
        list
    });

    let body = ui_col(10.0)
        .w_full()
        .child(
            view()
                .w_full()
                .max_h(px(260.0))
                .rounded(px(R::MD))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .overflow_hidden()
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(258.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(reactive_list),
                ),
        )
        .child(
            ui_row(6.0)
                .w_full()
                .items_start()
                .child(
                    view()
                        .pt(px(2.0))
                        .child(tide_icon(I::Shield, 12.0, P::green())),
                )
                .child(
                    tc(store.t("notebookFolderE2eeFootnote"), T::MICRO, P::ink3())
                        .flex_1()
                        .line_height(px(16.0)),
                ),
        );

    let footer = ui_row(8.0)
        .w_full()
        .justify_between()
        .child(nb_action_btn(
            "nb-mv-create-new",
            I::Plus,
            store.tr("notebookFolderMoveNewBtn"),
            OarChatButtonVariant::Secondary,
            vp,
            move || {
                close();
                nb_ctx::open_folder_editor_overlay(store, None, None, Some(note_id));
            },
        ))
        .child(oarchat_button(
            "nb-mv-close",
            store.tr("close"),
            OarChatButtonVariant::Ghost,
            vp,
            close,
        ));

    oarchat_rich_dialog(
        "nb-move-folder-dialog",
        Some((I::Folder, OarChatDialogIconTone::Accent)),
        store.tr("notebookFolderMoveTitle"),
        Some(tc(initial_title, T::CAPTION, P::ink3()).into_element()),
        420.0,
        vp,
        true,
        close,
        body,
        None,
        footer,
    )
}

/* =========================================================================
8. DEDICATED E2EE ENCRYPTED IMAGE LIGHTBOX (FULL-RES ON-DEMAND DECRYPT)
========================================================================= */

pub(super) fn render_notebook_image_lightbox(
    store: ClientStore,
    items: Vec<NoteImageItem>,
    initial_index: usize,
    close: impl Fn() + Copy + 'static,
) -> View {
    if items.is_empty() {
        return view();
    }
    let nb = store.notebook;
    let items_arc = std::sync::Arc::new(items);
    let len = items_arc.len();
    let idx_sig = signal(initial_index.min(len - 1));
    let zoom_state = signal(oarchat_ui::ZoomViewportState {
        scale: 1.0,
        min_scale: 0.5,
        max_scale: 5.0,
        offset_x: 0.0,
        offset_y: 0.0,
    });
    let rot_deg = signal(0u32);
    let menu_pos: Signal<Option<(f32, f32)>> = signal(None);
    let stage_bounds = signal((0.0f32, 0.0f32));
    let mob_drag_x_anim = animated_value(0.0f32);
    let mob_drag_y = signal(0.0f32);
    let swipe_state: Stored<GallerySwipeState> = stored(GallerySwipeState::default());
    let pan_active: Stored<bool> = stored(false);
    let last_pan_end_ms: Stored<i64> = stored(0);
    let in_post_pan_guard = move || {
        let last = last_pan_end_ms.get();
        last > 0 && chrono::Utc::now().timestamp_millis().saturating_sub(last) < 260
    };
    let desktop_dragging = signal(false);
    let pan_prev: Stored<Option<(f32, f32)>> = stored(None);
    let tap_gen: Stored<u64> = stored(0);
    let ov_owner = nsh_core::prelude::Owner::current();
    let pinch_anim = animated_value(1.0);
    let live_pinch_scale = pinch_anim.interpolate(&[0.5, 1.0, 5.0, 7.0], &[0.5, 1.0, 5.0, 5.45]);
    let pinching: Stored<bool> = stored(false);
    let pinch_start_scale: Stored<f32> = stored(1.0);
    let pinch_anim_synced_to: Stored<f32> = stored(1.0);
    let pinch_consumed_touch: Stored<bool> = stored(false);
    let last_pinch_end_ms: Stored<i64> = stored(0);
    let in_post_pinch_guard = move || {
        let last = last_pinch_end_ms.get();
        last > 0 && chrono::Utc::now().timestamp_millis().saturating_sub(last) < 180
    };
    effect(move || {
        let sc = zoom_state.get().scale;
        if !pinching.get() && (pinch_anim_synced_to.get() - sc).abs() > 1e-4 {
            pinch_anim_synced_to.replace(sc);
            pinch_anim.set(sc);
        }
    });
    let is_touch = store.viewport_flags_memo.get_untracked().is_touch
        || store.viewport_flags_memo.get_untracked().is_compact_shell;
    let stage_vw_vh = move || -> (f32, f32) {
        let (sw, sh) = stage_bounds.get_untracked();
        let vw = if sw > 1.0 {
            sw
        } else {
            store.viewport.with_untracked(|v| v.width.max(320.0))
        };
        let vh = if sh > 1.0 {
            sh
        } else {
            store.viewport_height.get_untracked().max(360.0)
        };
        (vw, vh)
    };
    let reset_zoom = move || {
        let mut z = zoom_state.get_untracked();
        z.reset();
        zoom_state.set(z);
    };
    let step_zoom_delta = move |delta: f32| {
        let (vw, vh) = stage_vw_vh();
        let mut z = zoom_state.get_untracked();
        let cur_pct = (z.scale * 100.0).round();
        let next_scale = ((cur_pct + delta * 100.0) / 100.0).clamp(z.min_scale, z.max_scale);
        z.set_scale(next_scale, vw, vh);
        zoom_state.set(z);
    };
    let step_zoom_factor = move |factor: f32| {
        let (vw, vh) = stage_vw_vh();
        let mut z = zoom_state.get_untracked();
        z.zoom_by(factor, vw, vh);
        zoom_state.set(z);
    };

    let step = {
        let items_c = std::sync::Arc::clone(&items_arc);
        move |delta: isize| {
            let cur = idx_sig.get_untracked() as isize;
            let next = (cur + delta).clamp(0, (len - 1) as isize) as usize;
            if next != cur as usize {
                idx_sig.set(next);
                reset_zoom();
                rot_deg.set(0);
                if let Some(it) = items_c.get(next) {
                    notebook_api::ensure_notebook_image_full_decrypted(store, it);
                }
            }
        }
    };

    let title_bar = {
        let items_c = std::sync::Arc::clone(&items_arc);
        ui_row(10.0)
            .test_id("nb-lb-top-bar")
            .w_full()
            .min_h(move || px(store.viewport_chrome_memo.get().safe_top + 52.0))
            .pt(move || px(store.viewport_chrome_memo.get().safe_top + 10.0))
            .pl(move || {
                let c = store.viewport_chrome_memo.get();
                if c.controls_side == oarchat_ui::WindowControlsSide::Leading {
                    px(c.top_leading_inset.max(85.0) + c.safe_left)
                } else {
                    px(16.0 + c.safe_left)
                }
            })
            .pr(move || {
                let c = store.viewport_chrome_memo.get();
                if c.controls_side == oarchat_ui::WindowControlsSide::Trailing {
                    px(154.0 + c.safe_right)
                } else {
                    px(16.0 + c.safe_right)
                }
            })
            .pb(px(10.0))
            .window_drag(!is_touch)
            .items_center()
            .justify_between()
            .child(
                ui_col(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .child(
                        tb(
                            move || {
                                items_c
                                    .get(idx_sig.get())
                                    .map_or_else(String::new, |i| i.caption.clone())
                            },
                            T::SUBHEAD,
                            P::lightbox_ink(),
                        )
                        .truncate(),
                    )
                    .child(
                        ui_row(6.0)
                            .items_center()
                            .child(tide_icon(I::Lock, 11.0, P::green()))
                            .child(
                                tc(
                                    store.t("notebookImageExifNotice"),
                                    T::MICRO,
                                    P::lightbox_ink_soft(),
                                )
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                            ),
                    ),
            )
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(
                        view()
                            .test_id("nb-lb-more")
                            .w(px(if is_touch { 44.0 } else { 36.0 }))
                            .h(px(if is_touch { 44.0 } else { 36.0 }))
                            .rounded(px(R::FULL))
                            .bg(P::lightbox_circle_bg())
                            .border_1()
                            .border_color(P::lightbox_border())
                            .hover(|s| s.bg(P::lightbox_circle_hover()))
                            .items_center()
                            .justify_center()
                            .on_press(move |ev: &PressEvent| {
                                if is_touch {
                                    store.trigger_haptic(nsh_core::Haptic::Selection);
                                }
                                menu_pos.set(Some((
                                    ev.page_position.x.0 - 180.0,
                                    ev.page_position.y.0 + 18.0,
                                )));
                            })
                            .child(tide_icon(I::MoreHoriz, 17.0, P::lightbox_ink())),
                    )
                    .child(
                        ui_pressable("nb-lb-close", close)
                            .w(px(if is_touch { 44.0 } else { 36.0 }))
                            .h(px(if is_touch { 44.0 } else { 36.0 }))
                            .rounded(px(R::FULL))
                            .bg(P::lightbox_circle_bg())
                            .border_1()
                            .border_color(P::lightbox_border())
                            .hover(|s| s.bg(P::lightbox_circle_hover()))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(I::Close, 16.0, P::lightbox_ink())),
                    ),
            )
    };

    let step_kb_prev = step.clone();
    let step_kb_next = step.clone();
    {
        let key_opts = KeyOptions {
            when: nsh_core::keymap::When::Always,
            ..Default::default()
        };
        on_key_with("Escape", key_opts, move |_| {
            if menu_pos.with_untracked(Option::is_some) {
                menu_pos.set(None);
            } else {
                close();
            }
        });
        let pan_step = move |dx: f32, dy: f32| {
            let mut z = zoom_state.get_untracked();
            if z.scale > 1.01 {
                let (vw, vh) = stage_vw_vh();
                z.pan_by(dx, dy, vw, vh);
                zoom_state.set(z);
            }
        };
        on_key_with("ArrowUp", key_opts, move |_| pan_step(0.0, 72.0));
        on_key_with("ArrowDown", key_opts, move |_| pan_step(0.0, -72.0));
        on_key_with("ArrowLeft", key_opts, move |_| {
            if zoom_state.get_untracked().scale > 1.01 {
                pan_step(72.0, 0.0);
            } else {
                step_kb_prev(-1);
            }
        });
        on_key_with("ArrowRight", key_opts, move |_| {
            if zoom_state.get_untracked().scale > 1.01 {
                pan_step(-72.0, 0.0);
            } else {
                step_kb_next(1);
            }
        });
    }

    let stage = {
        let items_c = std::sync::Arc::clone(&items_arc);
        let step_prev = step.clone();
        let step_next = step.clone();
        let wheel_step = step.clone();
        let swipe_step = step;
        let wheel_accum_x: Stored<f32> = stored(0.0);
        let last_wheel_tick_ms: Stored<i64> = stored(0);
        let last_wheel_step_ms: Stored<i64> = stored(0);
        let nav_sz = if is_touch { 44.0 } else { 40.0 };
        let mut stage_wrap = center_v(
            view()
                .test_id("nb-lb-stage")
                .relative()
                .size_full()
                .overflow_hidden()
                .px(px(if is_touch { 12.0 } else { 24.0 })),
        )
        .on_layout(move |b: &Bounds<Points>| {
            let (w, h) = (b.size.width.0, b.size.height.0);
            if w > 1.0 && h > 1.0 {
                let (pw, ph) = stage_bounds.get_untracked();
                if (pw - w).abs() > 0.5 || (ph - h).abs() > 0.5 {
                    stage_bounds.set((w, h));
                }
            }
        })
        .pinch_value(&pinch_anim)
        .on_pinch_start(move |_: &GestureEvent| {
            if menu_pos.with_untracked(Option::is_some) {
                pinch_anim.set(zoom_state.get_untracked().scale);
                return;
            }
            tap_gen.with(|c| *c = c.wrapping_add(1));
            pinching.replace(true);
            pinch_start_scale.replace(zoom_state.get_untracked().scale);
            pan_prev.replace(None);
            desktop_dragging.set(false);
            swipe_state.with(GallerySwipeState::reset);
            mob_drag_x_anim.set(0.0);
            mob_drag_y.set(0.0);
        })
        .on_pinch_end(move |ev: &GestureEvent| {
            let was_pinching = pinching.replace(false);
            if !was_pinching {
                // Restore visual scale in case native pinch moved `pinch_anim` while
                // the context menu was open and suppressed `on_pinch_start`.
                pinch_anim.set(zoom_state.get_untracked().scale);
                return;
            }
            last_pinch_end_ms.replace(chrono::Utc::now().timestamp_millis());
            let start = pinch_start_scale.get();
            let raw_next = if ev.value.is_finite() && ev.value > 0.0 {
                start * ev.value
            } else {
                start
            };
            let (vw, vh) = stage_vw_vh();
            let mut z = zoom_state.get_untracked();
            // Pinch gestures snap back cleanly to [1.0, 5.0] matching native photo lightboxes.
            let clamped_pinch = raw_next.clamp(1.0, z.max_scale);
            z.set_scale(clamped_pinch, vw, vh);
            pinch_anim_synced_to.replace(z.scale);
            zoom_state.set(z);
            let overshot = raw_next < 1.0 - 0.01 || raw_next > z.max_scale + 0.01;
            if overshot && !store.reduce_motion_memo.get_untracked() {
                drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(220.0)));
            } else {
                pinch_anim.set(z.scale);
            }
        })
        .on_wheel(move |ev: &WheelEvent| {
            let delta = ev.delta.points(px(28.0));
            let (dx, dy) = (delta.x.0, delta.y.0);
            if len > 1
                && zoom_state.get_untracked().scale <= 1.02
                && dx.abs() > dy.abs() * 1.35
                && dx.abs() > 0.5
            {
                let now = chrono::Utc::now().timestamp_millis();
                if now.saturating_sub(last_wheel_tick_ms.get()) > 220 {
                    wheel_accum_x.replace(0.0);
                }
                last_wheel_tick_ms.replace(now);
                let acc = wheel_accum_x.with(|a| {
                    *a += dx;
                    *a
                });
                if now.saturating_sub(last_wheel_step_ms.get()) >= 320 && acc.abs() >= 36.0 {
                    wheel_accum_x.replace(0.0);
                    last_wheel_step_ms.replace(now);
                    wheel_step(if acc > 0.0 { 1 } else { -1 });
                }
                return;
            }
            if dy.abs() > 0.1 {
                step_zoom_factor(if dy < 0.0 { 1.12 } else { 0.89 });
            }
        })
        .cursor(move || {
            if desktop_dragging.get() {
                Cursor::Grabbing
            } else if zoom_state.get().scale > 1.01 {
                Cursor::Grab
            } else {
                Cursor::Default
            }
        })
        .child({
            let mut backdrop = view().test_id("nb-lb-stage-backdrop").absolute().inset_0();
            if is_touch {
                backdrop = backdrop.pointer_events(PointerEvents::None);
            } else {
                backdrop = backdrop.on_press(move |ev: &PressEvent| {
                    if pinching.get() || in_post_pinch_guard() {
                        return;
                    }
                    if menu_pos.with_untracked(Option::is_some) {
                        menu_pos.set(None);
                    } else if ev.clicks >= 2 {
                        tap_gen.with(|c| *c = c.wrapping_add(1));
                        let (vw, vh) = stage_vw_vh();
                        let mut z = zoom_state.get_untracked();
                        z.toggle_double_tap_at(ev.position.x.0, ev.position.y.0, vw, vh);
                        pinch_anim_synced_to.replace(z.scale);
                        zoom_state.set(z);
                        if !store.reduce_motion_memo.get_untracked() {
                            drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(240.0)));
                        } else {
                            pinch_anim.set(z.scale);
                        }
                    } else if zoom_state.get_untracked().scale <= 1.01 {
                        close();
                    }
                });
            }
            backdrop
        });
        #[cfg(any(
            target_os = "windows",
            all(target_os = "linux", not(target_env = "ohos"))
        ))]
        {
            stage_wrap = stage_wrap.on_pinch(move |ev: &PinchEvent| {
                let factor = (1.0 + ev.delta.0).clamp(0.5, 2.0);
                step_zoom_factor(factor);
            });
        }
        if is_touch {
            stage_wrap = stage_wrap
                .on_long_press(move |ev: &PressEvent| {
                    if pinching.get() || pan_active.get() || in_post_pan_guard() {
                        return;
                    }
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                    menu_pos.set(Some((ev.page_position.x.0, ev.page_position.y.0)));
                })
                .claim_touches(nsh_core::element::TouchClaim::on_pan(
                    nsh_core::PanActivation::default(),
                ))
                .on_responder_grant(move |_: &nsh_core::element::ResponderEvent| {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    pan_active.replace(true);
                    pan_prev.replace(None);
                    swipe_state.with(GallerySwipeState::reset);
                    mob_drag_x_anim.set(0.0);
                    mob_drag_y.set(0.0);
                })
                .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    pan_active.replace(true);
                    if pinching.get() || ev.gesture.active_touches >= 2 {
                        pinch_consumed_touch.replace(true);
                        pan_prev.replace(None);
                        swipe_state.with(GallerySwipeState::reset);
                        mob_drag_x_anim.set(0.0);
                        mob_drag_y.set(0.0);
                        return;
                    }
                    if pinch_consumed_touch.get() {
                        return;
                    }
                    let z_cur = zoom_state.get_untracked();
                    if z_cur.scale > 1.02 {
                        let cur_delta = (ev.gesture.delta.x.0, ev.gesture.delta.y.0);
                        let (dx, dy) = match pan_prev.with(|prev| *prev) {
                            Some((px_d, py_d)) => (cur_delta.0 - px_d, cur_delta.1 - py_d),
                            None => cur_delta,
                        };
                        pan_prev.replace(Some(cur_delta));
                        if dx.abs() > 0.01 || dy.abs() > 0.01 {
                            let mut z = z_cur;
                            let (vw, vh) = stage_vw_vh();
                            z.pan_by(dx, dy, vw, vh);
                            zoom_state.set(z);
                        }
                    } else {
                        if in_post_pinch_guard() {
                            pinch_consumed_touch.replace(true);
                            swipe_state.with(GallerySwipeState::reset);
                            mob_drag_x_anim.set(0.0);
                            mob_drag_y.set(0.0);
                            return;
                        }
                        let (vw, _) = stage_vw_vh();
                        let (dx, dy) = swipe_state.with(|sw| {
                            sw.update(
                                ev.gesture.delta.x.0,
                                ev.gesture.delta.y.0,
                                idx_sig.get_untracked(),
                                len,
                                vw,
                                true,
                            )
                        });
                        mob_drag_x_anim.set(dx);
                        mob_drag_y.set(dy);
                    }
                })
                .on_responder_release(move |ev: &nsh_core::element::ResponderEvent| {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    pan_active.replace(false);
                    last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
                    pan_prev.replace(None);
                    mob_drag_y.set(0.0);
                    if pinch_consumed_touch.replace(false)
                        || pinching.get()
                        || in_post_pinch_guard()
                    {
                        swipe_state.with(GallerySwipeState::reset);
                        mob_drag_x_anim.set(0.0);
                        return;
                    }
                    if zoom_state.get_untracked().scale <= 1.02 {
                        let (vw, _) = stage_vw_vh();
                        let (release, final_drag_x) = swipe_state.with(|sw| {
                            sw.finish(
                                ev.gesture.vx,
                                ev.gesture.vy,
                                idx_sig.get_untracked(),
                                len,
                                vw,
                                true,
                            )
                        });
                        match release {
                            GallerySwipeRelease::Dismiss => {
                                mob_drag_x_anim.set(0.0);
                                close();
                            }
                            GallerySwipeRelease::Step(delta) => {
                                swipe_step(delta);
                                if !store.reduce_motion_memo.get_untracked() {
                                    let stride = vw + GALLERY_SLIDE_GAP;
                                    let start_x = final_drag_x + (delta as f32) * stride;
                                    let vel = (start_x * ev.gesture.vx < 0.0)
                                        .then(|| ev.gesture.vx.clamp(-2400.0, 2400.0));
                                    mob_drag_x_anim.set(start_x);
                                    drop(mob_drag_x_anim.spring(
                                        0.0,
                                        nsh_core::element::Spring {
                                            velocity: vel,
                                            ..nsh_core::element::Spring::new(260.0)
                                        },
                                    ));
                                } else {
                                    mob_drag_x_anim.set(0.0);
                                }
                            }
                            GallerySwipeRelease::None => {
                                if final_drag_x.abs() > 0.5
                                    && !store.reduce_motion_memo.get_untracked()
                                {
                                    drop(
                                        mob_drag_x_anim
                                            .spring(0.0, nsh_core::element::Spring::new(240.0)),
                                    );
                                } else {
                                    mob_drag_x_anim.set(0.0);
                                }
                            }
                        }
                    } else {
                        swipe_state.with(GallerySwipeState::reset);
                        mob_drag_x_anim.set(0.0);
                    }
                })
                .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    pan_active.replace(false);
                    last_pan_end_ms.replace(chrono::Utc::now().timestamp_millis());
                    pinch_consumed_touch.replace(false);
                    pan_prev.replace(None);
                    swipe_state.with(GallerySwipeState::reset);
                    mob_drag_x_anim.set(0.0);
                    mob_drag_y.set(0.0);
                });
        } else {
            stage_wrap = stage_wrap
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    menu_pos.set(Some((ev.page_position.x.0, ev.page_position.y.0)));
                })
                .claim_touches(
                    nsh_core::element::TouchClaim::on_pan(
                        nsh_core::PanActivation::default()
                            .active_offset_x(px(3.0))
                            .active_offset_y(px(3.0)),
                    )
                    .ask(move |req: &nsh_core::element::ClaimRequest| {
                        if zoom_state.get_untracked().scale > 1.01
                            && !pinching.get()
                            && menu_pos.with_untracked(Option::is_none)
                        {
                            req.claim();
                        }
                    }),
                )
                .on_responder_grant(move |_: &nsh_core::element::ResponderEvent| {
                    desktop_dragging.set(true);
                    pan_prev.replace(None);
                })
                .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                    if pinching.get() {
                        desktop_dragging.set(false);
                        pan_prev.replace(None);
                        return;
                    }
                    let z_cur = zoom_state.get_untracked();
                    if z_cur.scale <= 1.01 {
                        desktop_dragging.set(false);
                        pan_prev.replace(None);
                        return;
                    }
                    let cur_delta = (ev.gesture.delta.x.0, ev.gesture.delta.y.0);
                    let (dx, dy) = match pan_prev.with(|prev| *prev) {
                        Some((px_d, py_d)) => (cur_delta.0 - px_d, cur_delta.1 - py_d),
                        None => cur_delta,
                    };
                    pan_prev.replace(Some(cur_delta));
                    if dx.abs() > 0.01 || dy.abs() > 0.01 {
                        let (vw, vh) = stage_vw_vh();
                        let mut z = z_cur;
                        z.pan_by(dx, dy, vw, vh);
                        zoom_state.set(z);
                    }
                })
                .on_responder_release(move |_: &nsh_core::element::ResponderEvent| {
                    desktop_dragging.set(false);
                    pan_prev.replace(None);
                })
                .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                    desktop_dragging.set(false);
                    pan_prev.replace(None);
                });
        }
        let stage_inner = stage_wrap
            .child(
                center_v(view()).bind_translate_x(&mob_drag_x_anim).child(
                    center_v(view())
                        .translate_x(move || px(zoom_state.get().offset_x))
                        .translate_y(move || px(zoom_state.get().offset_y + mob_drag_y.get()))
                        .child(
                            center_v(view())
                                .bind_scale(&live_pinch_scale)
                                .child(dynamic(move || {
                                    let Some(it) = items_c.get(idx_sig.get()) else {
                                        return view();
                                    };
                                    let full_id = it.blob_id;
                                    let thumb_id = it.thumb_blob_id.unwrap_or(it.blob_id);
                                    let inline = it.local_preview_b64.clone();
                                    let uri_opt = nb
                                        .full_image_uris
                                        .watch(full_id)
                                        .or_else(|| nb.decrypted_image_uris.watch(thumb_id))
                                        .or_else(|| {
                                            notebook_api::safe_notebook_local_preview_uri(
                                                store.live_mode.get_untracked(),
                                                inline.as_deref(),
                                            )
                                            .map(|s| SharedString::from(s.to_string()))
                                        });
                                    let vp_now = store.viewport.get();
                                    let vp_h = store.viewport_height.get();
                                    let base_w = (vp_now.width
                                        - if is_touch { 24.0 } else { 88.0 })
                                    .clamp(220.0, 760.0);
                                    let base_h = (vp_h - 196.0).clamp(180.0, 520.0);
                                    let rot = rot_deg.get();
                                    let quarter_turn = rot.rem_euclid(180) == 90;
                                    let (frame_w, frame_h) = if quarter_turn {
                                        (base_h, base_w)
                                    } else {
                                        (base_w, base_h)
                                    };
                                    match uri_opt {
                                        Some(uri) => view()
                                            .key(format!("nb-lb-img-{full_id}"))
                                            .test_id("nb-lb-img-frame")
                                            .relative()
                                            .w(px(frame_w))
                                            .h(px(frame_h))
                                            .rotate(deg(rot as f32))
                                            .child(
                                                image(ImageSrc::from(uri))
                                                    .size_full()
                                                    .rounded(px(R::MD))
                                                    .object_fit(ResizeMode::Contain),
                                            ),
                                        None => center_v(view().w(px(200.0)).h(px(160.0))).child(
                                            tide_icon(I::Image, 32.0, P::lightbox_ink_muted()),
                                        ),
                                    }
                                })),
                        ),
                ),
            )
            .child(when(
                move || len > 1 && idx_sig.get() > 0,
                move || {
                    let sp = step_prev.clone();
                    ui_pressable("nb-lb-prev", move || {
                        mob_drag_x_anim.set(0.0);
                        sp(-1);
                    })
                    .absolute()
                    .left(px(14.0))
                    .w(px(nav_sz))
                    .h(px(nav_sz))
                    .rounded(px(R::FULL))
                    .bg(P::lightbox_circle_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .hover(|s| s.bg(P::lightbox_circle_hover()))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(I::ChevronLeft, 18.0, P::lightbox_ink()))
                },
            ))
            .child(when(
                move || len > 1 && idx_sig.get() + 1 < len,
                move || {
                    let sn = step_next.clone();
                    ui_pressable("nb-lb-next", move || {
                        mob_drag_x_anim.set(0.0);
                        sn(1);
                    })
                    .absolute()
                    .right(px(14.0))
                    .w(px(nav_sz))
                    .h(px(nav_sz))
                    .rounded(px(R::FULL))
                    .bg(P::lightbox_circle_bg())
                    .border_1()
                    .border_color(P::lightbox_border())
                    .hover(|s| s.bg(P::lightbox_circle_hover()))
                    .items_center()
                    .justify_center()
                    .child(tide_icon(
                        I::ChevronRight,
                        18.0,
                        P::lightbox_ink(),
                    ))
                },
            ));

        view()
            .flex_1()
            .w_full()
            .min_h(px(0.0))
            .on_press(move |ev: &PressEvent| {
                if pinching.get()
                    || in_post_pinch_guard()
                    || pan_active.get()
                    || in_post_pan_guard()
                {
                    return;
                }
                if menu_pos.with_untracked(Option::is_some) {
                    menu_pos.set(None);
                    return;
                }
                if ev.clicks >= 2 {
                    tap_gen.with(|c| *c = c.wrapping_add(1));
                    let (vw, vh) = stage_vw_vh();
                    let mut z = zoom_state.get_untracked();
                    z.toggle_double_tap_at(ev.position.x.0, ev.position.y.0, vw, vh);
                    pinch_anim_synced_to.replace(z.scale);
                    zoom_state.set(z);
                    if !store.reduce_motion_memo.get_untracked() {
                        drop(pinch_anim.spring(z.scale, nsh_core::element::Spring::new(240.0)));
                    } else {
                        pinch_anim.set(z.scale);
                    }
                } else if is_touch {
                    let g = tap_gen.with(|c| {
                        *c = c.wrapping_add(1);
                        *c
                    });
                    let zoomed = zoom_state.get_untracked().scale > 1.05;
                    ov_owner.run(|| {
                        drop(nsh_core::prelude::spawn(async move {
                            nsh_core::prelude::timer(std::time::Duration::from_millis(220)).await;
                            if tap_gen.try_with(|c| *c == g) == Some(true)
                                && menu_pos.with_untracked(Option::is_none)
                                && !pinching.try_with(|p| *p).unwrap_or(false)
                                && !pan_active.try_with(|p| *p).unwrap_or(false)
                            {
                                if zoomed {
                                    reset_zoom();
                                } else {
                                    close();
                                }
                            }
                        }));
                    });
                }
            })
            .child(stage_inner)
    };

    let dock_min_h = if is_touch { 44.0 } else { 32.0 };
    let dock_btn = |id: &'static str, lbl: SharedString, cb: Box<dyn Fn() + 'static>| {
        ui_pressable(id, cb)
            .min_w(px(if is_touch { 44.0 } else { 32.0 }))
            .min_h(px(dock_min_h))
            .px(px(if is_touch { 8.0 } else { 10.0 }))
            .rounded(px(R::SM))
            .hover(|s| s.bg(P::lightbox_dock_hover()))
            .items_center()
            .justify_center()
            .child(
                tm(lbl, T::CAPTION, P::lightbox_ink())
                    .font_family(oarchat_theme::TideFontFamilies::MONO),
            )
    };

    let dock = view()
        .w_full()
        .pb(move || px(store.viewport_chrome_memo.get().safe_bottom.max(16.0)))
        .pt(px(8.0))
        .items_center()
        .justify_center()
        .child(
            ui_row(4.0)
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(R::FULL))
                .bg(P::lightbox_dock_bg())
                .border_1()
                .border_color(P::lightbox_border())
                .items_center()
                .child(dock_btn(
                    "nb-lb-zoom-out",
                    SharedString::from("-"),
                    Box::new(move || step_zoom_delta(-0.25)),
                ))
                .child(
                    ui_pressable("nb-lb-zoom-reset", move || {
                        reset_zoom();
                        rot_deg.set(0);
                    })
                    .min_h(px(dock_min_h))
                    .px(px(if is_touch { 8.0 } else { 10.0 }))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(P::lightbox_dock_hover()))
                    .items_center()
                    .justify_center()
                    .child(
                        tm(
                            move || format!("{}%", (zoom_state.get().scale * 100.0).round() as i32),
                            T::CAPTION,
                            P::lightbox_ink(),
                        )
                        .font_family(oarchat_theme::TideFontFamilies::MONO),
                    ),
                )
                .child(dock_btn(
                    "nb-lb-zoom-in",
                    SharedString::from("+"),
                    Box::new(move || step_zoom_delta(0.25)),
                ))
                .child(
                    ui_pressable("nb-lb-rotate", move || {
                        rot_deg.set((rot_deg.get_untracked() + 90) % 360);
                    })
                    .min_h(px(dock_min_h))
                    .px(px(if is_touch { 8.0 } else { 10.0 }))
                    .rounded(px(R::SM))
                    .hover(|s| s.bg(P::lightbox_dock_hover()))
                    .items_center()
                    .justify_center()
                    .child(
                        tm(
                            move || format!("{}°", rot_deg.get()),
                            T::CAPTION,
                            P::lightbox_ink(),
                        )
                        .font_family(oarchat_theme::TideFontFamilies::MONO),
                    ),
                )
                .child(
                    view().px(px(8.0)).child(
                        tc(
                            move || format!("{} / {}", idx_sig.get() + 1, len),
                            T::MICRO,
                            P::lightbox_ink_soft(),
                        )
                        .font_family(oarchat_theme::TideFontFamilies::MONO),
                    ),
                ),
        );

    let lb_menu_host = {
        let items_c = std::sync::Arc::clone(&items_arc);
        view()
            .absolute()
            .inset_0()
            .pointer_events(PointerEvents::BoxNone)
            .child(dynamic(move || {
                if menu_pos.get().is_none() {
                    return view().pointer_events(PointerEvents::None);
                }
                let Some(cur_item) = items_c.get(idx_sig.get()).cloned() else {
                    return view().pointer_events(PointerEvents::None);
                };
                nb_ctx::render_lightbox_image_menu(store, cur_item, is_touch, menu_pos, close)
            }))
    };

    view()
        .test_id("nb-image-lightbox")
        .absolute()
        .inset_0()
        .bg(P::lightbox_scrim())
        .flex_col()
        .child(title_bar)
        .child(stage)
        .child(dock)
        .child(lb_menu_host)
}
