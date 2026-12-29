use super::*;

pub fn channel_notebook_panel(store: ClientStore) -> View {
    oarchat_nshm::install_notebook_context_menu_bridge();
    notebook_api::hydrate_notebook(store);
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let is_compact_panel = vp.is_touch || vp.is_compact_shell();

    let resolve_panel_note = move |ch_id: Uuid| -> Option<DecryptedNotebookNote> {
        let targeted = nb
            .panel_preview_note
            .get_untracked()
            .filter(|(c, _)| *c == ch_id)
            .and_then(|(_, nid)| nb.find_active_note(nid));
        if targeted.is_some() {
            return targeted;
        }
        nb.notes.with_untracked(|all| {
            let mut list: Vec<_> = all
                .iter()
                .filter(|n| !n.is_trashed() && n.scope == "channel" && n.channel_id == Some(ch_id))
                .cloned()
                .collect();
            list.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
            list.into_iter().next()
        })
    };

    let close_btn = with_icon_btn_feedback_store(
        ui_pressable("right-panel-close", move || {
            nb.panel_editing.set(false);
            if is_compact_panel {
                store.pop_mobile_screen(move || store.right_panel.set(RP::None));
            } else {
                store.set_right_panel_adaptive(RP::None);
            }
        })
        .flex_shrink_0()
        .w(px(if is_compact_panel { 44.0 } else { 30.0 }))
        .h(px(if is_compact_panel { 44.0 } else { 30.0 }))
        .rounded(px(if is_compact_panel { R::MD } else { R::SM }))
        .cursor(Cursor::Pointer),
        store,
    );
    let close_btn = center_v(close_btn).child(tide_icon(
        if is_compact_panel {
            I::ArrowLeft
        } else {
            I::Close
        },
        if is_compact_panel { 20.0 } else { 15.5 },
        P::ink2(),
    ));

    let expand_btn = with_icon_btn_feedback_store(
        ui_pressable("nb-rnb-expand", move || {
            let ch_id = store.active_channel_id.get_untracked();
            notebook_api::flush_markdown_source_if_active(store, nb.active_note_id.get_untracked());
            nb.reset_mobile_nav();
            if let Some(n) = resolve_panel_note(ch_id) {
                nb.set_search_query(String::new());
                nb.tag_filter.set(None);
                let cur_scope = nb.scope_filter.get_untracked();
                let visible_under_scope = match cur_scope {
                    NotebookScopeFilter::All => !n.is_trashed(),
                    NotebookScopeFilter::ChannelAll => !n.is_trashed() && n.scope == "channel",
                    NotebookScopeFilter::Channel(cid) => {
                        !n.is_trashed() && n.scope == "channel" && n.channel_id == Some(cid)
                    }
                    _ => false,
                };
                if !visible_under_scope {
                    nb.scope_filter.set(NotebookScopeFilter::All);
                }
                if nb.active_note_id.get_untracked() != Some(n.id) {
                    nb.single_lock_pw_input.set(String::new());
                    nb.single_lock_error.set(None);
                    nb.block_drop_target.set(None);
                }
                nb.active_note_id.set(Some(n.id));
                nb.sync_md_source_draft_for_active();
                nb.mobile_detail_open.set(true);
                nb.mobile_editing.set(nb.panel_editing.get_untracked());
            }
            nb.panel_editing.set(false);
            store.set_right_panel_adaptive(RP::None);
            store.rail_view.set(RV::Notebook);
        })
        .flex_shrink_0()
        .w(px(if is_compact_panel { 44.0 } else { 30.0 }))
        .h(px(if is_compact_panel { 44.0 } else { 30.0 }))
        .rounded(px(if is_compact_panel { R::MD } else { R::SM }))
        .cursor(Cursor::Pointer)
        .tooltip(oarchat_tooltip(store.tr("notebookExpandFull"))),
        store,
    )
    .items_center()
    .justify_center()
    .child(tide_icon(
        I::Maximize2,
        if is_compact_panel { 17.5 } else { 14.5 },
        P::ink2(),
    ));

    let edit_toggle_btn = dynamic(move || {
        let unlocked = nb.vault_stage.get() == NotebookVaultStage::Unlocked;
        let _rev = nb.struct_rev.get();
        let _targeted = nb.panel_preview_note.get();
        let ch_id = store.active_channel_id.get();
        let editing_now = nb.panel_editing.get();
        let can_edit = unlocked && resolve_panel_note(ch_id).is_some_and(|n| !n.is_locked_hidden());
        if !can_edit {
            return view();
        }
        if is_compact_panel {
            let lbl = store.tr(if editing_now {
                "done"
            } else {
                "notebookEditBtn"
            });
            let visual = if editing_now {
                view()
                    .h(px(32.0))
                    .px(px(13.0))
                    .rounded(px(R::FULL))
                    .bg(P::brand_surface())
                    .items_center()
                    .justify_center()
                    .child(ui_txt(lbl, 13.0, FontWeight::SEMIBOLD, P::on_brand()))
            } else {
                view()
                    .h(px(32.0))
                    .px(px(10.0))
                    .rounded(px(R::FULL))
                    .items_center()
                    .justify_center()
                    .child(ui_txt(lbl, 14.0, FontWeight::SEMIBOLD, P::accent()))
            };
            ui_pressable("nb-rnb-edit-toggle", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                nb.panel_editing.set(!nb.panel_editing.get_untracked());
            })
            .flex_shrink_0()
            .min_w(px(44.0))
            .min_h(px(44.0))
            .items_center()
            .justify_center()
            .active(|s| s.opacity(0.84).scale(0.96))
            .child(visual)
        } else {
            ui_pressable("nb-rnb-edit-toggle", move || {
                nb.panel_editing.set(!nb.panel_editing.get_untracked());
            })
            .h(px(30.0))
            .px(px(9.0))
            .rounded(px(R::SM))
            .cursor(Cursor::Pointer)
            .bg(if editing_now {
                P::accent_soft()
            } else {
                P::surface()
            })
            .border_1()
            .border_color(if editing_now {
                P::accent_border()
            } else {
                P::line()
            })
            .hover(move |s| {
                s.bg(if editing_now {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_color(if editing_now {
                    P::accent_border()
                } else {
                    P::line_strong()
                })
            })
            .flex_row()
            .items_center()
            .gap(px(4.0))
            .child(tide_icon(
                if editing_now { I::Check } else { I::Edit },
                12.5,
                if editing_now { P::accent() } else { P::ink2() },
            ))
            .child(tm(
                store.t(if editing_now {
                    "done"
                } else {
                    "notebookEditBtn"
                }),
                T::MICRO,
                if editing_now { P::accent() } else { P::ink2() },
            ))
        }
    });

    let header_title_row = ui_row(7.0)
        .flex_1()
        .min_w(px(0.0))
        .overflow_hidden()
        .items_center()
        .child(when(
            move || !is_compact_panel,
            move || tide_icon(I::BookOpen, 15.0, P::accent()),
        ))
        .child(
            tb(
                store.t("notebookChannelPanelTitle"),
                if is_compact_panel { 16.0 } else { T::SUBHEAD },
                P::ink(),
            )
            .flex_1()
            .line_height(px(if is_compact_panel { 20.0 } else { 18.0 }))
            .min_w(px(0.0))
            .truncate(),
        )
        .child(e2ee_badge_pill(store.t("notebookE2eePill"), false));

    let header = if is_compact_panel {
        ui_row(4.0)
            .test_id("right-inspector-header")
            .flex_shrink_0()
            .w_full()
            .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
            .pt(move || px(store.viewport_chrome_memo.get().safe_top))
            .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .justify_between()
            .overflow_hidden()
            .child(
                ui_row(2.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .child(close_btn)
                    .child(header_title_row),
            )
            .child(
                ui_row(0.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(edit_toggle_btn)
                    .child(expand_btn),
            )
    } else {
        ui_row(8.0)
            .test_id("right-inspector-header")
            .flex_shrink_0()
            .w_full()
            .h(px(52.0))
            .px(px(14.0))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .window_drag(true)
            .items_center()
            .justify_between()
            .overflow_hidden()
            .child(header_title_row)
            .child(
                ui_row(4.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(edit_toggle_btn)
                    .child(expand_btn)
                    .child(close_btn),
            )
    };

    let panel_key = computed(move || {
        (
            store.active_channel_id.get(),
            nb.vault_stage.get(),
            nb.panel_preview_note.get(),
            nb.panel_editing.get(),
            nb.struct_rev.get(),
        )
    });
    let body = dynamic(move || {
        let (ch_id, stage, targeted_pair, editing_now, _rev) = panel_key.get();
        if stage != NotebookVaultStage::Unlocked {
            // Compact in-place vault unlock right beside chat so unlocking
            // immediately reveals the clicked note without leaving conversation!
            if matches!(
                stage,
                NotebookVaultStage::NewDeviceUnlock | NotebookVaultStage::BiometricLocked
            ) {
                let bio_available = stage == NotebookVaultStage::BiometricLocked
                    && nb.biometric_available.get()
                    && nb.touch_id_enabled.get();
                let mut col = ui_col(12.0)
                    .w_full()
                    .max_w(px(300.0))
                    .items_center()
                    .child(
                        center_v(
                            view()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(12.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line()),
                        )
                        .child(tide_icon(I::Lock, 20.0, P::accent())),
                    )
                    .child(tb(store.t("notebookUnlockTitle"), T::SUBHEAD, P::ink()))
                    .child(
                        tc(store.t("notebookCardLockedSub"), T::CAPTION, P::ink3())
                            .line_height(px(19.0))
                            .text_center(),
                    );
                if bio_available {
                    col = col.child(dynamic(move || {
                        let busy = nb.busy.get();
                        oarchat_action_button(
                            "nb-rnb-unlock-bio",
                            Some(I::Fingerprint),
                            store.tr("notebookUnlockBioBtn"),
                            OarChatButtonVariant::Secondary,
                            vp,
                            !busy,
                            true,
                            false,
                            move || {
                                if !nb.busy.get_untracked() {
                                    notebook_api::trigger_biometric_vault_unlock(store);
                                }
                            },
                        )
                    }));
                }
                let forgot_btn = ui_pressable("nb-rnb-forgot-btn", move || {
                    nb.error_text.set(None);
                    store.overlay.set(Some(Ov::NotebookForgotPassword));
                })
                .min_h(px(if is_compact_panel { 44.0 } else { 24.0 }))
                .px(px(6.0))
                .rounded(px(R::XS))
                .items_center()
                .justify_center()
                .hover(|s| s.opacity(0.75))
                .child(tm(store.t("notebookForgotBtn"), T::MICRO, P::accent()));
                let err_banner = dynamic(move || {
                    let Some(err) = nb.error_text.get() else {
                        return view();
                    };
                    view().w_full().pt(px(8.0)).child(oarchat_dialog_banner(
                        "nb-rnb-unlock-err",
                        err,
                        OarChatDialogBannerTone::Error,
                    ))
                });
                let pw_group = ui_col(0.0)
                    .w_full()
                    .child(nb_password_field(
                        "nb-rnb-unlock-pw",
                        "nb-rnb-unlock-pw-eye",
                        store,
                        nb.pw_input,
                        store.t("notebookUnlockPasswordPlaceholder"),
                        vp,
                        !bio_available,
                        nb.error_text,
                        move || {
                            if !nb.busy.get_untracked() {
                                notebook_api::submit_vault_unlock_password(store);
                            }
                        },
                    ))
                    .child(err_banner);
                col = col
                    .child(pw_group)
                    .child(view().w_full().child(dynamic(move || {
                        let busy = nb.busy.get();
                        let unlock_var = if store.overlay.get().is_some() {
                            OarChatButtonVariant::Secondary
                        } else {
                            OarChatButtonVariant::Primary
                        };
                        oarchat_action_button(
                            "nb-rnb-go-unlock",
                            None,
                            store.tr(if busy {
                                "notebookPasswordDeriving"
                            } else {
                                "notebookUnlockSubmit"
                            }),
                            unlock_var,
                            vp,
                            !busy,
                            true,
                            false,
                            move || {
                                if !nb.busy.get_untracked() {
                                    notebook_api::submit_vault_unlock_password(store);
                                }
                            },
                        )
                    })))
                    .child(forgot_btn);
                let sc = scroll()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .bounces(false)
                    .oarchat_vertical_scroll(false)
                    .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                    .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                    .child(
                        view()
                            .w_full()
                            .min_h(relative(1.0))
                            .px(px(24.0))
                            .pt(px(24.0))
                            .pb(move || {
                                if is_compact_panel {
                                    let kb = keyboard_height().0.max(0.0);
                                    let sb = store.viewport_chrome_memo.get().safe_bottom.max(0.0);
                                    px(if kb > 0.0 { 24.0 + kb } else { 36.0 + sb })
                                } else {
                                    px(24.0)
                                }
                            })
                            .items_center()
                            .justify_center()
                            .child(col),
                    );
                return view()
                    .flex_1()
                    .min_h(px(0.0))
                    .w_full()
                    .overflow_hidden()
                    .child(sc);
            }

            return center_v(view().flex_1().w_full().p(px(24.0))).child(
                ui_col(10.0)
                    .max_w(px(280.0))
                    .items_center()
                    .child(
                        center_v(
                            view()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(12.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line()),
                        )
                        .child(tide_icon(I::Lock, 20.0, P::accent())),
                    )
                    .child(tb(store.t("notebookUnlockTitle"), T::SUBHEAD, P::ink()))
                    .child(
                        tc(store.t("notebookCardLockedSub"), T::CAPTION, P::ink3())
                            .line_height(px(19.0))
                            .text_center(),
                    )
                    .child(dynamic(move || {
                        let unlock_var = if store.overlay.get().is_some() {
                            OarChatButtonVariant::Secondary
                        } else {
                            OarChatButtonVariant::Primary
                        };
                        oarchat_button(
                            "nb-rnb-go-unlock",
                            store.tr("notebookUnlockSubmit"),
                            unlock_var,
                            vp,
                            move || {
                                store.set_right_panel_adaptive(RP::None);
                                store.rail_view.set(RV::Notebook);
                            },
                        )
                    })),
            );
        }

        let channel_notes: Vec<DecryptedNotebookNote> = nb.notes.with_untracked(|all| {
            let mut list: Vec<_> = all
                .iter()
                .filter(|n| !n.is_trashed() && n.scope == "channel" && n.channel_id == Some(ch_id))
                .cloned()
                .collect();
            list.sort_by(|a, b| {
                b.is_pinned
                    .cmp(&a.is_pinned)
                    .then_with(|| b.updated_at.cmp(&a.updated_at))
            });
            list
        });

        let selected_note = targeted_pair
            .filter(|(c, _)| *c == ch_id)
            .and_then(|(_, nid)| nb.find_active_note(nid))
            .or_else(|| channel_notes.first().cloned());

        let Some(note) = selected_note else {
            return center_v(view().flex_1().w_full().p(px(24.0))).child(
                ui_col(10.0)
                    .max_w(px(280.0))
                    .items_center()
                    .child(
                        center_v(
                            view()
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(12.0))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line()),
                        )
                        .child(tide_icon(I::BookOpen, 20.0, P::ink3())),
                    )
                    .child(tb(
                        store.t("notebookEmptyChannelTitle"),
                        T::SUBHEAD,
                        P::ink(),
                    ))
                    .child(
                        tc(
                            store.t("notebookEmptyChannelSubtitle"),
                            T::CAPTION,
                            P::ink3(),
                        )
                        .line_height(px(19.0))
                        .text_center(),
                    )
                    .child(oarchat_button(
                        "nb-rnb-create-ch-note",
                        store.tr("notebookCreateChannelNote"),
                        OarChatButtonVariant::Secondary,
                        vp,
                        move || {
                            notebook_api::create_encrypted_note_in_channel(store, "meeting", ch_id);
                        },
                    )),
            );
        };

        let nid = note.id;
        let locked_hidden = note.is_locked_hidden();

        // Multi-note pill switcher when the channel has >= 2 shared notes.
        let note_switcher = if channel_notes.len() > 1 {
            let strip = channel_notes.iter().enumerate().fold(
                ui_row(6.0).px(px(12.0)).py(px(8.0)),
                |r, (idx, cn)| {
                    let cn_id = cn.id;
                    let is_cur = cn_id == nid;
                    let lbl = if cn.payload.title.trim().is_empty() {
                        store.tr("notebookUntitled")
                    } else {
                        cn.payload.title.clone()
                    };
                    r.child(
                        ui_pressable(&format!("nb-rnb-tab-{idx}"), move || {
                            if cn_id != nid {
                                nb.single_lock_pw_input.set(String::new());
                                nb.single_lock_error.set(None);
                                nb.block_drop_target.set(None);
                            }
                            nb.panel_preview_note.set(Some((ch_id, cn_id)));
                        })
                        .min_h(px(if is_compact_panel { 44.0 } else { 28.0 }))
                        .px(px(10.0))
                        .rounded(px(R::FULL))
                        .cursor(Cursor::Pointer)
                        .bg(if is_cur {
                            P::accent_soft()
                        } else {
                            P::surface()
                        })
                        .border_1()
                        .border_color(if is_cur {
                            P::accent_border()
                        } else {
                            P::line()
                        })
                        .flex_row()
                        .items_center()
                        .child(
                            ui_txt(
                                lbl,
                                12.0,
                                if is_cur {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if is_cur { P::accent() } else { P::ink2() },
                            )
                            .max_w(px(140.0))
                            .truncate(),
                        ),
                    )
                },
            );
            view()
                .test_id("nb-rnb-note-switcher")
                .w_full()
                .bg(P::sheet_bg())
                .border_b_1()
                .border_color(P::line())
                .child(
                    scroll()
                        .w_full()
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .scrollbar(ScrollbarSetting::Hidden)
                        .child(strip),
                )
        } else {
            view()
        };

        if locked_hidden {
            return view()
                .flex_1()
                .size_full()
                .min_h(px(0.0))
                .flex_col()
                .child(note_switcher)
                .child(render_single_note_lock_gate(store, &note, true));
        }

        let quick_add = if editing_now {
            view()
                .w_full()
                .p(px(10.0))
                .pb(move || {
                    if is_compact_panel {
                        px(10.0 + store.viewport_chrome_memo.get().safe_bottom)
                    } else {
                        px(10.0)
                    }
                })
                .border_t_1()
                .border_color(P::line())
                .bg(P::sheet_bg())
                .child({
                    let qt_comp = signal(false);
                    let qt_ref = element_ref();
                    let qt_submit_ref = qt_ref;
                    attach_input_focus_with_ref(
                        nb,
                        NB_FOCUS_QUICK_TODO,
                        false,
                        qt_ref,
                        oarchat_input(
                            "nb-rnb-quick-todo",
                            nb.quick_todo_draft,
                            store.t("notebookQuickTodoPlaceholder"),
                            vp,
                            false,
                        )
                        .on_composition_change(move |c: &Composition| qt_comp.set(c.composing))
                        .on_selection_change(move |sel: &Selection| {
                            nb.record_selection(NB_FOCUS_QUICK_TODO, sel.start, sel.end);
                        })
                        .on_context_menu(move |ev: &ContextMenuEvent| {
                            nb_ctx::open_field_context_menu(
                                store,
                                Some(nid),
                                NotebookTextFieldKind::QuickTodo,
                                NB_FOCUS_QUICK_TODO,
                                ev.page_position.x.0,
                                ev.page_position.y.0,
                            );
                        })
                        .submit_behavior(SubmitBehavior::Submit)
                        .on_submit(move |_: &str| {
                            if qt_comp.get_untracked() {
                                return;
                            }
                            qt_submit_ref.commit_composition();
                            let txt = nb.quick_todo_draft.get_untracked().trim().to_string();
                            if txt.is_empty() {
                                return;
                            }
                            nb.quick_todo_draft.set(String::new());
                            nb.notes.update(|all| {
                                if let Some(n) = all.iter_mut().find(|n| n.id == nid) {
                                    n.payload.blocks.push(NoteBlock::Todo {
                                        id: format!("t_{}", Uuid::new_v4().simple()),
                                        done: false,
                                        text: txt,
                                    });
                                    n.updated_at = chrono::Utc::now();
                                }
                            });
                            nb.set_pending_focus_block(NB_FOCUS_QUICK_TODO.to_string());
                            nb.bump_structure();
                            notebook_api::schedule_note_save(store, nid);
                        }),
                    )
                })
        } else {
            view()
        };

        let is_touch = store.viewport.get_untracked().is_touch;
        view()
            .test_id("nb-rnb-note-preview")
            .flex_1()
            .size_full()
            .min_h(px(0.0))
            .flex_col()
            .child(note_switcher)
            .child(render_document_canvas(store, &note, is_touch, editing_now))
            .child(quick_add)
    });

    view()
        .test_id("channel-notebook-panel")
        .relative()
        .size_full()
        .flex_col()
        .bg(P::surface())
        .child(header)
        .child(body)
        .child(nb_ctx::render_notebook_context_menu_host(store))
}

/* =========================================================================
6. CHAT MESSAGE ENCRYPTED NOTEBOOK CARD (ID-ONLY — ZERO PLAINTEXT LEAK!)
========================================================================= */

pub(crate) fn render_notebook_card_el(
    store: ClientStore,
    stable_key: Uuid,
    touch: bool,
) -> impl IntoElement {
    when(
        move || {
            store.has_any_notebook_cards_memo.get()
                && store.notebook_cards.with(|m| m.contains_key(&stable_key))
        },
        move || {
            dynamic(move || {
                let card = store.notebook_cards.with(|m| m.get(&stable_key).cloned());
                match card {
                    Some(c) => render_notebook_card_view(store, &c, touch),
                    None => view(),
                }
            })
        },
    )
}

pub(super) fn render_notebook_card_view(
    store: ClientStore,
    card: &NotebookCardDto,
    touch: bool,
) -> View {
    let nb = store.notebook;
    let nid = card.note_id;
    let unlocked = nb.is_unlocked();
    let active_note = if unlocked {
        nb.notes
            .with(|all| all.iter().find(|n| n.id == nid && !n.is_trashed()).cloned())
    } else {
        None
    };

    // Never leak plaintext when vault is locked, single-locked, or trashed!
    let (
        title_text,
        snippet_text,
        sub_meta,
        todo_prog,
        img_count,
        tags,
        is_single_locked,
        disabled,
    ) = if !unlocked {
        (
            store.tr("notebookCardLockedTitle"),
            String::new(),
            store.tr("notebookCardLockedSub"),
            None,
            0usize,
            Vec::new(),
            false,
            false,
        )
    } else if let Some(ref n) = active_note {
        let t = if n.payload.title.trim().is_empty() {
            store.tr("notebookUntitled")
        } else {
            n.payload.title.clone()
        };
        if n.is_locked_hidden() {
            let locked_t = if n.payload.title.trim().is_empty() {
                store.tr("notebookLockedBadge")
            } else {
                t
            };
            (
                locked_t,
                String::new(),
                store.tr("notebookCardSingleLockedMeta"),
                None,
                0,
                Vec::new(),
                true,
                false,
            )
        } else {
            let snip = n.payload.snippet();
            let prog = n.payload.todo_progress();
            let imgs = n.payload.image_count();
            let tgs: Vec<String> = n.payload.tags.iter().take(2).cloned().collect();
            (
                t,
                snip,
                store.tr("notebookCardMeta"),
                prog,
                imgs,
                tgs,
                false,
                false,
            )
        }
    } else {
        (
            store.tr("notebookCardTrashedTitle"),
            String::new(),
            store.tr("notebookCardMeta"),
            None,
            0,
            Vec::new(),
            false,
            true,
        )
    };

    let open_in_place = move || {
        if disabled {
            return;
        }
        if touch {
            store.trigger_haptic(nsh_core::Haptic::Selection);
        }
        let cur_ch = store.active_channel_id.get_untracked();
        let prev_preview = nb.panel_preview_note.get_untracked();
        batch(|| {
            if prev_preview.map(|(_, pid)| pid) != Some(nid) {
                nb.single_lock_pw_input.set(String::new());
                nb.single_lock_error.set(None);
                nb.block_drop_target.set(None);
            }
            nb.panel_preview_note.set(Some((cur_ch, nid)));
            nb.panel_editing.set(false);
        });
        store.set_right_panel_adaptive(RP::ChannelNotebook);
    };

    let (badge_bg, badge_bd, badge_ic, badge_fg) = if disabled {
        (P::subtle(), P::line(), I::Trash, P::ink3())
    } else if !unlocked || is_single_locked {
        (P::amber_soft(), P::amber_border(), I::Lock, P::amber_text())
    } else {
        (P::green_soft(), P::green_border(), I::FileText, P::green())
    };

    let icon_badge = center_v(
        view()
            .flex_shrink_0()
            .w(px(34.0))
            .h(px(34.0))
            .rounded(px(9.0))
            .bg(badge_bg)
            .border_1()
            .border_color(badge_bd),
    )
    .child(tide_icon(badge_ic, 15.5, badge_fg));

    let trailing = if disabled {
        view()
            .flex_shrink_0()
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(R::SM))
            .bg(P::subtle())
            .child(tc(store.t("notebookCardTrashedBtn"), T::MICRO, P::ink3()))
    } else if touch {
        // Mobile Touch-Native: full-width tappable card with chevron (zero box-in-box buttons).
        view()
            .test_id(&format!("chat-nb-open-{nid}"))
            .flex_shrink_0()
            .pl(px(4.0))
            .items_center()
            .justify_center()
            .child(tide_icon(I::ChevronRight, 16.0, P::ink3()))
    } else {
        let lbl_key = if !unlocked || is_single_locked {
            "notebookCardUnlockPreview"
        } else {
            "notebookCardPreview"
        };
        ui_row(4.0)
            .test_id(&format!("chat-nb-open-{nid}"))
            .flex_shrink_0()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .items_center()
            .child(tm(store.t(lbl_key), T::MICRO, P::ink()))
            .child(tide_icon(I::ChevronRight, 12.0, P::ink3()))
    };

    let mut content_col = ui_col(3.0).flex_1().min_w(px(0.0)).overflow_hidden().child(
        ui_row(6.0)
            .w_full()
            .min_w(px(0.0))
            .overflow_hidden()
            .items_center()
            .child(
                tb(
                    title_text,
                    if touch { 15.0 } else { T::SUBHEAD },
                    if disabled { P::ink3() } else { P::ink() },
                )
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .line_height(px(if touch { 21.0 } else { 20.0 }))
                .truncate(),
            )
            .child(when(
                move || unlocked && !disabled && !is_single_locked,
                move || {
                    ui_row(3.0)
                        .flex_shrink_0()
                        .px(px(5.0))
                        .py(px(1.5))
                        .rounded(px(R::FULL))
                        .bg(P::green_soft())
                        .border_1()
                        .border_color(P::green_border())
                        .items_center()
                        .child(tide_icon(I::Lock, 9.5, P::green()))
                        .child(tm(store.t("notebookE2eePill"), 11.0, P::green()))
                },
            )),
    );

    if !snippet_text.is_empty() {
        content_col = content_col.child(
            tc(
                snippet_text,
                if touch { 13.0 } else { T::CAPTION },
                P::ink2(),
            )
            .line_height(px(if touch { 19.0 } else { 18.0 }))
            .truncate(),
        );
    }

    let has_rich_meta = todo_prog.is_some() || img_count > 0 || !tags.is_empty();
    if has_rich_meta {
        let mut meta_row = ui_row(6.0).w_full().flex_wrap().items_center().pt(px(2.0));
        if let Some((done, total)) = todo_prog {
            meta_row = meta_row.child(
                ui_row(3.0)
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .items_center()
                    .child(tide_icon(I::CheckCircle, 10.5, P::ink3()))
                    .child(tc(format!("{done}/{total}"), 11.0, P::ink2())),
            );
        }
        if img_count > 0 {
            meta_row = meta_row.child(
                ui_row(3.0)
                    .px(px(5.5))
                    .py(px(1.5))
                    .rounded(px(R::XS))
                    .bg(P::subtle())
                    .items_center()
                    .child(tide_icon(I::Image, 10.5, P::ink3()))
                    .child(tc(img_count.to_string(), 11.0, P::ink2())),
            );
        }
        for tg in tags {
            meta_row = meta_row.child(
                view()
                    .px(px(6.0))
                    .py(px(1.5))
                    .rounded(px(R::FULL))
                    .bg(P::subtle())
                    .child(tc(tg, 11.0, P::ink3())),
            );
        }
        content_col = content_col.child(meta_row);
    } else {
        content_col = content_col.child(
            tc(sub_meta, T::MICRO, P::ink3())
                .line_height(px(16.0))
                .truncate(),
        );
    }

    let mut card_view = ui_pressable(&format!("chat-notebook-card-{nid}"), open_in_place)
        .w_full()
        .max_w(px(if touch { 600.0 } else { 440.0 }))
        .min_h(px(if touch { 56.0 } else { 52.0 }))
        .px(px(12.0))
        .py(px(10.0))
        .rounded(px(R::MD))
        .bg(P::sheet_bg())
        .border_1()
        .border_color(P::line())
        .opacity(if disabled { 0.65_f32 } else { 1.0_f32 })
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            ui_row(10.0)
                .flex_1()
                .min_w(px(0.0))
                .items_start()
                .child(icon_badge)
                .child(content_col),
        )
        .child(trailing);

    if !disabled {
        if touch {
            card_view = card_view.active(|s| s.scale(0.985).opacity(0.90));
        } else {
            card_view = card_view
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
                .active(|s| s.opacity(0.92));
        }
    }

    if touch {
        view().w_full().pt(px(4.0)).child(card_view)
    } else {
        view().pt(px(4.0)).child(card_view)
    }
}

/* =========================================================================
7. NOTEBOOK DIALOGS & SHEETS (Security / Forgot / Share / Templates / More)
========================================================================= */
