use super::*;

/// Renders a 3-button horizontal clipboard quick bar (`Cut / Copy / Paste`)
/// matching the Linear/Notion-inspired Quiet Precision v5.0 desktop card.
pub(super) fn render_clipboard_quick_bar(
    store: ClientStore,
    has_copyable: bool,
    on_cut: impl Fn() + 'static,
    on_copy: impl Fn() + 'static,
    on_paste: impl Fn() + 'static,
) -> View {
    let tile = |id: &'static str,
                ic: I,
                lbl_key: &'static str,
                enabled: bool,
                cb: Box<dyn Fn() + 'static>| {
        let fg = if enabled { P::ink2() } else { P::ink4() };
        let hbg = if enabled { P::well() } else { P::subtle() };
        let mut b = ui_pressable(id, move || {
            if enabled {
                cb();
            }
        })
        .flex_1()
        .min_w(px(0.0))
        .py(px(6.5))
        .px(px(3.0))
        .rounded(px(8.0))
        .bg(P::subtle())
        .overflow_hidden()
        .opacity(if enabled { 1.0_f32 } else { 0.48_f32 })
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(3.0))
        .child(tide_icon(ic, 14.0, fg))
        .child(
            ui_txt(store.tr(lbl_key), 11.0, FontWeight::MEDIUM, fg)
                .w_full()
                .text_center()
                .line_height(px(13.0))
                .truncate(),
        );
        if enabled {
            b = b.hover(move |s| s.bg(hbg)).active(|s| s.scale(0.95));
        }
        b
    };

    view()
        .w_full()
        .px(px(3.0))
        .pt(px(2.0))
        .pb(px(6.0))
        .mb(px(3.0))
        .border_b_1()
        .border_color(P::sheet_divider())
        .flex_row()
        .gap(px(4.0))
        .child(tile(
            "nb-ctx-quick-cut",
            I::Scissors,
            "notebookCtxCut",
            has_copyable,
            Box::new(on_cut),
        ))
        .child(tile(
            "nb-ctx-quick-copy",
            I::Copy,
            "notebookCtxCopy",
            has_copyable,
            Box::new(on_copy),
        ))
        .child(tile(
            "nb-ctx-quick-paste",
            I::Clipboard,
            "notebookCtxPaste",
            true,
            Box::new(on_paste),
        ))
}

/// Renders the flat 3×2 "Turn Into" block-type conversion chip grid (zero
/// cascading submenu jitter or clipping).
pub(super) fn render_turn_into_grid(
    store: ClientStore,
    note_id: Uuid,
    block_id: String,
    active_kind: &'static str,
    is_mobile: bool,
    on_done: impl Fn() + Copy + 'static,
) -> View {
    const KINDS: [(&str, &str); 6] = [
        ("paragraph", "notebookCtxTurnParagraphShort"),
        ("h2", "notebookCtxTurnHeadingShort"),
        ("todo", "notebookCtxTurnTodoShort"),
        ("quote", "notebookCtxTurnQuoteShort"),
        ("callout", "notebookCtxTurnCalloutShort"),
        ("code", "notebookCtxTurnCodeShort"),
    ];
    let chip_h = if is_mobile { 44.0 } else { 28.0 };
    let chip_r = if is_mobile { 9.0 } else { 7.0 };
    let chip_fs = if is_mobile { 12.5 } else { 11.5 };
    let row_gap = if is_mobile { 7.0 } else { 4.0 };

    let make_row = |slice: &[(&'static str, &'static str)]| {
        slice
            .iter()
            .fold(ui_row(row_gap).w_full(), |r, &(kind, lbl_key)| {
                let is_active = kind == active_kind;
                let bid = block_id.clone();
                let mut chip = ui_pressable(&format!("nb-ctx-turn-{kind}"), move || {
                    notebook_api::convert_block_kind(store, note_id, &bid, kind);
                    on_done();
                })
                .flex_1()
                .min_w(px(0.0))
                .h(px(chip_h))
                .px(px(6.0))
                .rounded(px(chip_r))
                .bg(if is_active {
                    P::accent_soft()
                } else {
                    P::subtle()
                })
                .border_1()
                .border_color(if is_active {
                    P::accent_border()
                } else {
                    P::transparent()
                })
                .items_center()
                .justify_center()
                .active(|s| s.scale(0.97))
                .child(
                    ui_txt(
                        store.tr(lbl_key),
                        chip_fs,
                        if is_active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        },
                        if is_active { P::accent() } else { P::ink2() },
                    )
                    .truncate(),
                );
                if !is_active && !is_mobile {
                    chip = chip.hover(|s| s.bg(P::well()));
                }
                r.child(chip)
            })
    };

    ui_col(row_gap)
        .w_full()
        .px(px(if is_mobile { 12.0 } else { 4.0 }))
        .pt(px(if is_mobile { 6.0 } else { 2.0 }))
        .pb(px(if is_mobile { 12.0 } else { 4.0 }))
        .child(make_row(&KINDS[0..3]))
        .child(make_row(&KINDS[3..6]))
}

/// Renders the inline Markdown formatting bar (`B / I / S / <> / Link`) shown
/// at the top of the Desktop Selection Context Menu.
pub(super) fn render_desktop_format_strip(
    store: ClientStore,
    note_id: Uuid,
    block_id: String,
    sel_start: u32,
    sel_end: u32,
    on_done: impl Fn() + Copy + 'static,
) -> View {
    let fbtn = |id: &'static str, ic: I, tip_key: &'static str, style: &'static str| {
        let bid = block_id.clone();
        ui_pressable(id, move || {
            notebook_api::apply_inline_markdown_format(
                store, note_id, &bid, sel_start, sel_end, style,
            );
            on_done();
        })
        .flex_1()
        .min_w(px(0.0))
        .h(px(28.0))
        .rounded(px(7.0))
        .bg(P::subtle())
        .hover(|s| s.bg(P::well()))
        .active(|s| s.scale(0.95))
        .tooltip(oarchat_tooltip(store.tr(tip_key)))
        .items_center()
        .justify_center()
        .child(tide_icon(ic, 13.5, P::ink2()))
    };

    view()
        .w_full()
        .px(px(3.0))
        .pt(px(2.0))
        .pb(px(6.0))
        .mb(px(3.0))
        .border_b_1()
        .border_color(P::sheet_divider())
        .flex_row()
        .gap(px(3.0))
        .child(fbtn("nb-ctx-fmt-bold", I::Bold, "notebookCtxBold", "bold"))
        .child(fbtn(
            "nb-ctx-fmt-italic",
            I::Italic,
            "notebookCtxItalic",
            "italic",
        ))
        .child(fbtn(
            "nb-ctx-fmt-strike",
            I::Strikethrough,
            "notebookCtxStrike",
            "strike",
        ))
        .child(fbtn(
            "nb-ctx-fmt-code",
            I::Code,
            "notebookCtxCodeInline",
            "code",
        ))
        .child(fbtn("nb-ctx-fmt-link", I::Link, "notebookCtxLink", "link"))
}

pub(super) fn render_inline_shortcut_row(
    id: &'static str,
    ic: I,
    label: String,
    shortcut_mac: &'static str,
    chord: &'static str,
    on_press: impl Fn() + 'static,
) -> View {
    let apple_keys = nsh_core::prelude::try_apple_keys().unwrap_or(cfg!(target_os = "macos"));
    let cb = std::sync::Arc::new(on_press);
    let cb_key = std::sync::Arc::clone(&cb);
    on_key_with(
        chord,
        KeyOptions {
            when: When::Always,
            ..Default::default()
        },
        move |_| cb_key(),
    );
    let badge = format_shortcut_badge(shortcut_mac, apple_keys);
    ui_pressable(id, move || cb())
        .w_full()
        .min_h(px(32.0))
        .px(px(9.0))
        .py(px(5.0))
        .rounded(px(7.0))
        .bg(P::transparent())
        .hover(|s| s.bg(P::subtle()))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_row(9.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(tide_icon(ic, 14.5, P::ink2()))
                .child(
                    ui_txt(label, 13.0, FontWeight::NORMAL, P::ink())
                        .line_height(px(18.0))
                        .truncate(),
                ),
        )
        .child(
            view()
                .flex_shrink_0()
                .px(px(5.0))
                .py(px(1.5))
                .rounded(px(5.0))
                .bg(P::sheet_icon_bg())
                .border_1()
                .border_color(P::sheet_card_border())
                .child(
                    ui_txt(badge, 11.0, FontWeight::MEDIUM, P::ink3())
                        .font_family(F::MONO)
                        .line_height(px(12.0)),
                ),
        )
}

/// Anchored Quiet Precision v5.0 Tag Picker Popover for Desktop (`!is_touch &&
/// !is_compact_shell`). Provides auto-focused search/create input, CJK IME
/// safety, comma auto-commit, Backspace-removes-last-tag, live existing-tag
/// suggestions, and auto-commit on outside click (Esc discards cleanly).
pub(crate) fn render_desktop_tag_picker_popover(
    store: ClientStore,
    anchor: &ElementRef,
    note_id: Uuid,
) -> AnyElement {
    let nb = store.notebook;
    let composing = signal(false);
    let iref = element_ref();
    let _ = nb.take_pending_focus_block(NB_FOCUS_TAG_ADD);
    let mount_seq = nb
        .focus_block_req
        .with_untracked(|req| req.as_ref().map_or(0, |(_, s)| *s));
    let last_seen = std::rc::Rc::new(std::cell::Cell::new(mount_seq));
    let r_watch = iref;
    let last_seen_c = std::rc::Rc::clone(&last_seen);
    effect(move || {
        let hit = nb.focus_block_req.with(|req| {
            req.as_ref().is_some_and(|(id, seq)| {
                if *seq != last_seen_c.get() && id == NB_FOCUS_TAG_ADD {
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
    let r_post = iref;
    nsh_core::element::after_answer(move || r_post.focus());

    let tag_inp = input()
        .test_id("nb-tag-add-input")
        .element_ref(&iref)
        .auto_focus(true)
        .cursor(Cursor::Text)
        .submit_behavior(SubmitBehavior::Submit)
        .value(move || nb.tag_draft_input.get())
        .placeholder(store.tr("notebookTagInputPlaceholder"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(26.0))
        .text_size(px(13.0))
        .line_height(px(18.0))
        .text_color(P::ink())
        .bg(P::transparent())
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
        .on_selection_change(move |sel: &Selection| {
            nb.record_selection(NB_FOCUS_TAG_ADD, sel.start, sel.end);
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            open_field_context_menu(
                store,
                Some(note_id),
                NotebookTextFieldKind::TagDraft,
                NB_FOCUS_TAG_ADD,
                ev.page_position.x.0,
                ev.page_position.y.0,
            );
        })
        .on_change(move |val: &str| {
            if !composing.get_untracked() && val.contains([',', '，']) {
                notebook_api::add_tag_to_note(store, note_id, val);
                return;
            }
            nb.tag_draft_input.set(val.to_string());
        })
        .on_submit(move |val: &str| {
            if composing.get_untracked() {
                return;
            }
            iref.commit_composition();
            if val.trim().trim_start_matches('#').trim().is_empty() {
                nb.close_tag_editor();
            } else {
                notebook_api::add_tag_to_note(store, note_id, val);
            }
        })
        .on_key_press(move |key: &str| {
            if composing.get_untracked() {
                return;
            }
            if key == "Escape" {
                nb.close_tag_editor();
            } else if key == "Backspace" && nb.tag_draft_input.with_untracked(String::is_empty) {
                notebook_api::remove_last_tag_from_note(store, note_id);
            }
        });

    let input_bar = ui_row(6.0)
        .w_full()
        .h(px(32.0))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::accent_border())
        .items_center()
        .child(tide_icon(I::Hash, 13.0, P::accent()))
        .child(tag_inp);

    let list_body = dynamic(move || {
        let draft = nb.tag_draft_input.get();
        let _rev = nb.struct_rev.get();
        let q_clean = draft.trim().trim_start_matches('#').trim().to_lowercase();
        let applied: Vec<String> = nb.notes.with(|all| {
            all.iter()
                .find(|n| n.id == note_id)
                .map(|n| n.payload.tags.clone())
                .unwrap_or_default()
        });
        let known = nb.all_known_tags();
        let mut matching: Vec<String> = known
            .into_iter()
            .filter(|t| {
                if q_clean.is_empty() {
                    true
                } else {
                    t.trim_start_matches('#').to_lowercase().contains(&q_clean)
                }
            })
            .collect();
        // Surface unapplied tags first so opening "+ Add tag" lets users attach
        // a new tag in one click without accidentally toggling an existing one off.
        matching.sort_by_key(|t| applied.iter().any(|a| a.eq_ignore_ascii_case(t)));
        let normalized = notebook_api::normalize_tag_token(&draft);
        let exact_exists = normalized.as_ref().is_some_and(|norm| {
            matching.iter().any(|t| t.eq_ignore_ascii_case(norm))
                || applied.iter().any(|t| t.eq_ignore_ascii_case(norm))
        });

        let mut col = ui_col(2.0).w_full();
        if let Some(norm) = normalized
            && !exact_exists
        {
            let norm_add = norm.clone();
            col = col.child(
                ui_pressable("nb-tag-create-row", move || {
                    iref.commit_composition();
                    notebook_api::add_tag_to_note(store, note_id, &norm_add);
                })
                .key("nb-tag-create-row")
                .w_full()
                .min_h(px(30.0))
                .px(px(8.0))
                .py(px(5.0))
                .rounded(px(R::SM))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(P::subtle()))
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .child(tide_icon(I::Plus, 13.0, P::accent()))
                .child(
                    ui_txt(
                        store.tr_args("notebookTagCreateHint", &[("tag", &norm)]),
                        12.0,
                        FontWeight::MEDIUM,
                        P::ink(),
                    )
                    .line_height(px(17.0))
                    .truncate(),
                ),
            );
        }

        if !matching.is_empty() {
            col = col.child(
                view()
                    .key("nb-tag-existing-hdr")
                    .w_full()
                    .px(px(8.0))
                    .pt(px(4.0))
                    .pb(px(2.0))
                    .child(ui_txt(
                        store.tr("notebookTagExistingSection"),
                        11.0,
                        FontWeight::MEDIUM,
                        P::ink3(),
                    )),
            );
            for (idx, tag) in matching.into_iter().enumerate() {
                let is_on = applied.iter().any(|a| a.eq_ignore_ascii_case(&tag));
                let tag_key = format!("nb-tag-row-{}", tag.trim_start_matches('#'));
                let tag_toggle = tag.clone();
                let display = tag.trim_start_matches('#').to_string();
                let mut row = ui_pressable(&format!("nb-tag-opt-{idx}"), move || {
                    iref.commit_composition();
                    notebook_api::toggle_tag_on_note(store, note_id, &tag_toggle);
                })
                .key(tag_key)
                .w_full()
                .min_h(px(30.0))
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(R::SM))
                .cursor(Cursor::Pointer)
                .hover(|s| s.bg(P::subtle()))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .child(
                    ui_row(5.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(tide_icon(
                            I::Hash,
                            11.5,
                            if is_on { P::accent() } else { P::ink3() },
                        ))
                        .child(
                            ui_txt(
                                display,
                                12.0,
                                if is_on {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                if is_on { P::accent() } else { P::ink() },
                            )
                            .line_height(px(17.0))
                            .truncate(),
                        ),
                );
                if is_on {
                    row = row.child(tide_icon(I::Check, 13.0, P::accent()));
                }
                col = col.child(row);
            }
        } else if q_clean.is_empty() {
            col = col.child(
                view().w_full().px(px(8.0)).py(px(6.0)).child(
                    ui_txt(
                        store.tr("notebookTagEmptyHint"),
                        11.0,
                        FontWeight::NORMAL,
                        P::ink3(),
                    )
                    .line_height(px(16.0)),
                ),
            );
        }
        col
    });

    let card = ui_col(6.0)
        .test_id("nb-tag-picker-popover")
        .w(px(252.0))
        .max_h(px(296.0))
        .p(px(8.0))
        .rounded(px(R::MD))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::menu_border())
        .shadow_lg()
        .cursor(Cursor::Default)
        .child(input_bar)
        .child(
            scroll()
                .w_full()
                .max_h(px(220.0))
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .child(list_body),
        );

    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(6.0))
        .margin(Points(8.0))
        .on_press_outside(move |_: &Point<Points>| {
            // Keep the tag picker open when interacting with the tag input's own
            // right-click context menu (#056).
            if nb.context_menu.with_untracked(|cm| {
                matches!(
                    cm.as_ref().map(|c| &c.target),
                    Some(NotebookContextTarget::TextField {
                        field: NotebookTextFieldKind::TagDraft,
                        ..
                    })
                )
            }) {
                return;
            }
            iref.commit_composition();
            notebook_api::commit_tag_draft_and_close(store, note_id);
        })
        .on_cancel(move |_: &()| {
            nb.close_tag_editor();
        })
        .child(card)
        .into_element()
}

/// Builds the Quiet Precision v5.0 grouped Desktop dropdown menu for the editor
/// top-right `⋯` button (never a dimmed mobile bottom sheet!).
pub(super) fn build_desktop_note_more_spec(
    store: ClientStore,
    note_id: Uuid,
    close: impl Fn() + Copy + 'static,
) -> Option<ContextMenuSpec> {
    let nb = store.notebook;
    let note = nb.find_any_note(note_id)?;
    let trashed = note.is_trashed();
    let locked_hidden = note.is_locked_hidden();
    let title = if note.payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        note.payload.title.clone()
    };
    let sub = note_scope_subtitle(store, &note);

    let mut spec = ContextMenuSpec::new("nb-more-popover", 248.0).header(ContextMenuHeader {
        thumb: None,
        icon: Some((I::FileText, SheetBadgeTone::Accent)),
        title,
        subtitle: Some(sub),
    });

    let is_owner = store
        .current_user_id
        .get_untracked()
        .is_none_or(|me| me == note.owner_id);

    if trashed {
        if !is_owner {
            return None;
        }
        spec = spec
            .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
                "nb-sh-restore",
                I::RotateCcw,
                store.tr("notebookActionRestore"),
                move || {
                    close();
                    notebook_api::restore_note_from_trash(store, note_id);
                },
            )]))
            .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
                "nb-sh-destroy",
                I::Trash,
                store.tr("notebookActionDestroy"),
                move || {
                    close();
                    store
                        .overlay
                        .set(Some(Ov::ConfirmDestroyNotebookNote(note_id)));
                },
            )]));
        return Some(spec);
    }

    let scope_cur = note.scope.clone();
    let ch_cur = note.channel_id;
    let mut organize_rows = vec![
        ContextMenuRow::action(
            "nb-sh-pin",
            if note.is_pinned { I::PinOff } else { I::Pin },
            store.tr(if note.is_pinned {
                "notebookActionUnpin"
            } else {
                "notebookActionPin"
            }),
            move || {
                notebook_api::toggle_note_pin(store, note_id);
                close();
            },
        )
        .with_selected(note.is_pinned),
        ContextMenuRow::action(
            "nb-sh-star",
            I::Star,
            store.tr(if note.is_starred {
                "notebookActionUnstar"
            } else {
                "notebookActionStar"
            }),
            move || {
                notebook_api::toggle_note_star(store, note_id);
                close();
            },
        )
        .with_selected(note.is_starred),
    ];

    let is_owner = store
        .current_user_id
        .get_untracked()
        .is_none_or(|me| me == note.owner_id);
    if !note.is_locked {
        if is_owner {
            organize_rows.push(ContextMenuRow::action(
                "nb-sh-lock-on",
                I::Lock,
                store.tr("notebookActionLockOn"),
                move || {
                    notebook_api::toggle_note_lock(store, note_id);
                    close();
                },
            ));
        }
    } else if !locked_hidden {
        organize_rows.push(ContextMenuRow::action(
            "nb-sh-relock",
            I::Lock,
            store.tr("notebookActionRelock"),
            move || {
                notebook_api::relock_single_note(store, note_id);
                close();
            },
        ));
        if is_owner {
            organize_rows.push(ContextMenuRow::action(
                "nb-sh-lock-off",
                I::Unlock,
                store.tr("notebookActionLockOff"),
                move || {
                    notebook_api::toggle_note_lock(store, note_id);
                    close();
                },
            ));
        }
    }

    organize_rows.push(ContextMenuRow::action(
        "nb-sh-move-folder",
        I::Folder,
        store.tr("notebookActionMoveToFolder"),
        move || {
            close();
            store.overlay.set(Some(Ov::NotebookMoveToFolder(note_id)));
        },
    ));
    if !locked_hidden && is_owner {
        organize_rows.push(ContextMenuRow::action(
            "nb-sh-share",
            I::Share,
            store.tr("notebookShareTitle"),
            move || {
                close();
                nb.share_selected_scope.set(scope_cur.clone());
                nb.share_selected_channel_id
                    .set(ch_cur.or_else(|| Some(store.active_channel_id.get_untracked())));
                nb.share_send_card.set(true);
                store.overlay.set(Some(Ov::NotebookShare(note_id)));
            },
        ));
    }
    spec = spec.group(ContextMenuGroup::unnamed(organize_rows));

    if !locked_hidden {
        let is_source = nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource;
        spec = spec.group(ContextMenuGroup::unnamed(vec![
            ContextMenuRow::action(
                "nb-sh-mode-toggle",
                if is_source { I::FileText } else { I::Code },
                store.tr(if is_source {
                    "notebookModeRich"
                } else {
                    "notebookModeSource"
                }),
                move || {
                    close();
                    if is_source {
                        notebook_api::set_notebook_editor_mode(
                            store,
                            note_id,
                            NotebookEditorMode::RichBlocks,
                        );
                    } else {
                        nb.mobile_editing.set(true);
                        notebook_api::set_notebook_editor_mode(
                            store,
                            note_id,
                            NotebookEditorMode::MarkdownSource,
                        );
                    }
                },
            ),
            ContextMenuRow::action(
                "nb-sh-export",
                I::Download,
                store.tr("notebookActionExportMd"),
                move || {
                    close();
                    notebook_api::export_note_markdown(store, note_id);
                },
            ),
            ContextMenuRow::action(
                "nb-sh-import-md",
                I::Upload,
                store.tr("notebookActionImportMd"),
                move || {
                    close();
                    store.notebook.mobile_active_folder_id.set(None);
                    notebook_api::pick_and_import_markdown_file(store);
                },
            ),
        ]));
    }

    spec = spec.group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
        "nb-sh-security",
        I::Shield,
        store.tr("notebookSecurityTitle"),
        move || {
            close();
            store.overlay.set(Some(Ov::NotebookSecurity));
        },
    )]));
    if is_owner {
        spec = spec.group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
            "nb-sh-trash",
            I::Trash,
            store.tr("notebookActionMoveTrash"),
            move || {
                close();
                store
                    .overlay
                    .set(Some(Ov::ConfirmTrashNotebookNote(note_id)));
            },
        )]));
    }

    Some(spec)
}

/// Anchored Desktop `⋯` overflow menu for the Notebook Editor top bar.
pub(crate) fn render_desktop_note_more_menu(
    store: ClientStore,
    anchor: &ElementRef,
    note_id: Uuid,
) -> AnyElement {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let close = move || nb.more_popover_open.set(false);
    let Some(spec) = build_desktop_note_more_spec(store, note_id, close) else {
        nsh_core::element::after_answer(close);
        return view().into_element();
    };
    let card = oarchat_context_menu_card(spec.bounded_height(), vp.reduce_motion, false);
    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(Points(6.0))
        .margin(Points(10.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| close())
        .child(card)
        .into_element()
}

/// Builds the compact Quiet Precision Desktop dropdown menu for `+ 新建`.
pub(super) fn build_desktop_new_note_spec(
    store: ClientStore,
    close: impl Fn() + Copy + 'static,
) -> ContextMenuSpec {
    ContextMenuSpec::new("nb-new-template-popover", 238.0)
        .header(ContextMenuHeader {
            thumb: None,
            icon: Some((I::BookOpen, SheetBadgeTone::Accent)),
            title: store.tr("notebookNewTemplateTitle"),
            subtitle: None,
        })
        .group(ContextMenuGroup::unnamed(vec![
            ContextMenuRow::action(
                "nb-tpl-blank",
                I::FileText,
                store.tr("notebookTemplateBlank"),
                move || {
                    close();
                    store.notebook.mobile_active_folder_id.set(None);
                    notebook_api::create_encrypted_note(store, "blank");
                },
            ),
            ContextMenuRow::action(
                "nb-tpl-meeting",
                I::Users,
                store.tr("notebookTemplateMeeting"),
                move || {
                    close();
                    store.notebook.mobile_active_folder_id.set(None);
                    notebook_api::create_encrypted_note(store, "meeting");
                },
            ),
            ContextMenuRow::action(
                "nb-tpl-secret",
                I::Lock,
                store.tr("notebookTemplateSecret"),
                move || {
                    close();
                    store.notebook.mobile_active_folder_id.set(None);
                    notebook_api::create_encrypted_note(store, "secret");
                },
            ),
        ]))
        .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
            "nb-tpl-import-md",
            I::Upload,
            store.tr("notebookActionImportMd"),
            move || {
                close();
                store.notebook.mobile_active_folder_id.set(None);
                notebook_api::pick_and_import_markdown_file(store);
            },
        )]))
}

/// Anchored Quiet Precision v5.0 desktop folder picker opened right beneath
/// the Editor Topbar folder breadcrumb (zero dimmed scrim, outside-click and
/// Escape dismissal, live-reactive folder colors, true nested indentation,
/// tabular note counts, and inline `+ New Folder & Move Here…`).
pub(crate) fn render_desktop_note_folder_picker_popover(
    store: ClientStore,
    note_id: Uuid,
    anchor: &ElementRef,
) -> AnyElement {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let close = move || nb.folder_picker_popover_open.set(false);
    let card = dynamic(move || {
        let _ = nb.struct_rev.get();
        let _ = nb.notes_len_memo.get();
        let folders = nb.folders.get();
        let counts = nb.folder_counts_memo.get();
        let current_folder = nb.find_any_note(note_id).and_then(|n| n.folder_id);
        let ordered = NotebookClientState::ordered_folders_with_depth(&folders);

        let mut rows = vec![
            ContextMenuRow::action(
                "nb-fp-unfiled",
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
            let fcol = folder_color_adaptive(f.payload.color);
            let cnt = counts.get(&fid).copied().unwrap_or(0);
            let mut row = ContextMenuRow::action(
                format!("nb-fp-folder-{fid}"),
                I::Folder,
                f.payload.name,
                move || {
                    close();
                    notebook_api::move_note_to_folder(store, note_id, Some(fid));
                },
            )
            .with_icon_color(fcol)
            .with_indent((depth as f32) * 14.0)
            .with_selected(current_folder == Some(fid));
            if cnt > 0 {
                row = row.with_trailing(cnt.to_string());
            }
            rows.push(row);
        }

        let spec = ContextMenuSpec::new("nb-ed-folder-popover", 264.0)
            .header(ContextMenuHeader {
                thumb: None,
                icon: Some((I::Folder, SheetBadgeTone::Accent)),
                title: store.tr("notebookFolderMoveTitle"),
                subtitle: Some(store.tr("notebookE2eePill")),
            })
            .group(ContextMenuGroup::unnamed(rows))
            .group(ContextMenuGroup::unnamed(vec![
                ContextMenuRow::action(
                    "nb-fp-create-new",
                    I::Plus,
                    store.tr("notebookFolderMoveNewBtn"),
                    move || {
                        close();
                        open_folder_editor_overlay(store, None, None, Some(note_id));
                    },
                )
                .with_icon_color(P::accent()),
            ]))
            .bounded_height();

        oarchat_context_menu_card(spec, vp.reduce_motion, false)
    });
    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(6.0))
        .margin(Points(10.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| close())
        .child(card)
        .into_element()
}

/// Anchored Desktop `+ 新建` dropdown menu card (zero full-screen dim backdrop).
pub(crate) fn render_desktop_new_note_menu(store: ClientStore, anchor: &ElementRef) -> AnyElement {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let close = move || nb.new_note_popover_open.set(false);
    let spec = build_desktop_new_note_spec(store, close);
    let card = oarchat_context_menu_card(spec.bounded_height(), vp.reduce_motion, false);
    overlay()
        .anchor(anchor)
        .placement(Placement::Bottom)
        .align(Align::End)
        .offset(Points(6.0))
        .margin(Points(10.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| close())
        .child(card)
        .into_element()
}

pub(super) fn render_desktop_context_overlay(
    store: ClientStore,
    ctx: NotebookContextMenuState,
) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let close = move || nb.close_context_menu();

    let Some(spec) = build_desktop_context_spec(store, &ctx, close) else {
        nsh_core::element::after_answer(move || nb.close_context_menu());
        return view();
    };
    let card = oarchat_context_menu_card(spec.bounded_height(), vp.reduce_motion, false);
    let (ax, ay) = (ctx.client_x, ctx.client_y);
    overlay()
        .anchor_point(move || point(Points(ax), Points(ay)))
        .placement(Placement::Bottom)
        .align(Align::Start)
        .offset(Points(2.0))
        .margin(Points(10.0))
        .on_press_outside(move |_: &Point<Points>| close())
        .on_cancel(move |_: &()| close())
        .child(card)
        .into_element()
        .into_view_or_wrap()
}

trait IntoViewOrWrap {
    fn into_view_or_wrap(self) -> View;
}
impl IntoViewOrWrap for AnyElement {
    fn into_view_or_wrap(self) -> View {
        view().child(self)
    }
}

pub(crate) fn build_desktop_context_spec(
    store: ClientStore,
    ctx: &NotebookContextMenuState,
    close: impl Fn() + Copy + 'static,
) -> Option<ContextMenuSpec> {
    let nb = store.notebook;
    match &ctx.target {
        NotebookContextTarget::Block {
            note_id,
            block_id,
            selection_start,
            selection_end,
            selected_text,
        } => {
            let nid = *note_id;
            let note = nb.find_any_note(nid)?;
            let idx = note
                .payload
                .blocks
                .iter()
                .position(|b| b.id() == block_id)?;
            let block = note.payload.blocks[idx].clone();
            let total = note.payload.blocks.len();
            let editable = !note.is_trashed() && !note.is_locked_hidden();
            let has_selection = *selection_end > *selection_start && !selected_text.is_empty();
            let block_text = notebook_api::block_plain_text(&block).unwrap_or_default();
            let has_text = !block_text.trim().is_empty();
            let ss = *selection_start;
            let se = *selection_end;

            if has_selection && editable {
                // Scenario 2: Text Selection Right-Click Menu
                let top = ui_col(0.0)
                    .w_full()
                    .child(render_desktop_format_strip(
                        store,
                        nid,
                        block_id.clone(),
                        ss,
                        se,
                        close,
                    ))
                    .child(render_clipboard_quick_bar(
                        store,
                        true,
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::cut_block_or_selection(store, nid, &bid, ss, se);
                                close();
                            }
                        },
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::copy_block_or_selection(
                                    store, nid, &bid, ss, se, false,
                                );
                                close();
                            }
                        },
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::paste_clipboard_into_block(
                                    store, nid, &bid, ss, se, false,
                                );
                                close();
                            }
                        },
                    ));
                let bid_md = block_id.clone();
                let quote_txt = selected_text.clone();
                let spec = ContextMenuSpec::new("nb-ctx-selection-menu", 244.0)
                    .top_slot(top)
                    .group(ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::action(
                            "nb-ctx-copy-md",
                            I::Code,
                            store.tr("notebookCtxCopyMarkdown"),
                            move || {
                                notebook_api::copy_block_or_selection(
                                    store, nid, &bid_md, ss, se, true,
                                );
                                close();
                            },
                        )
                        .with_shortcut("\u{21E7}\u{2318}C"),
                        ContextMenuRow::action(
                            "nb-ctx-quote-channel",
                            I::Chat,
                            store.tr("notebookCtxQuoteToChannel"),
                            move || {
                                notebook_api::quote_text_to_channel_draft(store, quote_txt.clone());
                                close();
                            },
                        ),
                    ]));
                return Some(spec);
            }

            // Scenario 1: Block Right-Click Menu (including empty paragraph fix)
            let convertible = !matches!(
                block,
                NoteBlock::Images { .. } | NoteBlock::Divider { .. } | NoteBlock::Unknown(_)
            );
            let active_kind = notebook_api::block_kind_tag(&block);
            let mut top = ui_col(0.0).w_full();
            if editable && convertible {
                top = top
                    .child(render_clipboard_quick_bar(
                        store,
                        has_text,
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::cut_block_or_selection(store, nid, &bid, ss, se);
                                close();
                            }
                        },
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::copy_block_or_selection(
                                    store, nid, &bid, ss, se, false,
                                );
                                close();
                            }
                        },
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::paste_clipboard_into_block(
                                    store, nid, &bid, ss, se, false,
                                );
                                close();
                            }
                        },
                    ))
                    .child(render_inline_shortcut_row(
                        "nb-ctx-paste-plain",
                        I::FileText,
                        store.tr("notebookCtxPastePlain"),
                        "\u{21E7}\u{2318}V",
                        "mod+shift+v",
                        {
                            let bid = block_id.clone();
                            move || {
                                notebook_api::paste_clipboard_into_block(
                                    store, nid, &bid, ss, se, true,
                                );
                                close();
                            }
                        },
                    ))
                    .child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(4.0))
                            .child(view().w_full().h(px(1.0)).bg(P::sheet_divider())),
                    )
                    .child(
                        view().w_full().px(px(9.0)).pt(px(2.0)).pb(px(2.0)).child(
                            ui_txt(
                                store.tr("notebookCtxTurnInto"),
                                11.0,
                                FontWeight::SEMIBOLD,
                                P::ink3(),
                            )
                            .line_height(px(14.0)),
                        ),
                    )
                    .child(render_turn_into_grid(
                        store,
                        nid,
                        block_id.clone(),
                        active_kind,
                        false,
                        close,
                    ))
                    .child(
                        view()
                            .w_full()
                            .px(px(8.0))
                            .py(px(4.0))
                            .child(view().w_full().h(px(1.0)).bg(P::sheet_divider())),
                    );
            } else if has_text {
                let bid_cp = block_id.clone();
                let spec = ContextMenuSpec::new("nb-ctx-block-menu", 224.0).group(
                    ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::action(
                            "nb-ctx-copy-ro",
                            I::Copy,
                            store.tr("notebookCtxCopy"),
                            move || {
                                notebook_api::copy_block_or_selection(
                                    store, nid, &bid_cp, 0, 0, false,
                                );
                                close();
                            },
                        )
                        .with_shortcut("\u{2318}C"),
                    ]),
                );
                return Some(spec);
            } else if !editable {
                // Read-only/trashed Divider or empty block has zero actions; never show an empty card.
                return None;
            }

            let mut spec = ContextMenuSpec::new("nb-ctx-block-menu", 244.0).top_slot(top);
            if editable {
                let bid_dup = block_id.clone();
                let bid_ins = block_id.clone();
                let bid_up = block_id.clone();
                let bid_dn = block_id.clone();
                let bid_del = block_id.clone();
                let can_up = idx > 0;
                let can_dn = idx + 1 < total;
                spec = spec
                    .group(ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::action(
                            "nb-ctx-dup-block",
                            I::Copy,
                            store.tr("notebookCtxDuplicateBlock"),
                            move || {
                                notebook_api::duplicate_block(store, nid, &bid_dup);
                                close();
                            },
                        )
                        .with_shortcut("\u{2318}D"),
                        ContextMenuRow::action(
                            "nb-ctx-insert-below",
                            I::Plus,
                            store.tr("notebookCtxInsertParagraphBelow"),
                            move || {
                                notebook_api::insert_paragraph_after_block(store, nid, &bid_ins);
                                close();
                            },
                        ),
                        ContextMenuRow::action(
                            "nb-ctx-move-up",
                            I::ChevronUp,
                            store.tr("notebookCtxMoveUp"),
                            move || {
                                if can_up {
                                    notebook_api::move_block(store, nid, &bid_up, -1);
                                }
                                close();
                            },
                        )
                        .with_disabled(!can_up),
                        ContextMenuRow::action(
                            "nb-ctx-move-down",
                            I::ChevronDown,
                            store.tr("notebookCtxMoveDown"),
                            move || {
                                if can_dn {
                                    notebook_api::move_block(store, nid, &bid_dn, 1);
                                }
                                close();
                            },
                        )
                        .with_disabled(!can_dn),
                    ]))
                    .group(ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::danger(
                            "nb-ctx-delete-block",
                            I::Trash,
                            store.tr("notebookCtxDeleteBlock"),
                            move || {
                                close();
                                let is_empty_text = notebook_api::block_plain_text(&block)
                                    .is_some_and(|s| s.trim().is_empty());
                                if is_empty_text {
                                    notebook_api::remove_block_from_note(store, nid, &bid_del);
                                    store.show_toast(
                                        store.tr("notebookCtxDeletedBlockToast"),
                                        oarchat_theme::OpsToastTone::Info,
                                    );
                                } else {
                                    store.overlay.set(Some(
                                        crate::state::ActiveOverlay::ConfirmDeleteNotebookBlock {
                                            note_id: nid,
                                            block_id: bid_del.clone(),
                                        },
                                    ));
                                }
                            },
                        )
                        .with_shortcut("\u{232B}"),
                    ]));
            }
            Some(spec)
        }

        // Scenario 3: Note List Card Right-Click Menu
        NotebookContextTarget::NoteCard { note_id } => {
            let nid = *note_id;
            let note = nb.find_any_note(nid)?;
            let title = if note.payload.title.trim().is_empty() {
                store.tr("notebookUntitled")
            } else {
                note.payload.title.clone()
            };
            let sub = note_scope_subtitle(store, &note);
            let mut spec =
                ContextMenuSpec::new("nb-ctx-card-menu", 244.0).header(ContextMenuHeader {
                    thumb: None,
                    icon: Some((I::FileText, SheetBadgeTone::Accent)),
                    title,
                    subtitle: Some(sub),
                });
            let is_owner = store
                .current_user_id
                .get_untracked()
                .is_none_or(|me| me == note.owner_id);
            if note.is_trashed() {
                if !is_owner {
                    return None;
                }
                spec = spec
                    .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::action(
                        "nb-ctx-card-restore",
                        I::RotateCcw,
                        store.tr("notebookActionRestore"),
                        move || {
                            notebook_api::restore_note_from_trash(store, nid);
                            close();
                        },
                    )]))
                    .group(ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::danger(
                            "nb-ctx-card-destroy",
                            I::Trash,
                            store.tr("notebookActionDestroy"),
                            move || {
                                close();
                                store.overlay.set(Some(Ov::ConfirmDestroyNotebookNote(nid)));
                            },
                        )
                        .with_shortcut("\u{232B}"),
                    ]));
            } else {
                let locked_hidden = note.is_locked_hidden();
                let mut g1 = vec![
                    ContextMenuRow::action(
                        "nb-ctx-card-pin",
                        if note.is_pinned { I::PinOff } else { I::Pin },
                        store.tr(if note.is_pinned {
                            "notebookActionUnpin"
                        } else {
                            "notebookActionPin"
                        }),
                        move || {
                            notebook_api::toggle_note_pin(store, nid);
                            close();
                        },
                    )
                    .with_shortcut("P"),
                    ContextMenuRow::action(
                        "nb-ctx-card-star",
                        I::Star,
                        store.tr(if note.is_starred {
                            "notebookActionUnstar"
                        } else {
                            "notebookActionStar"
                        }),
                        move || {
                            notebook_api::toggle_note_star(store, nid);
                            close();
                        },
                    ),
                ];
                let is_owner = store
                    .current_user_id
                    .get_untracked()
                    .is_none_or(|me| me == note.owner_id);
                if !locked_hidden && is_owner {
                    g1.push(ContextMenuRow::action(
                        "nb-ctx-card-lock",
                        if note.is_locked { I::Unlock } else { I::Lock },
                        store.tr(if note.is_locked {
                            "notebookActionUnlockNote"
                        } else {
                            "notebookActionLockNote"
                        }),
                        move || {
                            notebook_api::toggle_note_lock(store, nid);
                            close();
                        },
                    ));
                }
                let scope_cur = note.scope.clone();
                let ch_cur = note.channel_id;
                let mut g2 = vec![ContextMenuRow::action(
                    "nb-ctx-card-move-folder",
                    I::Folder,
                    store.tr("notebookActionMoveToFolder"),
                    move || {
                        close();
                        store.overlay.set(Some(Ov::NotebookMoveToFolder(nid)));
                    },
                )];
                if !locked_hidden && is_owner {
                    g2.push(ContextMenuRow::action(
                        "nb-ctx-card-share",
                        I::Share,
                        store.tr("notebookShareTitle"),
                        move || {
                            close();
                            nb.share_selected_scope.set(scope_cur.clone());
                            nb.share_selected_channel_id.set(
                                ch_cur.or_else(|| Some(store.active_channel_id.get_untracked())),
                            );
                            nb.share_send_card.set(true);
                            store.overlay.set(Some(Ov::NotebookShare(nid)));
                        },
                    ));
                }
                if !locked_hidden {
                    g2.push(ContextMenuRow::action(
                        "nb-ctx-card-copy-md",
                        I::Code,
                        store.tr("notebookCtxCopyNoteMarkdown"),
                        move || {
                            notebook_api::copy_note_as_markdown(store, nid);
                            close();
                        },
                    ));
                    g2.push(ContextMenuRow::action(
                        "nb-ctx-card-export",
                        I::Download,
                        store.tr("notebookActionExportMd"),
                        move || {
                            close();
                            notebook_api::export_note_markdown(store, nid);
                        },
                    ));
                }
                spec = spec
                    .group(ContextMenuGroup::unnamed(g1))
                    .group(ContextMenuGroup::unnamed(g2));
                if is_owner {
                    spec = spec.group(ContextMenuGroup::unnamed(vec![
                        ContextMenuRow::danger(
                            "nb-ctx-card-trash",
                            I::Trash,
                            store.tr("notebookActionMoveTrash"),
                            move || {
                                close();
                                store.overlay.set(Some(Ov::ConfirmTrashNotebookNote(nid)));
                            },
                        )
                        .with_shortcut("\u{232B}"),
                    ]));
                }
            }
            Some(spec)
        }

        // Scenario 3b: Desktop Folder Right-Click / `⋯` Menu
        NotebookContextTarget::Folder { folder_id } => {
            let fid = *folder_id;
            let folder = nb.find_folder_untracked(fid)?;
            let all_folders = nb.folders.get_untracked();
            let depth = NotebookClientState::folder_depth_in(&all_folders, fid);
            let note_cnt = nb.notes.with_untracked(|ns| {
                NotebookClientState::folder_note_count_in(&all_folders, ns, fid, true)
            });

            let mut main_rows = vec![ContextMenuRow::action(
                "nb-ctx-folder-new-note",
                I::Plus,
                store.tr("notebookActionNewNoteInFolder"),
                move || {
                    close();
                    notebook_api::flush_markdown_source_if_active(
                        store,
                        nb.active_note_id.get_untracked(),
                    );
                    // Clear any stale mobile folder drill-in ID so desktop folder
                    // right-click creates the note inside `fid` (#058).
                    nb.mobile_active_folder_id.set(None);
                    nb.scope_filter.set(NotebookScopeFilter::Folder(fid));
                    nb.tag_filter.set(None);
                    notebook_api::create_encrypted_note(store, "blank");
                },
            )];
            if depth + 1 < NOTEBOOK_FOLDER_MAX_DEPTH {
                main_rows.push(ContextMenuRow::action(
                    "nb-ctx-folder-new-sub",
                    I::Folder,
                    store.tr("notebookActionNewSubfolder"),
                    move || {
                        close();
                        open_folder_editor_overlay(store, None, Some(fid), None);
                    },
                ));
            }
            main_rows.push(ContextMenuRow::action(
                "nb-ctx-folder-edit",
                I::Edit,
                store.tr("notebookActionEditFolder"),
                move || {
                    close();
                    open_folder_editor_overlay(store, Some(fid), folder.parent_folder_id, None);
                },
            ));

            let spec = ContextMenuSpec::new("nb-ctx-folder-menu", 224.0)
                .header(ContextMenuHeader {
                    thumb: None,
                    icon: Some((I::Folder, SheetBadgeTone::Accent)),
                    title: folder.payload.name,
                    subtitle: Some(store.tr_args(
                        "notebookFolderDirectNotes",
                        &[("count", &note_cnt.to_string())],
                    )),
                })
                .group(ContextMenuGroup::unnamed(main_rows))
                .group(ContextMenuGroup::unnamed(vec![ContextMenuRow::danger(
                    "nb-ctx-folder-delete",
                    I::Trash,
                    store.tr("notebookActionDeleteFolder"),
                    move || {
                        close();
                        store
                            .overlay
                            .set(Some(Ov::ConfirmDeleteNotebookFolder(fid)));
                    },
                )]));
            Some(spec)
        }

        // Scenario 4: Encrypted Image Tile Right-Click Menu
        NotebookContextTarget::Image {
            note_id,
            block_id,
            image_id,
            image_index,
        } => {
            let nid = *note_id;
            let note = nb.find_any_note(nid)?;
            let editable = !note.is_trashed() && !note.is_locked_hidden();
            let (layout, items) = note.payload.blocks.iter().find_map(|b| {
                if let NoteBlock::Images { id, layout, items } = b
                    && id == block_id
                {
                    Some((layout.clone(), items.clone()))
                } else {
                    None
                }
            })?;
            let idx = items
                .iter()
                .position(|im| im.id == *image_id)
                .unwrap_or((*image_index).min(items.len().saturating_sub(1)));
            let item = items.get(idx)?.clone();
            let title = if item.caption.trim().is_empty() {
                store.tr("notebookInsertImage")
            } else {
                item.caption.clone()
            };
            let items_lb = items.clone();
            let item_save = item.clone();
            let cap_copy = item.caption.clone();
            let mut rows = vec![
                ContextMenuRow::action(
                    "nb-ctx-img-preview",
                    I::Maximize2,
                    store.tr("notebookCtxFullscreenPreview"),
                    move || {
                        close();
                        notebook_api::open_notebook_image_lightbox(store, &items_lb, idx);
                    },
                )
                .with_shortcut("Space"),
            ];
            if editable && items.len() > 1 {
                let bid = block_id.clone();
                let is_cols2 = layout == "cols-2";
                rows.push(ContextMenuRow::action(
                    "nb-ctx-img-layout",
                    I::Columns,
                    store.tr(if is_cols2 {
                        "notebookCtxToggleSingle"
                    } else {
                        "notebookCtxToggleCols2"
                    }),
                    move || {
                        notebook_api::toggle_image_block_layout(store, nid, &bid);
                        close();
                    },
                ));
            }
            rows.push(ContextMenuRow::action(
                "nb-ctx-img-save",
                I::Download,
                store.tr("notebookCtxSaveImageDesktop"),
                move || {
                    close();
                    notebook_api::save_notebook_image_to_device(store, item_save.clone());
                },
            ));
            rows.push(
                ContextMenuRow::action(
                    "nb-ctx-img-copy-cap",
                    I::Copy,
                    store.tr("notebookCtxCopyCaption"),
                    move || {
                        if !cap_copy.trim().is_empty() {
                            store.copy_text_with_toast(
                                cap_copy.clone(),
                                store.tr("copiedShortLabel"),
                            );
                        }
                        close();
                    },
                )
                .with_shortcut("\u{2318}C")
                .with_disabled(item.caption.trim().is_empty()),
            );

            let mut spec = ContextMenuSpec::new("nb-ctx-image-menu", 244.0)
                .header(ContextMenuHeader {
                    thumb: None,
                    icon: Some((I::Image, SheetBadgeTone::Accent)),
                    title,
                    subtitle: Some(store.tr("notebookImageExifNotice")),
                })
                .group(ContextMenuGroup::unnamed(rows));
            if editable {
                let bid = block_id.clone();
                let iid = item.id.clone();
                spec = spec.group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::danger(
                        "nb-ctx-img-remove",
                        I::Trash,
                        store.tr("notebookCtxRemoveImage"),
                        move || {
                            close();
                            store.overlay.set(Some(
                                crate::state::ActiveOverlay::ConfirmDeleteNotebookImage {
                                    note_id: nid,
                                    block_id: bid.clone(),
                                    image_id: iid.clone(),
                                },
                            ));
                        },
                    )
                    .with_shortcut("\u{232B}"),
                ]));
            }
            Some(spec)
        }

        // Scenario 5: Empty Document Canvas Right-Click Menu
        NotebookContextTarget::Canvas { note_id } => {
            let nid = *note_id;
            let note = nb.find_any_note(nid)?;
            let editable = !note.is_trashed() && !note.is_locked_hidden();
            let mut spec = ContextMenuSpec::new("nb-ctx-canvas-menu", 244.0);
            if editable {
                spec = spec.group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::action(
                        "nb-ctx-canvas-paste",
                        I::Clipboard,
                        store.tr("notebookCtxPasteHere"),
                        move || {
                            notebook_api::paste_clipboard_at_canvas_end(store, nid);
                            close();
                        },
                    )
                    .with_shortcut("\u{2318}V"),
                    ContextMenuRow::action(
                        "nb-ctx-canvas-para",
                        I::Plus,
                        store.tr("notebookInsertParagraph"),
                        move || {
                            notebook_api::focus_or_append_trailing_paragraph(store, nid);
                            close();
                        },
                    ),
                    ContextMenuRow::action(
                        "nb-ctx-canvas-image",
                        I::Image,
                        store.tr("notebookCtxInsertImage"),
                        move || {
                            close();
                            notebook_api::pick_and_insert_encrypted_images(store, nid);
                        },
                    ),
                ]));
            }
            spec = spec.group(ContextMenuGroup::unnamed(vec![
                ContextMenuRow::action(
                    "nb-ctx-canvas-copy-md",
                    I::Code,
                    store.tr("notebookCtxCopyNoteMarkdown"),
                    move || {
                        notebook_api::copy_note_as_markdown(store, nid);
                        close();
                    },
                ),
                ContextMenuRow::action(
                    "nb-ctx-canvas-lock",
                    I::Lock,
                    store.tr("notebookCtxLockNow"),
                    move || {
                        close();
                        notebook_api::lock_vault_now(store);
                    },
                )
                .with_shortcut("\u{2325}\u{2318}L"),
            ]));
            Some(spec)
        }

        // Auxiliary Text Fields (Title / Markdown Source / Search / Tag Draft)
        NotebookContextTarget::TextField {
            note_id,
            field,
            selection_start,
            selection_end,
            ..
        } => {
            let nid = *note_id;
            let fld = *field;
            let ss = *selection_start;
            let se = *selection_end;
            let full = notebook_api::read_text_field_value(store, nid, fld);
            let has_text = !full.is_empty();
            let top = render_clipboard_quick_bar(
                store,
                has_text,
                move || {
                    notebook_api::cut_text_field(store, nid, fld, ss, se);
                    close();
                },
                move || {
                    notebook_api::copy_text_field(store, nid, fld, ss, se);
                    close();
                },
                move || {
                    notebook_api::paste_text_field(store, nid, fld, ss, se, false);
                    close();
                },
            );
            let mut spec = ContextMenuSpec::new("nb-ctx-field-menu", 224.0)
                .top_slot(top)
                .group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::action(
                        "nb-ctx-field-paste-plain",
                        I::FileText,
                        store.tr("notebookCtxPastePlain"),
                        move || {
                            notebook_api::paste_text_field(store, nid, fld, ss, se, true);
                            close();
                        },
                    )
                    .with_shortcut("\u{21E7}\u{2318}V"),
                ]));
            // Only offer direct unconfirmed "Clear" on transient inputs
            // (Search / TagDraft / QuickTodo); never silently wipe whole-note
            // MarkdownSource or Title content without confirmation (#021).
            let allow_direct_clear = matches!(
                fld,
                NotebookTextFieldKind::Search
                    | NotebookTextFieldKind::TagDraft
                    | NotebookTextFieldKind::QuickTodo
            );
            if allow_direct_clear {
                spec = spec.group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::action(
                        "nb-ctx-field-clear",
                        I::Trash,
                        store.tr("notebookCtxClear"),
                        move || {
                            notebook_api::clear_text_field(store, nid, fld);
                            close();
                        },
                    )
                    .with_disabled(!has_text),
                ]));
            }
            Some(spec)
        }
    }
}

/// Full-Screen Encrypted Image Lightbox action menu:
/// - **Mobile (`is_mobile`)**: `SheetSurfaceTone::Obsidian` dark frosted bottom sheet
///   (zero blinding white flash over dark photography).
/// - **Desktop (`!is_mobile`)**: Obsidian dark floating context menu card.
pub(crate) fn render_lightbox_image_menu(
    store: ClientStore,
    item: NoteImageItem,
    is_mobile: bool,
    menu_pos: Signal<Option<(f32, f32)>>,
    close_lightbox: impl Fn() + Copy + 'static,
) -> View {
    let vp = store.viewport.get_untracked();
    let close_menu = move || menu_pos.set(None);
    let owner = notebook_api::find_owner_for_image(store, &item.id);
    let title = if item.caption.trim().is_empty() {
        store.tr("notebookInsertImage")
    } else {
        item.caption.clone()
    };
    let size_sub = format!(
        "{} · {}",
        oarchat_i18n::formatters::format_bytes(item.size_bytes),
        store.tr("notebookImageExifNotice")
    );
    let item_save = item.clone();
    let cap_copy = item.caption.clone();
    let cap_empty = item.caption.trim().is_empty();
    let img_id_rm = item.id.clone();

    if is_mobile {
        let mut spec =
            BottomSheetSpec::obsidian("nb-lb-obsidian-sheet").header(SheetHeader::with_icon(
                I::Image,
                SheetBadgeTone::Neutral,
                title,
                Some(size_sub),
                Some("nb-lb-obsidian-close".to_string()),
                store.tr("close"),
            ));
        spec = spec.group(vec![
            SheetRow::action(
                "nb-lb-sh-save",
                I::Download,
                store.tr("notebookCtxSaveImage"),
                move || {
                    close_menu();
                    notebook_api::save_notebook_image_to_device(store, item_save.clone());
                },
            ),
            SheetRow::action(
                "nb-lb-sh-copy-cap",
                I::Copy,
                store.tr("notebookCtxCopyCaption"),
                move || {
                    close_menu();
                    if !cap_copy.trim().is_empty() {
                        store.copy_text_with_toast(cap_copy.clone(), store.tr("copiedShortLabel"));
                    }
                },
            )
            .with_disabled(cap_empty),
        ]);
        if let Some((nid, bid)) = owner {
            spec = spec.group(vec![SheetRow::danger(
                "nb-lb-sh-remove",
                I::Trash,
                store.tr("notebookCtxRemoveImage"),
                move || {
                    close_menu();
                    close_lightbox();
                    store.overlay.set(Some(
                        crate::state::ActiveOverlay::ConfirmDeleteNotebookImage {
                            note_id: nid,
                            block_id: bid.clone(),
                            image_id: img_id_rm.clone(),
                        },
                    ));
                },
            )]);
        }
        let safe_insets = move || {
            let c = store.viewport_chrome_memo.get();
            (c.safe_left, c.safe_right, c.safe_bottom)
        };
        oarchat_bottom_sheet_overlay(
            Some("nb-lb-obsidian-backdrop"),
            Some("nb-lb-obsidian-scrim"),
            spec,
            vp,
            safe_insets,
            close_menu,
        )
    } else {
        let (cx, cy) = menu_pos.get_untracked().unwrap_or((160.0, 120.0));
        let mut spec = ContextMenuSpec::obsidian("nb-lb-ctx-menu", 232.0)
            .header(ContextMenuHeader {
                thumb: None,
                icon: Some((I::Image, SheetBadgeTone::Neutral)),
                title,
                subtitle: Some(size_sub),
            })
            .group(ContextMenuGroup::unnamed(vec![
                ContextMenuRow::action(
                    "nb-lb-ctx-save",
                    I::Download,
                    store.tr("notebookCtxSaveImageDesktop"),
                    move || {
                        close_menu();
                        notebook_api::save_notebook_image_to_device(store, item_save.clone());
                    },
                ),
                ContextMenuRow::action(
                    "nb-lb-ctx-copy-cap",
                    I::Copy,
                    store.tr("notebookCtxCopyCaption"),
                    move || {
                        close_menu();
                        if !cap_copy.trim().is_empty() {
                            store.copy_text_with_toast(
                                cap_copy.clone(),
                                store.tr("copiedShortLabel"),
                            );
                        }
                    },
                )
                .with_shortcut("\u{2318}C")
                .with_disabled(cap_empty),
            ]));
        if let Some((nid, bid)) = owner {
            spec = spec.group(ContextMenuGroup::unnamed(vec![
                ContextMenuRow::danger(
                    "nb-lb-ctx-remove",
                    I::Trash,
                    store.tr("notebookCtxRemoveImage"),
                    move || {
                        close_menu();
                        close_lightbox();
                        store.overlay.set(Some(
                            crate::state::ActiveOverlay::ConfirmDeleteNotebookImage {
                                note_id: nid,
                                block_id: bid.clone(),
                                image_id: img_id_rm.clone(),
                            },
                        ));
                    },
                )
                .with_shortcut("\u{232B}"),
            ]));
        }
        let card = oarchat_context_menu_card(spec, vp.reduce_motion, false);
        view().child(
            overlay()
                .anchor_point(move || point(Points(cx), Points(cy)))
                .placement(Placement::Bottom)
                .align(Align::Start)
                .offset(Points(2.0))
                .margin(Points(10.0))
                .on_press_outside(move |_: &Point<Points>| close_menu())
                .on_cancel(move |_: &()| close_menu())
                .child(card),
        )
    }
}
