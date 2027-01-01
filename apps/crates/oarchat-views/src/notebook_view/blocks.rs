use super::*;

pub(super) fn e2ee_title_preview(note: &DecryptedNotebookNote, store: ClientStore) -> String {
    if note.is_locked_hidden() {
        store.tr("notebookLockedBadge")
    } else if note.scope == "channel" {
        store.tr("notebookScopeChannel")
    } else {
        store.tr("notebookScopePrivate")
    }
}

/* =========================================================================
4. SHARED DOCUMENT CANVAS, SINGLE-NOTE LOCK GATE & ENCRYPTED IMAGES
========================================================================= */

pub(super) fn render_trash_banner(store: ClientStore, note_id: Uuid, is_mobile: bool) -> View {
    let vp = store.viewport.get_untracked();
    let is_owner = store.notebook.find_any_note(note_id).is_some_and(|n| {
        store
            .current_user_id
            .get_untracked()
            .is_none_or(|me| me == n.owner_id)
    });
    let mut banner = view()
        .w_full()
        .p(px(12.0))
        .rounded(px(R::MD))
        .bg(P::amber_soft())
        .border_1()
        .border_color(P::amber_border())
        .flex_col()
        .gap(px(8.0))
        .child(tm(
            store.t("notebookTrashBanner"),
            T::CAPTION,
            P::amber_text(),
        ));
    if is_owner {
        banner = banner.child(
            ui_row(8.0)
                .items_center()
                .child(oarchat_button(
                    if is_mobile {
                        "nb-m-trash-restore"
                    } else {
                        "nb-d-trash-restore"
                    },
                    store.tr("notebookActionRestore"),
                    OarChatButtonVariant::Secondary,
                    vp,
                    move || notebook_api::restore_note_from_trash(store, note_id),
                ))
                .child(oarchat_button(
                    if is_mobile {
                        "nb-m-trash-destroy"
                    } else {
                        "nb-d-trash-destroy"
                    },
                    store.tr("notebookActionDestroy"),
                    OarChatButtonVariant::DangerSoft,
                    vp,
                    move || {
                        store
                            .overlay
                            .set(Some(Ov::ConfirmDestroyNotebookNote(note_id)))
                    },
                )),
        );
    }
    banner
}

pub(super) fn render_single_note_lock_gate(
    store: ClientStore,
    note: &DecryptedNotebookNote,
    is_mobile: bool,
) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let nid = note.id;
    // Clear stale single-note password/error whenever the lock gate switches
    // from one locked note to another via any entry point (W4a-F09).
    if nb
        .single_lock_gate_note_id
        .replace(Some(nid))
        .is_some_and(|prev| prev != nid)
    {
        nsh_core::element::after_answer(move || {
            nb.single_lock_pw_input.set(String::new());
            nb.single_lock_error.set(None);
        });
    }
    let trashed = note.is_trashed();
    let title = if note.payload.title.trim().is_empty() {
        store.tr("notebookLockedBadge")
    } else {
        note.payload.title.clone()
    };
    let bio_btn = when(
        move || nb.biometric_available.get() && nb.touch_id_enabled.get(),
        move || {
            dynamic(move || {
                let busy = nb.busy.get();
                let bio_var = if store.overlay.get().is_some() {
                    OarChatButtonVariant::Secondary
                } else {
                    OarChatButtonVariant::Primary
                };
                oarchat_action_button(
                    "nb-single-unlock-bio",
                    Some(I::Fingerprint),
                    store.tr("notebookUnlockBioBtn"),
                    bio_var,
                    vp,
                    !busy,
                    true,
                    false,
                    move || {
                        if !nb.busy.get_untracked() {
                            notebook_api::trigger_biometric_single_note_unlock(store, nid);
                        }
                    },
                )
            })
        },
    );

    let can_biometric_init =
        nb.biometric_available.get_untracked() && nb.touch_id_enabled.get_untracked();
    let pass_row = ui_row(8.0)
        .w_full()
        .items_center()
        .child(view().flex_1().min_w(px(0.0)).child(nb_password_field(
            "nb-single-unlock-pw",
            "nb-single-unlock-pw-eye",
            store,
            nb.single_lock_pw_input,
            store.t("notebookSingleLockPassPlaceholder"),
            vp,
            !can_biometric_init,
            nb.single_lock_error,
            move || {
                if !nb.busy.get_untracked() {
                    notebook_api::verify_and_unlock_single_note(store, nid);
                }
            },
        )))
        .child(dynamic(move || {
            let can_bio = nb.biometric_available.get() && nb.touch_id_enabled.get();
            let busy = nb.busy.get();
            let pw_var = if can_bio || store.overlay.get().is_some() {
                OarChatButtonVariant::Secondary
            } else {
                OarChatButtonVariant::Primary
            };
            oarchat_action_button(
                "nb-single-unlock-pw-btn",
                None,
                store.tr(if busy {
                    "notebookPasswordDeriving"
                } else {
                    "notebookSingleLockUnlockBtn"
                }),
                pw_var,
                vp,
                !busy,
                false,
                false,
                move || {
                    if !nb.busy.get_untracked() {
                        notebook_api::verify_and_unlock_single_note(store, nid);
                    }
                },
            )
        }));

    let err = nb_inline_error_row("nb-single-lock-err", nb.single_lock_error);

    let sc = scroll()
        .size_full()
        .bg(P::surface())
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
        .child(
            view()
                .w_full()
                .min_h(relative(1.0))
                .px(px(20.0))
                .pt(px(24.0))
                .pb(move || {
                    if is_mobile {
                        let kb = keyboard_height().0.max(0.0);
                        let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                        px(if kb > 0.0 { 24.0 + kb } else { 56.0 + sb })
                    } else {
                        px(56.0)
                    }
                })
                .items_center()
                .justify_center()
                .child(
                    ui_col(14.0)
                        .w_full()
                        .max_w(px(380.0))
                        .items_center()
                        .child(when(
                            move || trashed,
                            move || render_trash_banner(store, nid, is_mobile),
                        ))
                        .child(
                            center_v(
                                view()
                                    .w(px(48.0))
                                    .h(px(48.0))
                                    .rounded(px(14.0))
                                    .bg(P::amber_soft())
                                    .border_1()
                                    .border_color(P::amber_border()),
                            )
                            .child(tide_icon(
                                I::Lock,
                                20.0,
                                P::amber_text(),
                            )),
                        )
                        .child(tb(title, T::TITLE_LG, P::ink()).text_center())
                        .child(
                            tc(store.t("notebookSingleLockSub"), T::CAPTION, P::ink2())
                                .text_center()
                                .line_height(px(19.0)),
                        )
                        .child(bio_btn)
                        .child(pass_row)
                        .child(err),
                ),
        );
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::surface())
        .overflow_hidden()
        .child(sc)
}

/// Comfortable desktop editorial canvas cap (allows tables, code blocks, and
/// image galleries to break out wide up to 960pt while prose blocks stay within
/// `T::PROSE_MAX_WIDTH_PX` = `660pt` per `docs/brand/TYPOGRAPHY_STANDARD.md`).
const NOTEBOOK_DESKTOP_CANVAS_MAX_W: f32 = 960.0;
/// Tablet / unfolded foldable canvas cap.
const NOTEBOOK_TABLET_CANVAS_MAX_W: f32 = 860.0;
/// Symmetric desktop editable block gutter (`4pt` row inset + `20pt` handle + `4pt` gap).
const NOTEBOOK_DESKTOP_GUTTER: f32 = 28.0;
/// Outer desktop padding in editable mode (`16 + 28 = 44pt` optical side margin).
const NOTEBOOK_DESKTOP_EDIT_PAD_X: f32 = 16.0;
/// Outer desktop padding in read-only / Markdown source mode (exact `44pt` parity).
const NOTEBOOK_DESKTOP_READ_PAD_X: f32 = NOTEBOOK_DESKTOP_EDIT_PAD_X + NOTEBOOK_DESKTOP_GUTTER;

fn notebook_prose_max_w(desktop_edit_gutter: bool) -> f32 {
    if desktop_edit_gutter {
        T::PROSE_MAX_WIDTH_PX + NOTEBOOK_DESKTOP_GUTTER * 2.0
    } else {
        T::PROSE_MAX_WIDTH_PX
    }
}

fn is_wide_notebook_block(block: &NoteBlock) -> bool {
    match block {
        NoteBlock::Code { .. } | NoteBlock::Images { .. } => true,
        NoteBlock::Paragraph { text, .. } => {
            text.trim_start().starts_with('|') || text.contains("\n|")
        }
        _ => false,
    }
}

fn notebook_mobile_pad_x(width: f32) -> f32 {
    if width <= 360.0 {
        14.0
    } else if width < 600.0 {
        16.0
    } else {
        28.0
    }
}

pub(super) fn render_document_canvas(
    store: ClientStore,
    note: &DecryptedNotebookNote,
    is_mobile: bool,
    editable: bool,
) -> View {
    let nb = store.notebook;
    let nid = note.id;
    let trashed = note.is_trashed();
    if nb
        .tag_editor_note_id
        .get_untracked()
        .is_some_and(|open_id| open_id != nid)
    {
        nsh_core::element::after_answer(move || nb.close_tag_editor());
    }
    let desktop_ctx = !store.viewport.get_untracked().is_touch;
    let title_sig = signal(note.payload.title.clone());
    let hover_gate = desktop_ctx.then(new_scroll_hover_gate);

    let title_el = if editable {
        let composing = signal(false);
        let title_ref = element_ref();
        let title_submit_ref = title_ref;
        let mut t_inp = input()
            .test_id("nb-doc-title-input")
            .submit_behavior(SubmitBehavior::Submit)
            .value(move || title_sig.get())
            .placeholder(store.tr("notebookUntitled"))
            .w_full()
            .text_size(px(if is_mobile { 22.0 } else { 26.0 }))
            .line_height(px(if is_mobile { 28.0 } else { 32.0 }))
            .font_weight(FontWeight::BOLD)
            .text_color(P::ink())
            .bg(P::transparent())
            .on_composition_change(move |c: &Composition| composing.set(c.composing))
            .on_change(move |val: &str| {
                let s = val.to_string();
                title_sig.set(s.clone());
                nb.notes.update(|all| {
                    if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                        n.payload.title = s;
                        n.updated_at = chrono::Utc::now();
                    }
                });
                notebook_api::schedule_note_save(store, nid);
            })
            .on_submit(move |_: &str| {
                if composing.get_untracked() {
                    return;
                }
                title_submit_ref.commit_composition();
                notebook_api::submit_title_enter(store, nid);
            });
        if desktop_ctx {
            t_inp = t_inp
                .on_selection_change(move |sel: &Selection| {
                    nb.record_selection(NB_FOCUS_TITLE, sel.start, sel.end);
                })
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    nb_ctx::open_field_context_menu(
                        store,
                        Some(nid),
                        NotebookTextFieldKind::Title,
                        NB_FOCUS_TITLE,
                        ev.page_position.x.0,
                        ev.page_position.y.0,
                    );
                })
                .on_key_press(move |key: &str| {
                    if composing.get_untracked() {
                        return;
                    }
                    if key == "ArrowDown" {
                        notebook_api::focus_adjacent_block(store, nid, None, 1);
                    }
                });
        }
        attach_input_focus_with_ref(nb, NB_FOCUS_TITLE, false, title_ref, t_inp).into_element()
    } else {
        tb(
            if note.payload.title.trim().is_empty() {
                store.tr("notebookUntitled")
            } else {
                note.payload.title.clone()
            },
            if is_mobile { 22.0 } else { 26.0 },
            P::ink(),
        )
        .line_height(px(if is_mobile { 28.0 } else { 32.0 }))
        .letter_spacing(px(T::TRACKING_DISPLAY_PX))
        .into_element()
    };

    let todo_prog = note.payload.todo_progress();
    let has_tags_or_add = !note.payload.tags.is_empty() || editable;
    let is_ch_scope = note.scope == "channel";
    let e2ee_meta_label = if is_ch_scope {
        store.tr_plural("notebookE2eeChannelBadge", note.member_count.max(1), &[])
    } else {
        store.tr("notebookE2eePrivateBadge")
    };
    let mut meta_and_tags = view()
        .test_id("nb-meta-tags-row")
        .w_full()
        .pb(px(if is_mobile { 4.0 } else { 12.0 }))
        .mb(px(4.0))
        .border_b_1()
        .border_color(P::line())
        .cursor(Cursor::Default)
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(if is_mobile { 6.0 } else { 8.0 }))
        .child(
            tc(
                oarchat_i18n::formatters::format_local_datetime(
                    store.locale.get_untracked(),
                    note.updated_at,
                ),
                if is_mobile { 12.0 } else { T::MICRO },
                P::ink3(),
            )
            .tabular_nums(),
        );
    if !is_mobile && !trashed && !note.is_locked_hidden() {
        let e2ee_tip = e2ee_meta_label.clone();
        meta_and_tags = meta_and_tags.child(
            ui_pressable("nb-ed-e2ee-pill", move || {
                store.overlay.set(Some(Ov::NotebookSecurity));
            })
            .h(px(22.0))
            .px(px(8.0))
            .rounded(px(R::FULL))
            .bg(P::green_soft())
            .border_1()
            .border_color(P::green_border())
            .hover(|s| s.opacity(0.86))
            .active(|s| s.opacity(0.80))
            .tooltip(oarchat_tooltip(e2ee_tip))
            .flex_row()
            .items_center()
            .gap(px(4.5))
            .child(tide_icon(I::Shield, 11.5, P::green()))
            .child(tm(e2ee_meta_label, T::MICRO, P::green_text()).line_height(px(15.0))),
        );
    }
    meta_and_tags = meta_and_tags.child(when(
        move || todo_prog.is_some(),
        move || {
            let (d, t) = todo_prog.unwrap_or((0, 0));
            ui_row(4.0)
                .h(px(22.0))
                .px(px(7.0))
                .rounded(px(R::XS))
                .bg(P::subtle())
                .items_center()
                .child(tide_icon(I::CheckCircle, 11.0, P::ink3()))
                .child(tc(format!("{d}/{t}"), T::MICRO, P::ink2()).tabular_nums())
        },
    ));
    if is_mobile && !trashed {
        let folder_path_opt = note.folder_id.map(|fid| {
            nb.folders
                .with_untracked(|fs| NotebookClientState::folder_path_in(fs, fid))
        });
        let (flbl, fcol, is_filed) = match folder_path_opt {
            Some(ref path) if !path.is_empty() => {
                let joined = path
                    .iter()
                    .map(|f| f.payload.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                let col = nb_ctx::folder_color_adaptive(path.last().unwrap().payload.color);
                (joined, col, true)
            }
            _ => (store.tr("notebookFolderFileHint"), P::ink3(), false),
        };
        meta_and_tags = meta_and_tags.child(
            ui_pressable("nb-doc-folder-chip", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.overlay.set(Some(Ov::NotebookMoveToFolder(nid)));
            })
            .min_h(px(44.0))
            .max_w_full()
            .flex_row()
            .items_center()
            .active(|s| s.opacity(0.84))
            .child(
                ui_row(4.5)
                    .test_id("nb-doc-folder-chip-pill")
                    .h(px(26.0))
                    .max_w(px(210.0))
                    .px(px(9.0))
                    .rounded(px(R::FULL))
                    .bg(if is_filed {
                        P::surface()
                    } else {
                        P::transparent()
                    })
                    .border_1()
                    .border_color(if is_filed {
                        P::line_strong()
                    } else {
                        P::line()
                    })
                    .overflow_hidden()
                    .items_center()
                    .child(tide_icon(I::Folder, 12.0, fcol))
                    .child(
                        tm(flbl, 12.0, if is_filed { P::ink() } else { P::ink3() })
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .line_height(px(16.0))
                            .truncate(),
                    )
                    .child(tide_icon(I::ChevronDown, 11.0, P::ink3())),
            ),
        );
    }
    if has_tags_or_add && !is_mobile {
        meta_and_tags = meta_and_tags.child(view().w(px(1.0)).h(px(12.0)).bg(P::line()));
    }

    for (ti, tag) in note.payload.tags.iter().enumerate() {
        let tag_filter_check = tag.clone();
        let tag_filter_click = tag.clone();
        let tag_rm = tag.clone();
        let display_label = tag.trim_start_matches('#').to_string();
        let is_active_filter = computed(move || {
            nb.tag_filter
                .with(|cur| cur.as_deref() == Some(tag_filter_check.as_str()))
        });
        let chip_hov = signal(false);
        let chip_uid = Uuid::new_v4();

        if is_mobile {
            let mob_tag_hit = ui_pressable(&format!("nb-note-tag-{ti}"), move || {
                if editable {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    nb.open_tag_editor(nid);
                    return;
                }
                let next = if nb.tag_filter.get_untracked().as_deref()
                    == Some(tag_filter_click.as_str())
                {
                    None
                } else {
                    nb.scope_filter.set(NotebookScopeFilter::All);
                    Some(tag_filter_click.clone())
                };
                nb.tag_filter.set(next);
                nb.sync_active_note_to_filtered();
            })
            .min_h(px(44.0))
            .flex_row()
            .items_center()
            .active(|s| s.opacity(0.84))
            .child(
                ui_row(3.5)
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(R::FULL))
                    .bg(move || {
                        if is_active_filter.get() {
                            P::accent_soft()
                        } else {
                            P::subtle()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if is_active_filter.get() {
                            P::accent_border()
                        } else {
                            P::line()
                        }
                    })
                    .items_center()
                    .child(tide_icon(I::Hash, 10.5, move || {
                        if is_active_filter.get() {
                            P::accent()
                        } else {
                            P::ink3()
                        }
                    }))
                    .child(
                        tm(display_label, 12.0, move || {
                            if is_active_filter.get() {
                                P::accent()
                            } else {
                                P::ink2()
                            }
                        })
                        .line_height(px(16.0)),
                    ),
            );
            meta_and_tags = meta_and_tags.child(mob_tag_hit);
            continue;
        }

        let label_press = ui_pressable(&format!("nb-note-tag-{ti}"), move || {
            let next =
                if nb.tag_filter.get_untracked().as_deref() == Some(tag_filter_click.as_str()) {
                    None
                } else {
                    nb.scope_filter.set(NotebookScopeFilter::All);
                    Some(tag_filter_click.clone())
                };
            nb.tag_filter.set(next);
            nb.sync_active_note_to_filtered();
        })
        .min_h(px(24.0))
        .pl(px(8.0))
        .pr(px(if editable { 4.0 } else { 8.0 }))
        .cursor(Cursor::Pointer)
        .flex_row()
        .items_center()
        .gap(px(3.5))
        .child(tide_icon(I::Hash, 10.5, move || {
            if is_active_filter.get() {
                P::accent()
            } else {
                P::ink3()
            }
        }))
        .child(
            tm(display_label, 12.0, move || {
                if is_active_filter.get() {
                    P::accent()
                } else {
                    P::ink2()
                }
            })
            .line_height(px(16.0)),
        );

        let mut chip = view()
            .min_h(px(24.0))
            .rounded(px(R::FULL))
            .bg(move || {
                if is_active_filter.get() {
                    P::accent_soft()
                } else if chip_hov.get() {
                    P::well()
                } else {
                    P::subtle()
                }
            })
            .border_1()
            .border_color(move || {
                if is_active_filter.get() {
                    P::accent_border()
                } else if chip_hov.get() {
                    P::line_strong()
                } else {
                    P::line()
                }
            })
            .flex_row()
            .items_center()
            .child(label_press);

        if let Some(gate) = hover_gate {
            chip = chip
                .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(chip_uid, chip_hov))
                .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(chip_uid, chip_hov));
        }
        if editable && !is_mobile {
            let rm_hov = signal(false);
            let rm_uid = Uuid::new_v4();
            let mut rm_btn = ui_pressable(&format!("nb-note-tag-rm-{ti}"), move || {
                notebook_api::remove_tag_from_note(store, nid, &tag_rm);
            })
            .w(px(18.0))
            .h(px(18.0))
            .mr(px(3.0))
            .rounded(px(R::FULL))
            .cursor(Cursor::Pointer)
            .tooltip(oarchat_tooltip(store.tr("notebookTagRemoveTip")))
            .bg(move || {
                if rm_hov.get() {
                    P::line()
                } else {
                    P::transparent()
                }
            })
            .items_center()
            .justify_center()
            .child(tide_icon(I::Close, 10.0, move || {
                if rm_hov.get() { P::ink() } else { P::ink3() }
            }));
            if let Some(gate) = hover_gate {
                rm_btn = rm_btn
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(rm_uid, rm_hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(rm_uid, rm_hov));
            }
            chip = chip.child(rm_btn);
        }
        meta_and_tags = meta_and_tags.child(chip);
    }
    if editable {
        let tag_hov = signal(false);
        let tag_uid = Uuid::new_v4();
        let tag_anchor = element_ref();
        let is_open = computed(move || nb.tag_editor_note_id.get() == Some(nid));

        if is_mobile {
            let add_hit = ui_pressable("nb-tag-add-btn", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                if nb.tag_editor_note_id.get_untracked() == Some(nid) {
                    notebook_api::commit_tag_draft_and_close(store, nid);
                } else {
                    nb.open_tag_editor(nid);
                }
            })
            .element_ref(&tag_anchor)
            .min_h(px(44.0))
            .flex_row()
            .items_center()
            .active(|s| s.opacity(0.84))
            .child(
                ui_row(4.0)
                    .h(px(26.0))
                    .px(px(9.0))
                    .rounded(px(R::FULL))
                    .bg(move || {
                        if is_open.get() {
                            P::accent_soft()
                        } else {
                            P::transparent()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if is_open.get() {
                            P::accent_border()
                        } else {
                            P::line()
                        }
                    })
                    .items_center()
                    .child(tide_icon(I::Plus, 11.5, move || {
                        if is_open.get() {
                            P::accent()
                        } else {
                            P::ink3()
                        }
                    }))
                    .child(
                        tm(store.tr("notebookTagPlaceholder"), 12.0, move || {
                            if is_open.get() {
                                P::accent()
                            } else {
                                P::ink3()
                            }
                        })
                        .line_height(px(17.0)),
                    ),
            );
            meta_and_tags = meta_and_tags.child(add_hit);
        } else {
            let mut add_btn = ui_pressable("nb-tag-add-btn", move || {
                if nb.tag_editor_note_id.get_untracked() == Some(nid) {
                    notebook_api::commit_tag_draft_and_close(store, nid);
                } else {
                    nb.open_tag_editor(nid);
                }
            })
            .element_ref(&tag_anchor)
            .min_h(px(24.0))
            .px(px(8.5))
            .rounded(px(R::FULL))
            .cursor(Cursor::Pointer)
            .bg(move || {
                if is_open.get() {
                    P::accent_soft()
                } else if tag_hov.get() {
                    P::subtle()
                } else {
                    P::transparent()
                }
            })
            .border_1()
            .border_color(move || {
                if is_open.get() {
                    P::accent_border()
                } else if tag_hov.get() {
                    P::line_strong()
                } else {
                    P::line()
                }
            })
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tide_icon(I::Plus, 11.0, move || {
                if is_open.get() {
                    P::accent()
                } else {
                    P::ink3()
                }
            }))
            .child(
                tm(store.tr("notebookTagPlaceholder"), 12.0, move || {
                    if is_open.get() {
                        P::accent()
                    } else if tag_hov.get() {
                        P::ink2()
                    } else {
                        P::ink3()
                    }
                })
                .line_height(px(16.0)),
            );
            if let Some(gate) = hover_gate {
                add_btn = add_btn
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(tag_uid, tag_hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(tag_uid, tag_hov));
            }

            let picker_overlay = when(
                move || {
                    let flags = store.viewport_flags_memo.get();
                    !(flags.is_touch || flags.is_compact_shell)
                        && nb.tag_editor_note_id.get() == Some(nid)
                },
                move || nb_ctx::render_desktop_tag_picker_popover(store, &tag_anchor, nid),
            );

            meta_and_tags = meta_and_tags.child(add_btn).child(picker_overlay);
        }
    }

    let total_blocks = note.payload.blocks.len();
    let mobile_read_dock_clearance = is_mobile && !editable && !trashed && !note.is_locked_hidden();
    let desktop_edit_gutter = !is_mobile && editable;
    let doc_header = {
        let mut hdr = ui_col(6.0)
            .w_full()
            .min_w(px(0.0))
            .child(when(
                move || trashed,
                move || render_trash_banner(store, nid, is_mobile),
            ))
            .child(title_el)
            .child(meta_and_tags);
        if !is_mobile {
            hdr = hdr.max_w(px(notebook_prose_max_w(desktop_edit_gutter)));
        }
        if desktop_edit_gutter {
            // Align H1 title, metadata strip, and hairline divider flush with editable block
            // text columns (offset past the 28pt left drag-handle gutter + symmetric right gutter).
            hdr = hdr
                .pl(px(NOTEBOOK_DESKTOP_GUTTER + 1.0))
                .pr(px(NOTEBOOK_DESKTOP_GUTTER));
        }
        hdr
    };
    let mut doc = ui_col(6.0)
        .key(format!("nb-doc-{nid}"))
        .test_id("nb-doc-canvas")
        .w_full()
        .min_w(px(0.0))
        .max_w(move || {
            px(if is_mobile {
                NOTEBOOK_TABLET_CANVAS_MAX_W
            } else {
                NOTEBOOK_DESKTOP_CANVAS_MAX_W
            })
        })
        .px(move || {
            px(if is_mobile {
                notebook_mobile_pad_x(store.viewport.get().width)
            } else if desktop_edit_gutter {
                NOTEBOOK_DESKTOP_EDIT_PAD_X
            } else {
                NOTEBOOK_DESKTOP_READ_PAD_X
            })
        })
        .pt(px(if is_mobile { 16.0 } else { 24.0 }))
        .pb(px(if mobile_read_dock_clearance {
            116.0
        } else {
            24.0
        }))
        .child(doc_header);

    for (b_idx, block) in note.payload.blocks.iter().enumerate() {
        let show_empty_hint = total_blocks <= 1 || b_idx + 1 == total_blocks;
        let mut rendered = render_note_block(
            store,
            nid,
            b_idx,
            block,
            is_mobile,
            editable,
            show_empty_hint,
            hover_gate,
        );
        if !is_mobile && !is_wide_notebook_block(block) {
            rendered = rendered.max_w(px(notebook_prose_max_w(desktop_edit_gutter)));
        }
        doc = doc.child(rendered.key(block.id().to_string()));
    }
    if editable {
        let mut tail = view()
            .test_id("nb-doc-tail-area")
            .w_full()
            .min_h(px(if is_mobile { 180.0 } else { 260.0 }))
            .flex_1()
            .cursor(Cursor::Text)
            .on_press(move |_: &()| {
                notebook_api::focus_or_append_trailing_paragraph(store, nid);
            });
        if desktop_ctx {
            tail = tail.on_context_menu(move |ev: &ContextMenuEvent| {
                nb.open_context_menu(
                    NotebookContextTarget::Canvas { note_id: nid },
                    ev.page_position.x.0,
                    ev.page_position.y.0,
                    false,
                );
            });
        }
        let tail = nb_ctx::attach_tail_drop_target(tail, store, nid, total_blocks);
        doc = doc.child(tail);
    }

    let mut outer_wrap = view()
        .test_id("nb-doc-outer-wrap")
        .w_full()
        .min_w(px(0.0))
        .items_center();
    if editable && desktop_ctx {
        outer_wrap = outer_wrap.on_context_menu(move |ev: &ContextMenuEvent| {
            nb.open_context_menu(
                NotebookContextTarget::Canvas { note_id: nid },
                ev.page_position.x.0,
                ev.page_position.y.0,
                false,
            );
        });
    }
    let mut sc = scroll()
        .test_id("nb-doc-scroll")
        .size_full()
        .bg(P::surface())
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT));
    if is_mobile {
        sc = sc.keyboard_dismiss_mode(KeyboardDismissMode::OnDrag);
        if mobile_read_dock_clearance {
            sc = sc.scrollbar_inset(move || {
                oarchat_ui::bottom_scrollbar_inset(
                    56.0 + store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 12.0,
                )
            });
        }
    }
    if let Some(gate) = hover_gate {
        sc = sc.on_scroll(move |ev: &ScrollEvent| {
            gate.on_scroll_offset(ev.offset.y.0);
        });
    }
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::surface())
        .overflow_hidden()
        .child(sc.child(outer_wrap.child(doc)))
}

pub(super) fn render_markdown_source_canvas(
    store: ClientStore,
    note: &DecryptedNotebookNote,
    is_mobile: bool,
) -> View {
    let nb = store.notebook;
    let nid = note.id;
    let hover_gate = (!store.viewport.get_untracked().is_touch).then(new_scroll_hover_gate);
    // Merge incrementally for same-note re-renders so temporarily cut `e2ee://`
    // images & chat quotes survive unrelated `struct_rev` sync bumps (#023).
    nb.cache_note_markdown_assets_for(nid, &note.payload);
    let mut all_images: Vec<NoteImageItem> = Vec::new();
    for b in &note.payload.blocks {
        if let NoteBlock::Images { items, .. } = b {
            all_images.extend(items.iter().cloned());
        }
    }

    let ed_hov = signal(false);
    let ed_uid = Uuid::new_v4();
    let mut ed_inp = input()
        .test_id("nb-md-source-input")
        .multiline(true)
        .auto_correct(false)
        .scrollbar(ScrollbarSetting::Hidden)
        .submit_behavior(SubmitBehavior::Newline)
        .value(move || nb.md_source_draft.get())
        .placeholder(store.tr("notebookParagraphPlaceholder"))
        .w_full()
        .min_h(px(if is_mobile { 360.0 } else { 480.0 }))
        .p(px(16.0))
        .rounded(px(R::MD))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(move || {
            if ed_hov.get() {
                P::line_strong()
            } else {
                P::line()
            }
        })
        .font_family(oarchat_theme::TideFontFamilies::MONO)
        .text_size(px(if is_mobile { 14.0 } else { 13.0 }))
        .line_height(px(22.0))
        .text_color(P::ink())
        .on_change(move |val: &str| {
            notebook_api::schedule_markdown_source_update(store, nid, val.to_string());
        });
    if let Some(gate) = hover_gate {
        ed_inp = ed_inp
            .on_selection_change(move |sel: &Selection| {
                nb.record_selection(NB_FOCUS_MD_SOURCE, sel.start, sel.end);
            })
            .on_context_menu(move |ev: &ContextMenuEvent| {
                nb_ctx::open_field_context_menu(
                    store,
                    Some(nid),
                    NotebookTextFieldKind::MarkdownSource,
                    NB_FOCUS_MD_SOURCE,
                    ev.page_position.x.0,
                    ev.page_position.y.0,
                );
            })
            .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(ed_uid, ed_hov))
            .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(ed_uid, ed_hov));
    }
    let editor = attach_input_focus(nb, NB_FOCUS_MD_SOURCE, false, ed_inp);

    let img_strip = if all_images.is_empty() {
        view()
    } else {
        let gallery_all = all_images.clone();
        let row = all_images
            .into_iter()
            .enumerate()
            .fold(ui_row(8.0), |r, (idx, item)| {
                notebook_api::ensure_notebook_image_decrypted(store, &item);
                let g = gallery_all.clone();
                let watch_id = item.thumb_blob_id.unwrap_or(item.blob_id);
                let inline = item.local_preview_b64.clone();
                let cap = item.caption.clone();
                let chip_hov = signal(false);
                let chip_uid = Uuid::new_v4();
                let mut chip = ui_pressable(&format!("nb-md-img-chip-{}", item.id), move || {
                    notebook_api::open_notebook_image_lightbox(store, &g, idx);
                })
                .px(px(8.0))
                .py(px(6.0))
                .rounded(px(R::SM))
                .bg(move || {
                    if chip_hov.get() {
                        P::subtle()
                    } else {
                        P::sheet_bg()
                    }
                })
                .border_1()
                .border_color(move || {
                    if chip_hov.get() {
                        P::line_strong()
                    } else {
                        P::line()
                    }
                })
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(dynamic(move || {
                    let uri = nb.decrypted_image_uris.watch(watch_id).or_else(|| {
                        notebook_api::safe_notebook_local_preview_uri(
                            store.live_mode.get_untracked(),
                            inline.as_deref(),
                        )
                        .map(|s| SharedString::from(s.to_string()))
                    });
                    match uri {
                        Some(u) => image(ImageSrc::from(u))
                            .w(px(24.0))
                            .h(px(24.0))
                            .rounded(px(4.0))
                            .object_fit(ResizeMode::Cover)
                            .into_element(),
                        None => tide_icon(I::Image, 14.0, P::ink3()).into_element(),
                    }
                }))
                .child(tc(cap, T::MICRO, P::ink2()).max_w(px(140.0)).truncate());
                if let Some(gate) = hover_gate {
                    chip = chip
                        .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(chip_uid, chip_hov))
                        .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(chip_uid, chip_hov));
                }
                r.child(chip)
            });
        view().w_full().child(
            scroll()
                .w_full()
                .horizontal()
                .bounces(false)
                .oarchat_horizontal_scroll()
                .scrollbar(ScrollbarSetting::Hidden)
                .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                .child(row),
        )
    };

    let doc = ui_col(12.0)
        .w_full()
        .min_w(px(0.0))
        .max_w(px(if is_mobile {
            NOTEBOOK_TABLET_CANVAS_MAX_W
        } else {
            NOTEBOOK_DESKTOP_CANVAS_MAX_W
        }))
        .px(move || {
            px(if is_mobile {
                notebook_mobile_pad_x(store.viewport.get().width)
            } else {
                NOTEBOOK_DESKTOP_READ_PAD_X
            })
        })
        .py(px(if is_mobile { 16.0 } else { 24.0 }))
        .child(editor)
        .child(img_strip);

    let mut sc = scroll()
        .size_full()
        .bg(P::surface())
        .bounces(false)
        .oarchat_vertical_scroll(true)
        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT));
    if is_mobile {
        sc = sc.keyboard_dismiss_mode(KeyboardDismissMode::OnDrag);
    }
    if let Some(gate) = hover_gate {
        sc = sc.on_scroll(move |ev: &ScrollEvent| {
            gate.on_scroll_offset(ev.offset.y.0);
        });
    }
    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::surface())
        .overflow_hidden()
        .child(sc.child(view().w_full().min_w(px(0.0)).items_center().child(doc)))
}

pub(super) fn block_action_controls(
    store: ClientStore,
    note_id: Uuid,
    block_id: String,
    editable: bool,
    is_mobile: bool,
    hovered: Signal<bool>,
) -> View {
    if !editable {
        return view();
    }
    let nb = store.notebook;
    if is_mobile {
        let bid_active = block_id.clone();
        let bid_more = block_id.clone();
        let bid_id = block_id;
        return view().flex_shrink_0().child(when(
            move || {
                nb.active_block_id
                    .with(|cur| cur.as_deref() == Some(&bid_active))
            },
            move || {
                let m = bid_more.clone();
                ui_pressable(&format!("nb-blk-more-{bid_id}"), move || {
                    nb_ctx::open_block_context_menu(store, note_id, &m, 0.0, 0.0, true);
                })
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::SM))
                .bg(P::subtle())
                .border_1()
                .border_color(P::line())
                .active(|s| s.opacity(0.82))
                .items_center()
                .justify_center()
                .child(tide_icon(I::MoreHoriz, 16.0, P::ink2()))
            },
        ));
    }
    let bid_add = block_id.clone();
    let bid_add_id = block_id.clone();
    let bid_del = block_id.clone();
    let bid_del_id = block_id.clone();
    let bid_ctx_op = block_id.clone();
    let bid_ctx_pe = block_id;
    let add_hov = signal(false);
    let add_btn = ui_pressable(&format!("nb-blk-add-{bid_add_id}"), move || {
        notebook_api::insert_paragraph_after_block(store, note_id, &bid_add);
    })
    .w(px(22.0))
    .h(px(22.0))
    .rounded(px(R::XS))
    .bg(move || {
        if hovered.get() && add_hov.get() {
            P::subtle()
        } else {
            P::transparent()
        }
    })
    .on_mouse_enter(move |_: &MouseEvent| add_hov.set(true))
    .on_mouse_leave(move |_: &MouseEvent| add_hov.set(false))
    .tooltip(oarchat_tooltip(store.tr("notebookInsertParagraph")))
    .items_center()
    .justify_center()
    .child(tide_icon(I::Plus, 11.5, P::ink3()));

    let del_hov = signal(false);
    let del_btn = ui_pressable(&format!("nb-blk-del-{bid_del_id}"), move || {
        let is_empty_text = nb.find_any_note(note_id).is_some_and(|n| {
            n.payload
                .blocks
                .iter()
                .find(|b| b.id() == bid_del)
                .and_then(notebook_api::block_plain_text)
                .is_some_and(|s| s.trim().is_empty())
        });
        if is_empty_text {
            notebook_api::remove_block_from_note(store, note_id, &bid_del);
        } else {
            store.overlay.set(Some(Ov::ConfirmDeleteNotebookBlock {
                note_id,
                block_id: bid_del.clone(),
            }));
        }
    })
    .w(px(22.0))
    .h(px(22.0))
    .rounded(px(R::XS))
    .bg(move || {
        if hovered.get() && del_hov.get() {
            P::red_soft()
        } else {
            P::transparent()
        }
    })
    .on_mouse_enter(move |_: &MouseEvent| del_hov.set(true))
    .on_mouse_leave(move |_: &MouseEvent| del_hov.set(false))
    .items_center()
    .justify_center()
    .child(tide_icon(I::Close, 11.0, P::ink3()));

    ui_row(2.0)
        .flex_shrink_0()
        .items_center()
        .opacity(move || {
            if !nb_ctx::is_any_block_dragging(nb)
                && (hovered.get() || nb_ctx::is_block_ctx_target(nb, &bid_ctx_op))
            {
                1.0_f32
            } else {
                0.0_f32
            }
        })
        .pointer_events(move || {
            if !nb_ctx::is_any_block_dragging(nb)
                && (hovered.get() || nb_ctx::is_block_ctx_target(nb, &bid_ctx_pe))
            {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(add_btn)
        .child(del_btn)
}

/// Floats desktop block hover actions (`+` / `×`) at the top-right corner of the
/// hovered block row so they never steal horizontal width from prose or cause line
/// wrapping shifts. On mobile, returns the inline active-block `⋯` trigger as-is.
fn desktop_floating_block_controls(
    store: ClientStore,
    note_id: Uuid,
    block_id: String,
    editable: bool,
    is_mobile: bool,
    hovered: Signal<bool>,
) -> View {
    if !editable {
        return view();
    }
    if is_mobile {
        return block_action_controls(store, note_id, block_id, editable, true, hovered);
    }
    let nb = store.notebook;
    let bid_op = block_id.clone();
    let bid_pe = block_id.clone();
    let inner = block_action_controls(store, note_id, block_id, true, false, hovered);
    view()
        .absolute()
        .top(px(2.0))
        .right(px(4.0))
        .p(px(1.5))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .opacity(move || {
            if !nb_ctx::is_any_block_dragging(nb)
                && (hovered.get() || nb_ctx::is_block_ctx_target(nb, &bid_op))
            {
                1.0_f32
            } else {
                0.0_f32
            }
        })
        .pointer_events(move || {
            if !nb_ctx::is_any_block_dragging(nb)
                && (hovered.get() || nb_ctx::is_block_ctx_target(nb, &bid_pe))
            {
                PointerEvents::Auto
            } else {
                PointerEvents::None
            }
        })
        .child(inner)
}

pub(super) fn attach_input_focus_with_ref(
    nb: crate::notebook_state::NotebookClientState,
    focus_key: &str,
    is_block: bool,
    iref: ElementRef,
    inp: Input,
) -> Input {
    let bid_focus = is_block.then(|| focus_key.to_string());
    let bid_req = focus_key.to_string();
    let want_auto_focus = nb.take_pending_focus_block(focus_key);
    let mount_seq = nb
        .focus_block_req
        .with_untracked(|req| req.as_ref().map_or(0, |(_, s)| *s));
    let last_seen = std::rc::Rc::new(std::cell::Cell::new(mount_seq));
    let r_watch = iref;
    let last_seen_c = std::rc::Rc::clone(&last_seen);
    effect(move || {
        let hit = nb.focus_block_req.with(|req| {
            req.as_ref().is_some_and(|(id, seq)| {
                if *seq != last_seen_c.get() && id == &bid_req {
                    last_seen_c.set(*seq);
                    true
                } else {
                    false
                }
            })
        });
        if hit {
            r_watch.focus();
        }
    });
    if want_auto_focus {
        let r_post = iref;
        nsh_core::element::after_answer(move || r_post.focus());
    }
    let mut out = inp
        .cursor(Cursor::Text)
        .element_ref(&iref)
        .on_focus(move |_: &()| nb.active_block_id.set(bid_focus.clone()));
    if want_auto_focus {
        out = out.auto_focus(true);
    }
    out
}

pub(super) fn attach_input_focus(
    nb: crate::notebook_state::NotebookClientState,
    focus_key: &str,
    is_block: bool,
    inp: Input,
) -> Input {
    attach_input_focus_with_ref(nb, focus_key, is_block, element_ref(), inp)
}

pub(super) fn attach_block_focus_with_ref(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    is_mobile: bool,
    iref: ElementRef,
    inp: Input,
) -> Input {
    let nb = store.notebook;
    let bid_sel = block_id.to_string();
    let bid_ctx = block_id.to_string();
    let mut out = attach_input_focus_with_ref(nb, block_id, true, iref, inp).on_selection_change(
        move |sel: &Selection| {
            nb.record_selection(&bid_sel, sel.start, sel.end);
            if is_mobile {
                if sel.end > sel.start {
                    nb.mobile_selection.set(Some(NotebookMobileSelectionState {
                        note_id,
                        block_id: bid_sel.clone(),
                        start: sel.start,
                        end: sel.end,
                    }));
                } else {
                    nb.mobile_selection.update(|cur| {
                        if cur.as_ref().is_some_and(|c| c.block_id == bid_sel) {
                            *cur = None;
                        }
                    });
                }
            }
        },
    );
    if !store.viewport.get_untracked().is_touch {
        out = out.on_context_menu(move |ev: &ContextMenuEvent| {
            nb_ctx::open_block_context_menu(
                store,
                note_id,
                &bid_ctx,
                ev.page_position.x.0,
                ev.page_position.y.0,
                false,
            );
        });
    }
    out
}

pub(super) fn attach_block_focus(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    is_mobile: bool,
    inp: Input,
) -> Input {
    attach_block_focus_with_ref(store, note_id, block_id, is_mobile, element_ref(), inp)
}

/// Converts an `nsh_base::EditorPosition` (0-indexed line, UTF-16 code-unit column)
/// into a flat UTF-16 code-unit offset from the beginning of `text`, matching
/// `NotebookClientState::record_selection` and `editor_ops::resolve_field_selection`.
pub(crate) fn editor_position_to_utf16_offset(text: &str, pos: nsh_base::EditorPosition) -> u32 {
    let mut offset: u32 = 0;
    let mut line_idx: u32 = 0;
    let mut rest = text;
    loop {
        let (line_with_nl, next_rest) = match rest.find('\n') {
            Some(nl) => (&rest[..=nl], Some(&rest[nl + 1..])),
            None => (rest, None),
        };
        if line_idx == pos.line {
            let line_body = line_with_nl
                .strip_suffix('\n')
                .unwrap_or(line_with_nl)
                .strip_suffix('\r')
                .unwrap_or_else(|| line_with_nl.strip_suffix('\n').unwrap_or(line_with_nl));
            let line_u16: u32 = line_body.encode_utf16().count() as u32;
            return offset.saturating_add(pos.column.min(line_u16));
        }
        offset = offset.saturating_add(line_with_nl.encode_utf16().count() as u32);
        match next_rest {
            Some(tail) => {
                rest = tail;
                line_idx = line_idx.saturating_add(1);
            }
            None => return offset,
        }
    }
}

/// Safely wraps a read-only `NoteBlock::Code` block in a CommonMark code fence
/// longer than any backtick run inside `code`, and strips backticks/newlines
/// from `lang` so user content can never escape the code fence (#068).
pub(crate) fn format_readonly_code_fence(lang: &str, code: &str) -> String {
    let clean_lang: String = lang
        .chars()
        .filter(|c| !matches!(c, '`' | '\n' | '\r'))
        .collect::<String>()
        .trim()
        .to_ascii_lowercase();
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for b in code.bytes() {
        if b == b'`' {
            cur_run += 1;
            if cur_run > max_run {
                max_run = cur_run;
            }
        } else {
            cur_run = 0;
        }
    }
    let fence = "`".repeat(max_run.max(2) + 1);
    format!("{fence}{clean_lang}\n{code}\n{fence}")
}

pub(super) fn attach_block_row_context(
    mut row: View,
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    _is_mobile: bool,
) -> View {
    let bid = block_id.to_string();
    if store.viewport.get_untracked().is_touch {
        row = row.on_long_press(move |ev: &PressEvent| {
            nb_ctx::open_block_context_menu(
                store,
                note_id,
                &bid,
                ev.page_position.x.0,
                ev.page_position.y.0,
                true,
            );
        });
    } else {
        row = row.on_context_menu(move |ev: &ContextMenuEvent| {
            nb_ctx::open_block_context_menu(
                store,
                note_id,
                &bid,
                ev.page_position.x.0,
                ev.page_position.y.0,
                false,
            );
        });
    }
    row
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_note_block(
    store: ClientStore,
    note_id: Uuid,
    b_idx: usize,
    block: &NoteBlock,
    is_mobile: bool,
    editable: bool,
    show_empty_hint: bool,
    hover_gate: Option<StreamHoverGate>,
) -> View {
    let row = render_note_block_inner(
        store,
        note_id,
        b_idx,
        block,
        is_mobile,
        editable,
        show_empty_hint,
        hover_gate,
    );
    nb_ctx::attach_block_drop_target(row, store, note_id, block.id().to_string(), b_idx, editable)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_note_block_inner(
    store: ClientStore,
    note_id: Uuid,
    b_idx: usize,
    block: &NoteBlock,
    is_mobile: bool,
    editable: bool,
    show_empty_hint: bool,
    hover_gate: Option<StreamHoverGate>,
) -> View {
    let nb = store.notebook;
    let hov = signal(false);
    let row_uid = Uuid::new_v4();
    match block {
        NoteBlock::Heading {
            id,
            level,
            text: txt,
        } => {
            let ctrls = desktop_floating_block_controls(
                store,
                note_id,
                id.clone(),
                editable,
                is_mobile,
                hov,
            );
            let (h_sz, h_pt, h_pb) = match *level {
                1 => (21.0, 24.0, 6.0),
                2 => (T::TITLE_LG, 24.0, 6.0),
                3 => (T::TITLE, 18.0, 4.0),
                _ => (T::CHAT_BODY_DESKTOP, 22.0, 5.0),
            };
            let h_lh = (h_sz * 1.30).round();
            if editable {
                let bid = id.clone();
                let bid_sub = id.clone();
                let bid_key = id.clone();
                let sig = signal(txt.clone());
                let composing = signal(false);
                let bid_chg = bid.clone();
                let h_ref = element_ref();
                let h_inp = attach_block_focus_with_ref(
                    store,
                    note_id,
                    id,
                    is_mobile,
                    h_ref,
                    input()
                        .test_id(&format!("nb-h-{bid}"))
                        .submit_behavior(SubmitBehavior::Submit)
                        .value(move || sig.get())
                        .placeholder(store.tr("notebookInsertHeading"))
                        .w_full()
                        .text_size(px(h_sz))
                        .line_height(px(h_lh))
                        .font_weight(FontWeight::BOLD)
                        .text_color(P::ink())
                        .bg(P::transparent())
                        .on_composition_change(move |c: &Composition| composing.set(c.composing))
                        .on_change(move |val: &str| {
                            let s = val.to_string();
                            sig.set(s.clone());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                    && let Some(NoteBlock::Heading { text, .. }) =
                                        n.payload.blocks.iter_mut().find(|b| b.id() == bid_chg)
                                {
                                    *text = s;
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            notebook_api::schedule_note_save(store, note_id);
                        })
                        .on_submit(move |val: &str| {
                            if composing.get_untracked() {
                                return;
                            }
                            h_ref.commit_composition();
                            notebook_api::submit_heading_enter(store, note_id, &bid_sub, val);
                        })
                        .on_key_press(move |key: &str| {
                            if composing.get_untracked() {
                                return;
                            }
                            if key == "Backspace" && sig.with_untracked(String::is_empty) {
                                notebook_api::handle_empty_block_backspace(
                                    store, note_id, &bid_key,
                                );
                            } else if !is_mobile && key == "ArrowUp" {
                                notebook_api::focus_adjacent_block(
                                    store,
                                    note_id,
                                    Some(&bid_key),
                                    -1,
                                );
                            } else if !is_mobile && key == "ArrowDown" {
                                notebook_api::focus_adjacent_block(
                                    store,
                                    note_id,
                                    Some(&bid_key),
                                    1,
                                );
                            }
                        }),
                );
                let bid_bg = bid.clone();
                let bid_bd = bid.clone();
                let mut row = ui_row(4.0)
                    .test_id(&format!("nb-row-{bid}"))
                    .relative()
                    .w_full()
                    .min_w(px(0.0))
                    .pt(px(h_pt))
                    .pb(px(h_pb))
                    .pl(px(if is_mobile { 0.0 } else { 4.0 }))
                    .pr(px(if is_mobile {
                        0.0
                    } else {
                        NOTEBOOK_DESKTOP_GUTTER
                    }))
                    .rounded(px(R::SM))
                    .border_1()
                    .border_color(move || {
                        if nb_ctx::is_block_ctx_target(nb, &bid_bd) {
                            P::accent_border()
                        } else {
                            P::transparent()
                        }
                    })
                    .items_center();
                if !is_mobile {
                    row = row.child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    ));
                }
                row = row
                    .child(view().flex_1().min_w(px(0.0)).child(h_inp))
                    .child(ctrls);
                if let Some(gate) = hover_gate {
                    row = row
                        .cursor(Cursor::Text)
                        .bg(move || {
                            if nb_ctx::is_block_ctx_target(nb, &bid_bg) {
                                P::accent_soft()
                            } else if hov.get() && !nb_ctx::is_any_block_dragging(nb) {
                                row_hover_wash()
                            } else {
                                P::transparent()
                            }
                        })
                        .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                        .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
                }
                attach_block_row_context(row, store, note_id, &bid, is_mobile)
            } else {
                let h_ref = element_ref();
                let bid_req = id.clone();
                let want_reveal = nb.take_pending_focus_block(id);
                let mount_seq = nb
                    .focus_block_req
                    .with_untracked(|req| req.as_ref().map_or(0, |(_, s)| *s));
                let last_seen = std::rc::Rc::new(std::cell::Cell::new(mount_seq));
                let r_watch = h_ref;
                let last_seen_c = std::rc::Rc::clone(&last_seen);
                effect(move || {
                    let hit = nb.focus_block_req.with(|req| {
                        req.as_ref().is_some_and(|(req_id, seq)| {
                            if *seq != last_seen_c.get() && req_id == &bid_req {
                                last_seen_c.set(*seq);
                                true
                            } else {
                                false
                            }
                        })
                    });
                    if hit {
                        let mut opts = nsh_core::RevealOptions::default();
                        opts.vertical = nsh_core::ScrollAlignment::Start;
                        opts.horizontal = nsh_core::ScrollAlignment::Nearest;
                        opts.animated = !store.viewport.get_untracked().reduce_motion;
                        r_watch.reveal(opts);
                    }
                });
                if want_reveal {
                    let r_post = h_ref;
                    nsh_core::element::after_answer(move || {
                        let mut opts = nsh_core::RevealOptions::default();
                        opts.vertical = nsh_core::ScrollAlignment::Start;
                        opts.horizontal = nsh_core::ScrollAlignment::Nearest;
                        opts.animated = !store.viewport.get_untracked().reduce_motion;
                        r_post.reveal(opts);
                    });
                }
                attach_block_row_context(
                    view()
                        .test_id(&format!("nb-h-ro-{id}"))
                        .element_ref(&h_ref)
                        .w_full()
                        .pt(px((h_pt - 10.0).max(4.0)))
                        .child(crate::message_stream::render_notebook_markdown_view(
                            store,
                            note_id,
                            id,
                            &format!("{} {txt}", "#".repeat((*level).clamp(1, 6) as usize)),
                            h_sz,
                            h_lh,
                            false,
                            true,
                            hover_gate,
                        )),
                    store,
                    note_id,
                    id,
                    is_mobile,
                )
            }
        }
        NoteBlock::Paragraph { id, text: txt } => {
            let ctrls = desktop_floating_block_controls(
                store,
                note_id,
                id.clone(),
                editable,
                is_mobile,
                hov,
            );
            let body_sz = if is_mobile {
                T::BODY_MOBILE
            } else {
                T::BODY_DESKTOP
            };
            let body_lh = if is_mobile {
                T::NOTEBOOK_LINE_HEIGHT_MOBILE_PX
            } else {
                T::NOTEBOOK_LINE_HEIGHT_DESKTOP_PX
            };
            if editable {
                let bid = id.clone();
                let bid_live = id.clone();
                let bid_key = id.clone();
                let bid_preview = id.clone();
                let sig = signal(txt.clone());
                let composing = signal(false);
                let mut raw_inp = input()
                    .test_id(&format!("nb-p-{bid}"))
                    .multiline(true)
                    .scrollbar(ScrollbarSetting::Hidden)
                    .submit_behavior(SubmitBehavior::Newline)
                    .value(move || sig.get())
                    .w_full()
                    .min_h(px(body_lh + 4.0))
                    .text_size(px(body_sz))
                    .line_height(px(body_lh))
                    .text_color(P::ink())
                    .bg(P::transparent())
                    .on_composition_change(move |c: &Composition| composing.set(c.composing))
                    .on_change(move |val: &str| {
                        let is_composing = composing.get_untracked();
                        if !is_composing {
                            if val == "/" {
                                nb.active_block_id.set(Some(bid_live.clone()));
                                nb.slash_popover_open.set(true);
                            } else if nb.slash_popover_open.get_untracked() {
                                nb.slash_popover_open.set(false);
                            }
                            if let Some(transform) = detect_live_markdown_block_trigger(val) {
                                notebook_api::apply_live_markdown_transform(
                                    store, note_id, &bid_live, transform,
                                );
                                return;
                            }
                        }
                        let s = val.to_string();
                        sig.set(s.clone());
                        nb.notes.update(|all| {
                            if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                && let Some(NoteBlock::Paragraph { text, .. }) =
                                    n.payload.blocks.iter_mut().find(|b| b.id() == bid_live)
                            {
                                *text = s;
                                n.updated_at = chrono::Utc::now();
                            }
                        });
                        notebook_api::schedule_note_save(store, note_id);
                    })
                    .on_key_press(move |key: &str| {
                        if composing.get_untracked() {
                            return;
                        }
                        if key == "Escape" && nb.slash_popover_open.get_untracked() {
                            nb.slash_popover_open.set(false);
                        } else if key == "Backspace" && sig.with_untracked(String::is_empty) {
                            notebook_api::handle_empty_block_backspace(store, note_id, &bid_key);
                        }
                    });
                if show_empty_hint {
                    raw_inp = raw_inp.placeholder(store.tr("notebookParagraphPlaceholder"));
                }
                let p_inp = attach_block_focus(store, note_id, id, is_mobile, raw_inp);
                let live_md_preview = when(
                    move || sig.with(|s| contains_rich_markdown(s)),
                    move || {
                        view()
                            .test_id(&format!("nb-p-live-md-{bid_preview}"))
                            .w_full()
                            .mt(px(4.0))
                            .px(px(10.0))
                            .py(px(6.0))
                            .rounded(px(R::SM))
                            .bg(P::subtle())
                            .border_l_1()
                            .border_color(P::accent_border())
                            .child({
                                let scope_key = format!("live-{bid_preview}");
                                dynamic(move || {
                                    let md_now = sig.get();
                                    crate::message_stream::render_notebook_markdown_view(
                                        store,
                                        note_id,
                                        &scope_key,
                                        &md_now,
                                        (body_sz - 0.5).max(12.5),
                                        20.5,
                                        false,
                                        false,
                                        hover_gate,
                                    )
                                })
                            })
                    },
                );
                let bid_bg = bid.clone();
                let bid_bd = bid.clone();
                let mut row = ui_row(4.0)
                    .test_id(&format!("nb-row-{bid}"))
                    .relative()
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(if is_mobile { 0.0 } else { 4.0 }))
                    .pr(px(if is_mobile {
                        0.0
                    } else {
                        NOTEBOOK_DESKTOP_GUTTER
                    }))
                    .py(px(2.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .border_color(move || {
                        if nb_ctx::is_block_ctx_target(nb, &bid_bd) {
                            P::accent_border()
                        } else {
                            P::transparent()
                        }
                    })
                    .items_start();
                if !is_mobile {
                    row = row.child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    ));
                }
                row = row
                    .child(
                        ui_col(2.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .child(p_inp)
                            .child(live_md_preview),
                    )
                    .child(ctrls);
                if let Some(gate) = hover_gate {
                    row = row
                        .cursor(Cursor::Text)
                        .bg(move || {
                            if nb_ctx::is_block_ctx_target(nb, &bid_bg) {
                                P::accent_soft()
                            } else if hov.get() && !nb_ctx::is_any_block_dragging(nb) {
                                row_hover_wash()
                            } else {
                                P::transparent()
                            }
                        })
                        .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                        .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
                }
                attach_block_row_context(row, store, note_id, &bid, is_mobile)
            } else {
                attach_block_row_context(
                    view()
                        .w_full()
                        .child(crate::message_stream::render_notebook_markdown_view(
                            store, note_id, id, txt, body_sz, body_lh, false, !is_mobile,
                            hover_gate,
                        )),
                    store,
                    note_id,
                    id,
                    is_mobile,
                )
            }
        }
        NoteBlock::Todo {
            id,
            done,
            text: txt,
        } => {
            let bid_toggle = id.clone();
            let bid_edit = id.clone();
            let bid_row = id.clone();
            let is_done = *done;
            let box_hov = signal(false);
            let mut checkbox = ui_pressable(&format!("nb-todo-box-{bid_toggle}"), move || {
                notebook_api::toggle_todo_instant(store, note_id, &bid_toggle);
            })
            .w(px(if is_mobile { 44.0 } else { 24.0 }))
            .h(px(if is_mobile { 44.0 } else { 24.0 }))
            .rounded(px(R::XS))
            .bg(move || {
                if !is_mobile && hov.get() && box_hov.get() {
                    row_hover_wash()
                } else {
                    P::transparent()
                }
            })
            .items_center()
            .justify_center()
            .child(
                center_v(
                    view()
                        .w(px(18.0))
                        .h(px(18.0))
                        .rounded(px(5.0))
                        .bg(if is_done {
                            P::brand_surface()
                        } else {
                            P::surface()
                        })
                        .border_1()
                        .border_color(if is_done {
                            P::brand_surface()
                        } else {
                            P::line_strong()
                        }),
                )
                .child(when(
                    move || is_done,
                    move || tide_icon(I::Check, 11.5, P::on_brand()),
                )),
            );
            if let Some(gate) = hover_gate {
                checkbox = checkbox
                    .on_mouse_enter(move |_: &MouseEvent| {
                        if !gate.is_scrolling() {
                            box_hov.set(true);
                        }
                    })
                    .on_mouse_leave(move |_: &MouseEvent| box_hov.set(false));
            }

            let label_el = if editable {
                let sig = signal(txt.clone());
                let composing = signal(false);
                let todo_ref = element_ref();
                let bid_sub = bid_edit.clone();
                let bid_key = bid_edit.clone();
                let bid_chg = bid_edit.clone();
                let todo_inp = attach_block_focus_with_ref(
                    store,
                    note_id,
                    id,
                    is_mobile,
                    todo_ref,
                    input()
                        .test_id(&format!("nb-todo-txt-{bid_edit}"))
                        .submit_behavior(SubmitBehavior::Submit)
                        .value(move || sig.get())
                        .placeholder(store.tr("notebookTodoPlaceholder"))
                        .w_full()
                        .text_size(px(if is_mobile {
                            T::BODY_MOBILE
                        } else {
                            T::BODY_DESKTOP
                        }))
                        .text_color(if is_done { P::ink3() } else { P::ink() })
                        .bg(P::transparent())
                        .on_composition_change(move |c: &Composition| composing.set(c.composing))
                        .on_change(move |val: &str| {
                            let s = val.to_string();
                            sig.set(s.clone());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                    && let Some(NoteBlock::Todo { text, .. }) =
                                        n.payload.blocks.iter_mut().find(|b| b.id() == bid_chg)
                                {
                                    *text = s;
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            notebook_api::schedule_note_save(store, note_id);
                        })
                        .on_submit(move |val: &str| {
                            if composing.get_untracked() {
                                return;
                            }
                            todo_ref.commit_composition();
                            notebook_api::submit_todo_enter(store, note_id, &bid_sub, val);
                        })
                        .on_key_press(move |key: &str| {
                            if composing.get_untracked() {
                                return;
                            }
                            if key == "Backspace" && sig.with_untracked(String::is_empty) {
                                notebook_api::handle_empty_block_backspace(
                                    store, note_id, &bid_key,
                                );
                            } else if !is_mobile && key == "ArrowUp" {
                                notebook_api::focus_adjacent_block(
                                    store,
                                    note_id,
                                    Some(&bid_key),
                                    -1,
                                );
                            } else if !is_mobile && key == "ArrowDown" {
                                notebook_api::focus_adjacent_block(
                                    store,
                                    note_id,
                                    Some(&bid_key),
                                    1,
                                );
                            }
                        }),
                );
                view().flex_1().min_w(px(0.0)).child(todo_inp)
            } else {
                view().flex_1().min_w(px(0.0)).child(
                    crate::message_stream::render_notebook_markdown_view(
                        store,
                        note_id,
                        id,
                        txt,
                        if is_mobile {
                            T::BODY_MOBILE
                        } else {
                            T::BODY_DESKTOP
                        },
                        22.0,
                        is_done,
                        !is_mobile,
                        hover_gate,
                    ),
                )
            };

            let ctrls = desktop_floating_block_controls(
                store,
                note_id,
                id.clone(),
                editable,
                is_mobile,
                hov,
            );
            let bid_bg = bid_row.clone();
            let bid_bd = bid_row.clone();
            let mut row = ui_row(4.0)
                .test_id(&format!("nb-row-{bid_row}"))
                .relative()
                .w_full()
                .min_w(px(0.0))
                .min_h(px(if is_mobile { 44.0 } else { 30.0 }))
                .pl(px(if is_mobile { 0.0 } else { 4.0 }))
                .pr(px(if is_mobile {
                    0.0
                } else if editable {
                    NOTEBOOK_DESKTOP_GUTTER
                } else {
                    0.0
                }))
                .py(px(2.0))
                .rounded(px(R::SM))
                .border_1()
                .border_color(move || {
                    if nb_ctx::is_block_ctx_target(nb, &bid_bd) {
                        P::accent_border()
                    } else {
                        P::transparent()
                    }
                })
                .items_center();
            if !is_mobile && editable {
                row = row.child(nb_ctx::block_handle_button(
                    store, note_id, block, editable, hov,
                ));
            }
            row = row
                .child(checkbox)
                .child(view().flex_1().min_w(px(0.0)).pl(px(4.0)).child(label_el))
                .child(ctrls);
            if editable && let Some(gate) = hover_gate {
                row = row
                    .bg(move || {
                        if nb_ctx::is_block_ctx_target(nb, &bid_bg) {
                            P::accent_soft()
                        } else if hov.get() && !nb_ctx::is_any_block_dragging(nb) {
                            row_hover_wash()
                        } else {
                            P::transparent()
                        }
                    })
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
            }
            attach_block_row_context(row, store, note_id, &bid_row, is_mobile)
        }
        NoteBlock::Callout {
            id,
            tone,
            title,
            text: txt,
        } => {
            let sec = tone == "security";
            let (bg, border, ic, fg) = if sec {
                (P::green_soft(), P::green_border(), I::Shield, P::green())
            } else {
                (P::accent_soft(), P::accent_border(), I::Info, P::accent())
            };
            let ctrls = block_action_controls(store, note_id, id.clone(), editable, is_mobile, hov);
            let has_title = !title.trim().is_empty();
            let content = if editable {
                let bid = id.clone();
                let bid_foc_t = id.clone();
                let bid_sub_t = id.clone();
                let bid_bs = id.clone();
                let title_sig = signal(title.clone());
                let body_sig = signal(txt.clone());
                let title_comp = signal(false);
                let body_comp = signal(false);
                let mut col = ui_col(3.0).flex_1().min_w(px(0.0));
                if has_title {
                    let bid_ct = bid.clone();
                    let bid_ct_chg = bid.clone();
                    let ct_ref = element_ref();
                    let mut ct_inp = input()
                        .test_id(&format!("nb-callout-title-{bid}"))
                        .element_ref(&ct_ref)
                        .cursor(Cursor::Text)
                        .submit_behavior(SubmitBehavior::Submit)
                        .value(move || title_sig.get())
                        .placeholder(store.tr("notebookCalloutTitlePlaceholder"))
                        .w_full()
                        .text_size(px(T::SUBHEAD))
                        .font_weight(FontWeight::BOLD)
                        .text_color(P::ink())
                        .bg(P::transparent())
                        .on_focus(move |_: &()| nb.active_block_id.set(Some(bid_foc_t.clone())))
                        .on_composition_change(move |c: &Composition| title_comp.set(c.composing))
                        .on_change(move |val: &str| {
                            let s = val.to_string();
                            title_sig.set(s.clone());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                    && let Some(NoteBlock::Callout { title, .. }) =
                                        n.payload.blocks.iter_mut().find(|b| b.id() == bid_ct_chg)
                                {
                                    *title = s;
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            notebook_api::schedule_note_save(store, note_id);
                        })
                        .on_submit(move |_: &str| {
                            if !title_comp.get_untracked() {
                                ct_ref.commit_composition();
                                nb.request_focus_block(bid_sub_t.clone());
                            }
                        });
                    if !store.viewport.get_untracked().is_touch {
                        ct_inp = ct_inp.on_context_menu(move |ev: &ContextMenuEvent| {
                            nb_ctx::open_block_context_menu(
                                store,
                                note_id,
                                &bid_ct,
                                ev.page_position.x.0,
                                ev.page_position.y.0,
                                false,
                            );
                        });
                    }
                    col = col.child(ct_inp);
                }
                let bid_cb_chg = bid.clone();
                col.child(attach_block_focus(
                    store,
                    note_id,
                    id,
                    is_mobile,
                    input()
                        .test_id(&format!("nb-callout-txt-{bid}"))
                        .multiline(true)
                        .scrollbar(ScrollbarSetting::Hidden)
                        .submit_behavior(SubmitBehavior::Newline)
                        .value(move || body_sig.get())
                        .placeholder(store.tr("notebookCalloutBodyPlaceholder"))
                        .w_full()
                        .text_size(px(if has_title {
                            T::CAPTION
                        } else if is_mobile {
                            T::BODY_MOBILE
                        } else {
                            T::SUBHEAD
                        }))
                        .line_height(px(if has_title { 20.0 } else { 22.0 }))
                        .text_color(if has_title { P::ink2() } else { P::ink() })
                        .bg(P::transparent())
                        .on_composition_change(move |c: &Composition| body_comp.set(c.composing))
                        .on_change(move |val: &str| {
                            let s = val.to_string();
                            body_sig.set(s.clone());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                    && let Some(NoteBlock::Callout { text, .. }) =
                                        n.payload.blocks.iter_mut().find(|b| b.id() == bid_cb_chg)
                                {
                                    *text = s;
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            notebook_api::schedule_note_save(store, note_id);
                        })
                        .on_key_press(move |key: &str| {
                            if !body_comp.get_untracked()
                                && key == "Backspace"
                                && body_sig.with_untracked(String::is_empty)
                                && title_sig.with_untracked(|t| t.trim().is_empty())
                            {
                                notebook_api::handle_empty_block_backspace(store, note_id, &bid_bs);
                            }
                        }),
                ))
            } else {
                let mut col = ui_col(3.0).flex_1().min_w(px(0.0));
                if has_title {
                    col = col.child(tb(title.clone(), T::SUBHEAD, P::ink()));
                }
                col.child(crate::message_stream::render_notebook_markdown_view(
                    store,
                    note_id,
                    id,
                    txt,
                    if has_title { T::CAPTION } else { T::SUBHEAD },
                    20.0,
                    has_title,
                    !is_mobile,
                    hover_gate,
                ))
            };
            let bid_c = id.clone();
            let card = ui_row(10.0)
                .flex_1()
                .min_w(px(0.0))
                .my(px(2.0))
                .px(px(14.0))
                .py(px(11.0))
                .rounded(px(R::MD))
                .bg(bg)
                .border_1()
                .border_color(move || {
                    if nb_ctx::is_block_ctx_target(nb, &bid_c) {
                        P::accent()
                    } else {
                        border
                    }
                })
                .items_start()
                .child(view().pt(px(2.0)).child(tide_icon(ic, 16.0, fg)))
                .child(content)
                .child(ctrls);
            let mut row = if !is_mobile && editable {
                ui_row(4.0)
                    .test_id(&format!("nb-row-{id}"))
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(4.0))
                    .pr(px(NOTEBOOK_DESKTOP_GUTTER))
                    .items_start()
                    .child(view().pt(px(10.0)).child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    )))
                    .child(card)
            } else {
                card.test_id(&format!("nb-row-{id}"))
            };
            if editable && let Some(gate) = hover_gate {
                row = row
                    .cursor(Cursor::Text)
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
            }
            attach_block_row_context(row, store, note_id, id, is_mobile)
        }
        NoteBlock::Code { id, lang, code } => {
            if !editable {
                let fenced = format_readonly_code_fence(lang, code);
                return attach_block_row_context(
                    view().w_full().my(px(2.0)).child(
                        crate::message_stream::render_notebook_markdown_view(
                            store,
                            note_id,
                            id,
                            &fenced,
                            T::CAPTION,
                            19.5,
                            false,
                            !is_mobile,
                            hover_gate,
                        ),
                    ),
                    store,
                    note_id,
                    id,
                    is_mobile,
                );
            }
            let ctrls = block_action_controls(store, note_id, id.clone(), editable, is_mobile, hov);
            let bid = id.clone();
            let bid_foc_l = id.clone();
            let bid_sub_l = id.clone();
            let lang_sig = signal(lang.clone());
            let code_sig = signal(code.clone());
            let lang_comp = signal(false);
            let lang_el = {
                let bid_cl = bid.clone();
                let bid_cl_chg = bid.clone();
                let lang_ref = element_ref();
                let mut l_inp = input()
                    .test_id(&format!("nb-code-lang-{bid}"))
                    .element_ref(&lang_ref)
                    .auto_correct(false)
                    .cursor(Cursor::Text)
                    .submit_behavior(SubmitBehavior::Submit)
                    .value(move || lang_sig.get())
                    .placeholder(store.tr("notebookCodeLangPlaceholder"))
                    .w(px(108.0))
                    .text_size(px(T::MICRO))
                    .text_color(P::ink3())
                    .bg(P::transparent())
                    .on_focus(move |_: &()| nb.active_block_id.set(Some(bid_foc_l.clone())))
                    .on_composition_change(move |c: &Composition| lang_comp.set(c.composing))
                    .on_change(move |val: &str| {
                        let s = val.to_string();
                        lang_sig.set(s.clone());
                        nb.notes.update(|all| {
                            if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                && let Some(NoteBlock::Code { lang, .. }) =
                                    n.payload.blocks.iter_mut().find(|b| b.id() == bid_cl_chg)
                            {
                                *lang = s;
                                n.updated_at = chrono::Utc::now();
                            }
                        });
                        notebook_api::schedule_note_save(store, note_id);
                    })
                    .on_submit(move |_: &str| {
                        if !lang_comp.get_untracked() {
                            lang_ref.commit_composition();
                            nb.request_focus_block(bid_sub_l.clone());
                        }
                    });
                if !store.viewport.get_untracked().is_touch {
                    l_inp = l_inp.on_context_menu(move |ev: &ContextMenuEvent| {
                        nb_ctx::open_block_context_menu(
                            store,
                            note_id,
                            &bid_cl,
                            ev.page_position.x.0,
                            ev.page_position.y.0,
                            false,
                        );
                    });
                }
                l_inp.into_element()
            };
            let bid_code_chg = bid.clone();
            let bid_code_foc = bid.clone();
            let bid_code_req = bid.clone();
            let bid_code_ctx = bid.clone();
            let bid_code_sel = bid.clone();
            let bid_code_sync = bid.clone();
            let bid_code_bs = bid.clone();
            let ed_ref = component_ref::<nsh_base::Editor>();
            let code_focused = signal(false);
            let want_auto_focus = nb.take_pending_focus_block(&bid);
            let mount_seq = nb
                .focus_block_req
                .with_untracked(|req| req.as_ref().map_or(0, |(_, s)| *s));
            let last_seen = std::rc::Rc::new(std::cell::Cell::new(mount_seq));
            let last_seen_c = std::rc::Rc::clone(&last_seen);
            effect(move || {
                let hit = nb.focus_block_req.with(|req| {
                    req.as_ref().is_some_and(|(id, seq)| {
                        if *seq != last_seen_c.get() && id == &bid_code_req {
                            last_seen_c.set(*seq);
                            true
                        } else {
                            false
                        }
                    })
                });
                if hit && let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                    api.focus();
                    api.run(nsh_base::EditorCommand::MoveDocumentEnd);
                }
            });
            // Keep controlled `Editor` synchronized when `nb.notes` is updated externally
            // (e.g. remote sync or undo/redo) without bumping `struct_rev`.
            effect(move || {
                let external = nb.notes.with(|all| {
                    all.iter().find(|n| n.id == note_id).and_then(|n| {
                        n.payload.blocks.iter().find_map(|b| match b {
                            NoteBlock::Code { id, code, .. } if id == &bid_code_sync => {
                                code_sig.with_untracked(|cur| (cur != code).then(|| code.clone()))
                            }
                            _ => None,
                        })
                    })
                });
                if let Some(next_code) = external {
                    code_sig.set(next_code);
                }
            });
            // Restore empty-block Backspace -> convert to Paragraph while focused and empty.
            effect(move || {
                if !code_focused.get() || !code_sig.with(String::is_empty) {
                    return;
                }
                let bid_bs = bid_code_bs.clone();
                on_key_with(
                    "backspace",
                    KeyOptions {
                        when: nsh_core::keymap::When::Always,
                        over_focused: nsh_core::keymap::OverFocused::Always,
                        ..Default::default()
                    },
                    move |_: &str| {
                        let empty_now = code_sig.with_untracked(String::is_empty)
                            && ed_ref
                                .api::<nsh_base::EditorApi>()
                                .is_none_or(|api| api.value().is_empty());
                        if empty_now {
                            notebook_api::handle_empty_block_backspace(store, note_id, &bid_bs);
                        }
                    },
                );
            });
            if want_auto_focus {
                nsh_core::element::after_answer(move || {
                    if let Some(api) = ed_ref.api::<nsh_base::EditorApi>() {
                        api.focus();
                        api.run(nsh_base::EditorCommand::MoveDocumentEnd);
                    }
                });
            }
            let ps = |r: nsh_core::element::StyleRefinement| {
                Some(nsh_base::text_view::PartStyle::from(
                    nsh_core::element::Style::from(r),
                ))
            };
            let sr = nsh_core::element::StyleRefinement::default;
            let mut ed_styles = nsh_base::EditorStyles::default();
            ed_styles.gutter = ps(sr().bg(P::code_surface()).pr(px(6.0)));
            ed_styles.line_number = ps(sr().text_color(P::ink4()));
            ed_styles.active_line_number = ps(sr().text_color(P::ink2()));
            ed_styles.fold_marker = ps(sr().text_color(P::ink4()));
            ed_styles.content = ps(sr().bg(P::code_surface()));
            ed_styles.active_line = ps(sr().bg(P::subtle()));
            ed_styles.selection = ps(sr().bg(P::accent_soft()));
            ed_styles.caret = ps(sr().bg(P::accent()));
            ed_styles.placeholder = ps(sr().text_color(P::ink4()));
            ed_styles.indent_guide = ps(sr().bg(P::line()));

            let mut code_ed = nsh_base::editor()
                .test_id(&format!("nb-code-txt-{bid}"))
                .component_ref(&ed_ref)
                .value(move || Some(SharedString::from(code_sig.get())))
                .language(move || {
                    let l = lang_sig.get();
                    let t = l.trim();
                    (!t.is_empty()).then(|| SharedString::from(t.to_string()))
                })
                .placeholder(Some(SharedString::from(
                    store.tr("notebookCodeBodyPlaceholder"),
                )))
                .auto_focus(want_auto_focus)
                .line_numbers(!is_mobile)
                .soft_wrap(is_mobile)
                .folding(!is_mobile)
                .auto_close(true)
                .auto_indent(true)
                .active_line(true)
                .indent_guides(true)
                .scroll_beyond_last_line(nsh_base::EditorScrollBeyond::None)
                .font_family(Some(SharedString::from(
                    oarchat_theme::TideFontFamilies::MONO,
                )))
                .font_size(px(T::CAPTION))
                .line_height(px(20.0))
                .min_rows(Some(3))
                .max_rows(Some(22))
                .styles(ed_styles)
                .w_full()
                .on_focus(move |_: &()| {
                    code_focused.set(true);
                    nb.active_block_id.set(Some(bid_code_foc.clone()));
                })
                .on_blur(move |_: &()| {
                    code_focused.set(false);
                })
                .on_selection_change(move |sels: &Vec<nsh_base::EditorSelection>| {
                    let Some(primary) = sels.last() else {
                        return;
                    };
                    let text = ed_ref
                        .api::<nsh_base::EditorApi>()
                        .map(|api| api.value())
                        .unwrap_or_else(|| code_sig.get_untracked());
                    let a = editor_position_to_utf16_offset(&text, primary.anchor);
                    let h = editor_position_to_utf16_offset(&text, primary.head);
                    let (start, end) = if a <= h { (a, h) } else { (h, a) };
                    nb.record_selection(&bid_code_sel, start, end);
                    if is_mobile {
                        if end > start {
                            nb.mobile_selection.set(Some(NotebookMobileSelectionState {
                                note_id,
                                block_id: bid_code_sel.clone(),
                                start,
                                end,
                            }));
                        } else {
                            nb.mobile_selection.update(|cur| {
                                if cur.as_ref().is_some_and(|c| c.block_id == bid_code_sel) {
                                    *cur = None;
                                }
                            });
                        }
                    }
                })
                .on_change(move |val: &SharedString| {
                    let s = val.to_string();
                    code_sig.set(s.clone());
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                            && let Some(NoteBlock::Code { code, .. }) =
                                n.payload.blocks.iter_mut().find(|b| b.id() == bid_code_chg)
                        {
                            *code = s;
                            n.updated_at = chrono::Utc::now();
                        }
                    });
                    notebook_api::schedule_note_save(store, note_id);
                });
            if !store.viewport.get_untracked().is_touch {
                code_ed = code_ed.on_context_menu(move |ev: &nsh_base::EditorContextMenuEvent| {
                    nb_ctx::open_block_context_menu(
                        store,
                        note_id,
                        &bid_code_ctx,
                        ev.x.0,
                        ev.y.0,
                        false,
                    );
                });
            }
            let body_el = code_ed.into_element();
            let copy_hov = signal(false);
            let mut copy_btn = ui_pressable(&format!("nb-copy-code-{b_idx}"), move || {
                copy_notebook_text(store, code_sig.get_untracked(), "toastCopiedClipboard");
            })
            .min_h(px(if is_mobile { 44.0 } else { 22.0 }))
            .px(px(if is_mobile { 12.0 } else { 8.0 }))
            .py(px(3.0))
            .rounded(px(R::XS))
            .items_center()
            .justify_center()
            .bg(move || {
                if !is_mobile && hov.get() && copy_hov.get() {
                    P::subtle()
                } else {
                    P::surface()
                }
            })
            .border_1()
            .border_color(move || {
                if !is_mobile && hov.get() && copy_hov.get() {
                    P::line_strong()
                } else {
                    P::line()
                }
            })
            .child(tm(store.t("copyText"), T::MICRO, P::ink2()));
            if let Some(gate) = hover_gate {
                copy_btn = copy_btn
                    .on_mouse_enter(move |_: &MouseEvent| {
                        if !gate.is_scrolling() {
                            copy_hov.set(true);
                        }
                    })
                    .on_mouse_leave(move |_: &MouseEvent| copy_hov.set(false));
            }
            let bid_code_bd = bid.clone();
            let card = ui_col(0.0)
                .flex_1()
                .min_w(px(0.0))
                .my(px(2.0))
                .rounded(px(R::MD))
                .bg(P::code_surface())
                .border_1()
                .border_color(move || {
                    if nb_ctx::is_block_ctx_target(nb, &bid_code_bd) {
                        P::accent_border()
                    } else if !is_mobile && hov.get() {
                        P::line_strong()
                    } else {
                        P::line()
                    }
                })
                .overflow_hidden()
                .child(
                    ui_row(8.0)
                        .w_full()
                        .min_h(px(if is_mobile { 48.0 } else { 32.0 }))
                        .px(px(12.0))
                        .py(px(if is_mobile { 2.0 } else { 0.0 }))
                        .bg(P::sheet_bg())
                        .border_b_1()
                        .border_color(P::line())
                        .items_center()
                        .justify_between()
                        .child(ui_row(4.0).items_center().child(lang_el))
                        .child(
                            ui_row(6.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(copy_btn)
                                .child(ctrls),
                        ),
                )
                .child(
                    view()
                        .w_full()
                        .min_w(px(0.0))
                        .px(px(12.0))
                        .py(px(10.0))
                        .cursor(Cursor::Text)
                        .child(body_el),
                );
            let mut row = if !is_mobile && editable {
                ui_row(4.0)
                    .test_id(&format!("nb-row-{bid}"))
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(4.0))
                    .pr(px(NOTEBOOK_DESKTOP_GUTTER))
                    .items_start()
                    .child(view().pt(px(6.0)).child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    )))
                    .child(card)
            } else {
                card.test_id(&format!("nb-row-{bid}"))
            };
            if let Some(gate) = hover_gate {
                row = row
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
            }
            attach_block_row_context(row, store, note_id, &bid, is_mobile)
        }
        NoteBlock::Quote {
            id,
            author,
            channel_name,
            channel_id,
            message_id,
            time_label,
            text: txt,
        } => {
            let jump_ch = *channel_id;
            let jump_msg = *message_id;
            let quote_body = if editable {
                let bid = id.clone();
                let bid_bs = id.clone();
                let bid_q_chg = id.clone();
                let sig = signal(txt.clone());
                let composing = signal(false);
                attach_block_focus(
                    store,
                    note_id,
                    id,
                    is_mobile,
                    input()
                        .test_id(&format!("nb-quote-txt-{bid}"))
                        .multiline(true)
                        .scrollbar(ScrollbarSetting::Hidden)
                        .submit_behavior(SubmitBehavior::Newline)
                        .value(move || sig.get())
                        .placeholder(store.tr("notebookQuotePlaceholder"))
                        .w_full()
                        .text_size(px(if is_mobile {
                            T::BODY_MOBILE
                        } else {
                            T::SUBHEAD
                        }))
                        .line_height(px(22.0))
                        .text_color(P::ink2())
                        .bg(P::transparent())
                        .on_composition_change(move |c: &Composition| composing.set(c.composing))
                        .on_change(move |val: &str| {
                            let s = val.to_string();
                            sig.set(s.clone());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == note_id)
                                    && let Some(NoteBlock::Quote { text, .. }) =
                                        n.payload.blocks.iter_mut().find(|b| b.id() == bid_q_chg)
                                {
                                    *text = s;
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            notebook_api::schedule_note_save(store, note_id);
                        })
                        .on_key_press(move |key: &str| {
                            if !composing.get_untracked()
                                && key == "Backspace"
                                && sig.with_untracked(String::is_empty)
                            {
                                notebook_api::handle_empty_block_backspace(store, note_id, &bid_bs);
                            }
                        }),
                )
                .into_element()
            } else {
                crate::message_stream::render_notebook_markdown_view(
                    store,
                    note_id,
                    id,
                    txt,
                    if is_mobile {
                        T::BODY_MOBILE
                    } else {
                        T::SUBHEAD
                    },
                    22.0,
                    true,
                    !is_mobile,
                    hover_gate,
                )
                .into_element()
            };
            let has_quote_hdr = !author.trim().is_empty()
                || !channel_name.trim().is_empty()
                || (jump_ch.is_some() && jump_msg.is_some());
            if !has_quote_hdr {
                let bid_q_bg = id.clone();
                let bid_q_bd = id.clone();
                let q_ctrls = desktop_floating_block_controls(
                    store,
                    note_id,
                    id.clone(),
                    editable,
                    is_mobile,
                    hov,
                );
                let mut qrow = ui_row(4.0)
                    .test_id(&format!("nb-row-{id}"))
                    .relative()
                    .w_full()
                    .min_w(px(0.0))
                    .my(px(2.0))
                    .pl(px(if is_mobile { 0.0 } else { 4.0 }))
                    .pr(px(if is_mobile {
                        0.0
                    } else if editable {
                        NOTEBOOK_DESKTOP_GUTTER
                    } else {
                        0.0
                    }))
                    .py(px(4.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .border_color(move || {
                        if nb_ctx::is_block_ctx_target(nb, &bid_q_bd) {
                            P::accent_border()
                        } else {
                            P::transparent()
                        }
                    })
                    .items_stretch();
                if !is_mobile && editable {
                    qrow = qrow.child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    ));
                }
                qrow = qrow
                    .child(
                        view()
                            .w(px(3.0))
                            .flex_shrink_0()
                            .rounded(px(2.0))
                            .bg(P::accent_border()),
                    )
                    .child(
                        view()
                            .flex_1()
                            .min_w(px(0.0))
                            .pl(px(6.0))
                            .py(px(2.0))
                            .child(quote_body),
                    )
                    .child(q_ctrls);
                if editable && let Some(gate) = hover_gate {
                    qrow = qrow
                        .cursor(Cursor::Text)
                        .bg(move || {
                            if nb_ctx::is_block_ctx_target(nb, &bid_q_bg) {
                                P::accent_soft()
                            } else if hov.get() && !nb_ctx::is_any_block_dragging(nb) {
                                row_hover_wash()
                            } else {
                                P::transparent()
                            }
                        })
                        .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                        .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
                }
                return attach_block_row_context(qrow, store, note_id, id, is_mobile);
            }
            let ctrls = block_action_controls(store, note_id, id.clone(), editable, is_mobile, hov);
            let bid_qc = id.clone();
            let qcard = ui_col(6.0)
                .flex_1()
                .min_w(px(0.0))
                .my(px(2.0))
                .p(px(12.0))
                .rounded(px(R::MD))
                .bg(P::subtle())
                .border_1()
                .border_color(move || {
                    if nb_ctx::is_block_ctx_target(nb, &bid_qc) {
                        P::accent_border()
                    } else if editable && !is_mobile && hov.get() {
                        P::line_strong()
                    } else {
                        P::line()
                    }
                })
                .child(
                    ui_row(6.0)
                        .w_full()
                        .min_w(px(0.0))
                        .items_center()
                        .justify_between()
                        .child(
                            tm(
                                format!("{author} · {channel_name} · {time_label}"),
                                T::MICRO,
                                P::ink3(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        )
                        .child(
                            ui_row(6.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(when(
                                    move || jump_ch.is_some() && jump_msg.is_some(),
                                    move || {
                                        let j_hov = signal(false);
                                        let mut jbtn = ui_pressable(
                                            &format!("nb-quote-jump-{b_idx}"),
                                            move || {
                                                if let (Some(c), Some(m)) = (jump_ch, jump_msg) {
                                                    store.jump_to_message(c, m);
                                                }
                                            },
                                        )
                                        .min_h(px(if is_mobile { 44.0 } else { 20.0 }))
                                        .px(px(if is_mobile { 8.0 } else { 0.0 }))
                                        .items_center()
                                        .justify_center()
                                        .opacity(move || {
                                            if !is_mobile && hov.get() && j_hov.get() {
                                                0.75_f32
                                            } else {
                                                1.0_f32
                                            }
                                        })
                                        .child(tm(
                                            store.t("notebookJumpChannel"),
                                            T::MICRO,
                                            P::accent(),
                                        ));
                                        if let Some(gate) = hover_gate {
                                            jbtn = jbtn
                                                .on_mouse_enter(move |_: &MouseEvent| {
                                                    if !gate.is_scrolling() {
                                                        j_hov.set(true);
                                                    }
                                                })
                                                .on_mouse_leave(move |_: &MouseEvent| {
                                                    j_hov.set(false)
                                                });
                                        }
                                        jbtn
                                    },
                                ))
                                .child(ctrls),
                        ),
                )
                .child(quote_body);
            let mut qwrap = ui_row(4.0)
                .test_id(&format!("nb-row-{id}"))
                .w_full()
                .min_w(px(0.0))
                .pl(px(if !is_mobile && editable { 4.0 } else { 0.0 }))
                .pr(px(if !is_mobile && editable {
                    NOTEBOOK_DESKTOP_GUTTER
                } else {
                    0.0
                }))
                .items_start();
            if !is_mobile && editable {
                qwrap = qwrap.child(view().pt(px(10.0)).child(nb_ctx::block_handle_button(
                    store, note_id, block, editable, hov,
                )));
            }
            qwrap = qwrap.child(qcard);
            if editable && let Some(gate) = hover_gate {
                qwrap = qwrap
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
            }
            attach_block_row_context(qwrap, store, note_id, id, is_mobile)
        }
        NoteBlock::Images { id, layout, items } => {
            let gallery = render_encrypted_image_gallery(
                store, note_id, id, layout, items, is_mobile, editable, hover_gate,
            );
            if !is_mobile && editable {
                let mut img_row = ui_row(4.0)
                    .test_id(&format!("nb-row-{id}"))
                    .w_full()
                    .min_w(px(0.0))
                    .pl(px(4.0))
                    .pr(px(NOTEBOOK_DESKTOP_GUTTER))
                    .py(px(2.0))
                    .rounded(px(R::SM))
                    .items_start()
                    .child(nb_ctx::block_handle_button(
                        store, note_id, block, editable, hov,
                    ))
                    .child(view().flex_1().min_w(px(0.0)).child(gallery));
                if let Some(gate) = hover_gate {
                    img_row = img_row
                        .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                        .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
                }
                img_row
            } else {
                gallery.test_id(&format!("nb-row-{id}"))
            }
        }
        NoteBlock::Divider { id } => {
            let ctrls = desktop_floating_block_controls(
                store,
                note_id,
                id.clone(),
                editable,
                is_mobile,
                hov,
            );
            let bid_d = id.clone();
            let mut row = ui_row(4.0)
                .test_id(&format!("nb-row-{id}"))
                .relative()
                .w_full()
                .pl(px(if is_mobile { 0.0 } else { 4.0 }))
                .pr(px(if is_mobile {
                    0.0
                } else if editable {
                    NOTEBOOK_DESKTOP_GUTTER
                } else {
                    0.0
                }))
                .py(px(6.0))
                .rounded(px(R::SM))
                .items_center();
            if !is_mobile && editable {
                row = row.child(nb_ctx::block_handle_button(
                    store, note_id, block, editable, hov,
                ));
            }
            row = row.child(view().flex_1().child(ui_divider())).child(ctrls);
            if editable && let Some(gate) = hover_gate {
                row = row
                    .bg(move || {
                        if nb_ctx::is_block_ctx_target(nb, &bid_d) {
                            P::accent_soft()
                        } else if hov.get() && !nb_ctx::is_any_block_dragging(nb) {
                            row_hover_wash()
                        } else {
                            P::transparent()
                        }
                    })
                    .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(row_uid, hov))
                    .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(row_uid, hov));
            }
            attach_block_row_context(row, store, note_id, id, is_mobile)
        }
        NoteBlock::Unknown(raw) => {
            let unknown_id = raw.get("id").and_then(|v| v.as_str()).unwrap_or("unknown");
            view().test_id(&format!("nb-row-unknown-{unknown_id}"))
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn render_encrypted_image_gallery(
    store: ClientStore,
    note_id: Uuid,
    block_id: &str,
    layout: &str,
    items: &[NoteImageItem],
    is_mobile: bool,
    editable: bool,
    hover_gate: Option<StreamHoverGate>,
) -> View {
    let nb = store.notebook;
    let two_cols = layout == "cols-2" && items.len() > 1 && !is_mobile;
    let blk_id_str = block_id.to_string();

    let mut cards = Vec::with_capacity(items.len());
    for (idx, item) in items.iter().enumerate() {
        notebook_api::ensure_notebook_image_decrypted(store, item);
        let items_for_lb = items.to_vec();
        let watch_id = item.thumb_blob_id.unwrap_or(item.blob_id);
        let inline_fallback = item.local_preview_b64.clone();
        let aspect = (item.width.max(1) as f32 / item.height.max(1) as f32).clamp(0.5, 2.4);
        let tile_h = if two_cols {
            170.0
        } else {
            (340.0 / aspect).clamp(160.0, 320.0)
        };
        let img_id = item.id.clone();
        let blk_id_del = blk_id_str.clone();
        let blk_id_lay = blk_id_str.clone();
        let items_len = items.len();
        let is_cols2 = layout == "cols-2";

        let card_hov = signal(false);
        let card_uid = Uuid::new_v4();
        let stage_hov = signal(false);
        let mut preview_stage = ui_pressable(&format!("nb-img-open-{img_id}"), move || {
            notebook_api::open_notebook_image_lightbox(store, &items_for_lb, idx);
        })
        .w_full()
        .h(px(tile_h))
        .bg(P::subtle())
        .opacity(move || {
            if !is_mobile && card_hov.get() && stage_hov.get() {
                0.95_f32
            } else {
                1.0_f32
            }
        })
        .overflow_hidden()
        .items_center()
        .justify_center()
        .child(dynamic(move || {
            let uri_opt = nb.decrypted_image_uris.watch(watch_id).or_else(|| {
                notebook_api::safe_notebook_local_preview_uri(
                    store.live_mode.get_untracked(),
                    inline_fallback.as_deref(),
                )
                .map(|s| SharedString::from(s.to_string()))
            });
            match uri_opt {
                Some(uri) => image(ImageSrc::from(uri))
                    .size_full()
                    .object_fit(ResizeMode::Cover)
                    .into_element(),
                None => center_v(view().size_full())
                    .child(tide_icon(I::Image, 24.0, P::ink4()))
                    .into_element(),
            }
        }));
        if let Some(gate) = hover_gate {
            preview_stage = preview_stage
                .on_mouse_enter(move |_: &MouseEvent| {
                    if !gate.is_scrolling() {
                        stage_hov.set(true);
                    }
                })
                .on_mouse_leave(move |_: &MouseEvent| stage_hov.set(false));
        }

        let cap_sig = signal(item.caption.clone());
        let blk_id_cap = blk_id_str.clone();
        let img_id_cap = img_id.clone();
        let cap_el = if editable {
            let blk_id_cap_ctx = blk_id_str.clone();
            let img_id_cap_ctx = img_id.clone();
            let mut c_inp = input()
                .test_id(&format!("nb-img-cap-{img_id_cap}"))
                .cursor(Cursor::Text)
                .value(move || cap_sig.get())
                .placeholder(store.tr("notebookCaptionPlaceholder"))
                .flex_1()
                .min_w(px(0.0))
                .text_size(px(T::MICRO))
                .text_color(P::ink2())
                .bg(P::transparent())
                .on_change(move |val: &str| {
                    let s = val.to_string();
                    cap_sig.set(s.clone());
                    nb.notes.update(|all| {
                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                            for b in &mut n.payload.blocks {
                                if let NoteBlock::Images { id, items, .. } = b
                                    && *id == blk_id_cap
                                    && let Some(im) =
                                        items.iter_mut().find(|im| im.id == img_id_cap)
                                {
                                    im.caption = s.clone();
                                    n.updated_at = chrono::Utc::now();
                                }
                            }
                        }
                    });
                    notebook_api::schedule_note_save(store, note_id);
                });
            if !store.viewport.get_untracked().is_touch {
                c_inp = c_inp.on_context_menu(move |ev: &ContextMenuEvent| {
                    nb.open_context_menu(
                        NotebookContextTarget::Image {
                            note_id,
                            block_id: blk_id_cap_ctx.clone(),
                            image_id: img_id_cap_ctx.clone(),
                            image_index: idx,
                        },
                        ev.page_position.x.0,
                        ev.page_position.y.0,
                        false,
                    );
                });
            }
            c_inp.into_element()
        } else {
            tc(item.caption.clone(), T::MICRO, P::ink2())
                .truncate()
                .into_element()
        };

        let caption_bar = ui_row(6.0)
            .w_full()
            .px(px(10.0))
            .py(px(7.0))
            .bg(P::sheet_bg())
            .border_t_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .child(
                ui_row(5.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(tide_icon(I::Lock, 11.0, P::green()))
                    .child(cap_el),
            )
            .child(
                ui_row(4.0)
                    .items_center()
                    .child(when(
                        move || editable && items_len > 1 && !is_mobile,
                        move || {
                            let bl = blk_id_lay.clone();
                            let lay_hov = signal(false);
                            let mut lay_btn =
                                ui_pressable(&format!("nb-img-lay-{bl}"), move || {
                                    nb.notes.update(|all| {
                                        if let Some(n) = all.iter_mut().find(|n| n.id == note_id) {
                                            for b in &mut n.payload.blocks {
                                                if let NoteBlock::Images { id, layout, .. } = b
                                                    && *id == bl
                                                {
                                                    *layout = if layout == "cols-2" {
                                                        "single".to_string()
                                                    } else {
                                                        "cols-2".to_string()
                                                    };
                                                }
                                            }
                                        }
                                    });
                                    nb.bump_structure();
                                    notebook_api::schedule_note_save(store, note_id);
                                })
                                .px(px(6.0))
                                .py(px(2.0))
                                .rounded(px(R::XS))
                                .bg(move || {
                                    if card_hov.get() && lay_hov.get() {
                                        P::subtle()
                                    } else {
                                        P::surface()
                                    }
                                })
                                .border_1()
                                .border_color(move || {
                                    if card_hov.get() && lay_hov.get() {
                                        P::line_strong()
                                    } else {
                                        P::line()
                                    }
                                })
                                .child(tm(
                                    if is_cols2 {
                                        store.tr("notebookImageToggleSingle")
                                    } else {
                                        store.tr("notebookImageToggleCols")
                                    },
                                    T::MICRO,
                                    P::ink2(),
                                ));
                            if let Some(gate) = hover_gate {
                                lay_btn = lay_btn
                                    .on_mouse_enter(move |_: &MouseEvent| {
                                        if !gate.is_scrolling() {
                                            lay_hov.set(true);
                                        }
                                    })
                                    .on_mouse_leave(move |_: &MouseEvent| lay_hov.set(false));
                            }
                            lay_btn
                        },
                    ))
                    .child(when(
                        move || editable,
                        move || {
                            let bd = blk_id_del.clone();
                            let ii = img_id.clone();
                            let del_hov = signal(false);
                            let del_sz = if is_mobile { 44.0 } else { 24.0 };
                            let mut del_btn =
                                ui_pressable(&format!("nb-img-del-{ii}"), move || {
                                    store.overlay.set(Some(Ov::ConfirmDeleteNotebookImage {
                                        note_id,
                                        block_id: bd.clone(),
                                        image_id: ii.clone(),
                                    }));
                                })
                                .w(px(del_sz))
                                .h(px(del_sz))
                                .rounded(px(R::XS))
                                .bg(move || {
                                    if !is_mobile && card_hov.get() && del_hov.get() {
                                        P::red_soft()
                                    } else {
                                        P::transparent()
                                    }
                                })
                                .items_center()
                                .justify_center()
                                .child(tide_icon(
                                    I::Trash,
                                    12.0,
                                    P::red(),
                                ));
                            if let Some(gate) = hover_gate {
                                del_btn = del_btn
                                    .on_mouse_enter(move |_: &MouseEvent| {
                                        if !gate.is_scrolling() {
                                            del_hov.set(true);
                                        }
                                    })
                                    .on_mouse_leave(move |_: &MouseEvent| del_hov.set(false));
                            }
                            del_btn
                        },
                    )),
            );

        let img_id_ctx = item.id.clone();
        let img_id_bd = item.id.clone();
        let blk_id_ctx = blk_id_str.clone();
        let mut card = ui_col(0.0)
            .test_id(&format!("nb-img-tile-{}", item.id))
            .flex_1()
            .min_w(px(0.0))
            .rounded(px(R::MD))
            .border_1()
            .border_color(move || {
                if nb_ctx::is_image_ctx_target(nb, &img_id_bd) {
                    P::accent()
                } else {
                    P::line()
                }
            })
            .overflow_hidden()
            .child(preview_stage)
            .child(caption_bar);
        if !store.viewport.get_untracked().is_touch {
            card = card.on_context_menu(move |ev: &ContextMenuEvent| {
                nb.open_context_menu(
                    NotebookContextTarget::Image {
                        note_id,
                        block_id: blk_id_ctx.clone(),
                        image_id: img_id_ctx.clone(),
                        image_index: idx,
                    },
                    ev.page_position.x.0,
                    ev.page_position.y.0,
                    false,
                );
            });
        }
        if let Some(gate) = hover_gate {
            card = card
                .on_mouse_enter(move |_: &MouseEvent| gate.enter_item(card_uid, card_hov))
                .on_mouse_leave(move |_: &MouseEvent| gate.leave_item(card_uid, card_hov));
        }
        cards.push(card);
    }

    if two_cols {
        let mut outer = ui_col(8.0).w_full();
        for pair in cards.chunks(2) {
            let mut row = ui_row(8.0).w_full();
            for c in pair {
                row = row.child(c.clone());
            }
            outer = outer.child(row);
        }
        outer
    } else {
        cards
            .into_iter()
            .fold(ui_col(8.0).w_full(), |col, c| col.child(c))
    }
}

/* =========================================================================
5. DOCKED RIGHT CHANNEL NOTEBOOK PANEL (`RightPanel::ChannelNotebook`)
========================================================================= */
