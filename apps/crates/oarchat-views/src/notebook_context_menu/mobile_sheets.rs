use super::*;

/// Touch-Native Mobile Ceramic Bottom Sheet for managing note tags (`>= 44pt`
/// controls, `320pt`-safe wrapping chips, 1-tap existing-tag attach & remove).
pub(super) fn render_mobile_tag_sheet(store: ClientStore, note_id: Uuid) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    let Some(note) = nb.find_any_note(note_id) else {
        nsh_core::element::after_answer(move || nb.close_tag_editor());
        return view().pointer_events(PointerEvents::None);
    };
    let note_title = if note.payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        note.payload.title.clone()
    };
    let composing = signal(false);
    let tag_ref = element_ref();
    let close_commit = move || {
        tag_ref.commit_composition();
        notebook_api::commit_tag_draft_and_close(store, note_id);
    };

    let tag_inp = input()
        .test_id("nb-tag-add-input")
        .element_ref(&tag_ref)
        .submit_behavior(SubmitBehavior::Submit)
        .value(move || nb.tag_draft_input.get())
        .placeholder(store.tr("notebookTagInputPlaceholder"))
        .flex_1()
        .min_w(px(0.0))
        .h(px(40.0))
        .text_size(px(15.0))
        .line_height(px(21.0))
        .text_color(P::ink())
        .bg(P::transparent())
        .on_composition_change(move |c: &Composition| composing.set(c.composing))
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
            tag_ref.commit_composition();
            if !val.trim().trim_start_matches('#').trim().is_empty() {
                notebook_api::add_tag_to_note(store, note_id, val);
                store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
            }
        });

    let add_btn = ui_pressable("nb-m-tag-add-submit", move || {
        tag_ref.commit_composition();
        let draft = nb.tag_draft_input.get_untracked();
        if !draft.trim().trim_start_matches('#').trim().is_empty() {
            notebook_api::add_tag_to_note(store, note_id, &draft);
            store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
        }
    })
    .flex_shrink_0()
    .min_h(px(44.0))
    .px(px(14.0))
    .rounded(px(10.0))
    .bg(P::brand_surface())
    .active(|s| s.opacity(0.84))
    .items_center()
    .justify_center()
    .child(
        ui_txt(
            store.tr("notebookTagAddAction"),
            14.0,
            FontWeight::SEMIBOLD,
            P::on_brand(),
        )
        .line_height(px(18.0)),
    );

    let input_card = oarchat_sheet_inset_card(
        SheetSurfaceTone::Ceramic,
        view()
            .w_full()
            .p(px(10.0))
            .flex_row()
            .items_center()
            .gap(px(8.0))
            .child(
                view()
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(44.0))
                    .px(px(10.0))
                    .rounded(px(10.0))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line_strong())
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(tide_icon(I::Hash, 15.0, P::accent()))
                    .child(tag_inp),
            )
            .child(add_btn),
    );

    let dynamic_sections = dynamic(move || {
        let draft = nb.tag_draft_input.get();
        let _rev = nb.struct_rev.get();
        let q_clean = draft.trim().trim_start_matches('#').trim().to_lowercase();
        let applied: Vec<String> = nb.notes.with(|all| {
            all.iter()
                .find(|n| n.id == note_id)
                .map(|n| n.payload.tags.clone())
                .unwrap_or_default()
        });
        let suggestions: Vec<String> = nb
            .all_known_tags()
            .into_iter()
            .filter(|t| {
                !applied.iter().any(|a| a.eq_ignore_ascii_case(t))
                    && (q_clean.is_empty()
                        || t.trim_start_matches('#').to_lowercase().contains(&q_clean))
            })
            .collect();

        let mut sections = ui_col(12.0).w_full();
        if !applied.is_empty() {
            let mut chips = view().w_full().flex_row().flex_wrap().gap(px(8.0));
            for (idx, tag) in applied.into_iter().enumerate() {
                let rm_tag = tag.clone();
                let tag_key = format!("nb-m-tag-app-{}", tag.trim_start_matches('#'));
                let label = tag.trim_start_matches('#').to_string();
                chips = chips.child(
                    ui_pressable(&format!("nb-m-tag-applied-{idx}"), move || {
                        notebook_api::remove_tag_from_note(store, note_id, &rm_tag);
                        store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
                    })
                    .key(tag_key)
                    .min_h(px(44.0))
                    .pl(px(12.0))
                    .pr(px(10.0))
                    .py(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .active(|s| s.opacity(0.82))
                    .flex_row()
                    .items_center()
                    .gap(px(6.0))
                    .child(tide_icon(I::Hash, 12.5, P::accent()))
                    .child(
                        ui_txt(
                            label,
                            T::scaled(14.0, store.viewport.get_untracked().text_scale),
                            FontWeight::MEDIUM,
                            P::accent(),
                        )
                        .line_height(px(T::scaled_line_height(
                            19.0,
                            store.viewport.get_untracked().text_scale,
                        )))
                        .truncate(),
                    )
                    .child(tide_icon(I::Close, 13.0, P::accent())),
                );
            }
            sections = sections.child(
                ui_col(8.0)
                    .key("nb-m-tags-applied-sec")
                    .w_full()
                    .child(ui_txt(
                        store.tr("notebookTagCurrentSection"),
                        12.0,
                        FontWeight::SEMIBOLD,
                        P::ink3(),
                    ))
                    .child(chips),
            );
        }

        if !suggestions.is_empty() {
            let mut chips = view().w_full().flex_row().flex_wrap().gap(px(8.0));
            for (idx, tag) in suggestions.into_iter().enumerate() {
                let add_tag = tag.clone();
                let tag_key = format!("nb-m-tag-sug-{}", tag.trim_start_matches('#'));
                let label = tag.trim_start_matches('#').to_string();
                chips = chips.child(
                    ui_pressable(&format!("nb-m-tag-suggest-{idx}"), move || {
                        tag_ref.commit_composition();
                        notebook_api::add_tag_to_note(store, note_id, &add_tag);
                        store.trigger_haptic(Haptic::Selection);
                    })
                    .key(tag_key)
                    .min_h(px(44.0))
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(R::FULL))
                    .bg(P::surface())
                    .border_1()
                    .border_color(P::line())
                    .active(|s| s.opacity(0.82))
                    .flex_row()
                    .items_center()
                    .gap(px(5.0))
                    .child(tide_icon(I::Plus, 12.0, P::ink3()))
                    .child(
                        ui_txt(
                            label,
                            T::scaled(14.0, store.viewport.get_untracked().text_scale),
                            FontWeight::MEDIUM,
                            P::ink(),
                        )
                        .line_height(px(T::scaled_line_height(
                            19.0,
                            store.viewport.get_untracked().text_scale,
                        )))
                        .truncate(),
                    ),
                );
            }
            sections = sections.child(
                ui_col(8.0)
                    .key("nb-m-tags-suggest-sec")
                    .w_full()
                    .child(ui_txt(
                        store.tr("notebookTagExistingSection"),
                        12.0,
                        FontWeight::SEMIBOLD,
                        P::ink3(),
                    ))
                    .child(chips),
            );
        }
        sections
    });

    let body = ui_col(12.0)
        .w_full()
        .child(input_card)
        .child(dynamic_sections);

    let spec = BottomSheetSpec::new("nb-m-tag-sheet")
        .header(SheetHeader::with_icon(
            I::Hash,
            SheetBadgeTone::Accent,
            store.tr("notebookTagSheetTitle"),
            Some(note_title),
            Some("nb-m-tag-sheet-close".to_string()),
            store.tr("close"),
        ))
        .custom_card(body);

    oarchat_bottom_sheet_overlay(
        Some("nb-m-tag-sheet-backdrop"),
        Some("nb-m-tag-sheet-scrim"),
        spec,
        vp,
        safe_insets,
        close_commit,
    )
}

/// Responsive `Ov::NotebookMoreSheet` renderer:
/// - **Desktop** (`!is_touch && !is_compact_shell`): renders the compact Quiet
///   Precision `oarchat_context_menu_card` positioned top-right with zero dark
///   backdrop scrim (never a mobile bottom sheet).
/// - **Mobile** (`is_touch || is_compact_shell`): renders a Touch-Native Ceramic
///   Bottom Sheet with icon/title/E2EE context header, 4-tile quick action bar,
///   and cleanly grouped inset cards (`320pt`-safe).
pub(crate) fn render_responsive_note_more_overlay(
    store: ClientStore,
    note_id: Uuid,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    if !(vp.is_touch || vp.is_compact_shell()) {
        let Some(spec) = build_desktop_note_more_spec(store, note_id, close) else {
            nsh_core::element::after_answer(close);
            return view();
        };
        let card = oarchat_context_menu_card(spec.bounded_height(), vp.reduce_motion, false);
        let top_off = (vp.chrome.titlebar_height.max(vp.chrome.safe_top) + 56.0).max(58.0);
        return view()
            .test_id("nb-more-popover-dismiss")
            .absolute()
            .inset_0()
            .bg(P::transparent())
            .on_press(move |_: &()| close())
            .child(
                view()
                    .absolute()
                    .top(px(top_off))
                    .right(px(14.0))
                    .bottom(px(14.0))
                    .flex_col()
                    .items_end()
                    .child(card),
            );
    }

    let Some(note) = nb.find_any_note(note_id) else {
        nsh_core::element::after_answer(close);
        return view();
    };
    let trashed = note.is_trashed();
    let is_owner = store
        .current_user_id
        .get_untracked()
        .is_none_or(|me| me == note.owner_id);
    // Avoid rendering an empty bottom sheet with zero actions for non-owner
    // trashed shared notes, and dismiss the overlay cleanly (#062).
    if trashed && !is_owner {
        nsh_core::element::after_answer(close);
        return view();
    }
    let locked_hidden = note.is_locked_hidden();
    let title = if note.payload.title.trim().is_empty() {
        store.tr("notebookUntitled")
    } else {
        note.payload.title.clone()
    };
    let sub = note_scope_subtitle(store, &note);

    let mut spec = BottomSheetSpec::new("nb-more-sheet").header(SheetHeader::with_icon(
        I::FileText,
        SheetBadgeTone::Accent,
        title,
        Some(sub),
        Some("nb-more-sheet-close".to_string()),
        store.tr("close"),
    ));

    if trashed {
        if is_owner {
            spec = spec
                .group(vec![SheetRow::action(
                    "nb-sh-restore",
                    I::RotateCcw,
                    store.tr("notebookActionRestore"),
                    move || {
                        close();
                        notebook_api::restore_note_from_trash(store, note_id);
                    },
                )])
                .group(vec![SheetRow::danger(
                    "nb-sh-destroy",
                    I::Trash,
                    store.tr("notebookActionDestroy"),
                    move || {
                        store
                            .overlay
                            .set(Some(Ov::ConfirmDestroyNotebookNote(note_id)));
                    },
                )]);
        }
    } else {
        let scope_cur = note.scope.clone();
        let ch_cur = note.channel_id;
        let mut tiles = vec![
            SheetQuickTile::new(
                "nb-sh-pin",
                if note.is_pinned { I::PinOff } else { I::Pin },
                store.tr(if note.is_pinned {
                    "notebookActionUnpin"
                } else {
                    "notebookActionPin"
                }),
                note.is_pinned,
                move || {
                    notebook_api::toggle_note_pin(store, note_id);
                    close();
                },
            ),
            SheetQuickTile::new(
                "nb-sh-star",
                I::Star,
                store.tr(if note.is_starred {
                    "notebookActionUnstar"
                } else {
                    "notebookActionStar"
                }),
                note.is_starred,
                move || {
                    notebook_api::toggle_note_star(store, note_id);
                    close();
                },
            ),
        ];
        let is_owner = store
            .current_user_id
            .get_untracked()
            .is_none_or(|me| me == note.owner_id);
        if !note.is_locked {
            if is_owner {
                tiles.push(SheetQuickTile::new(
                    "nb-sh-lock-on",
                    I::Lock,
                    store.tr("notebookActionLockNote"),
                    false,
                    move || {
                        notebook_api::toggle_note_lock(store, note_id);
                        close();
                    },
                ));
            }
        } else if !locked_hidden {
            tiles.push(SheetQuickTile::new(
                "nb-sh-relock",
                I::Lock,
                store.tr("notebookActionRelock"),
                true,
                move || {
                    notebook_api::relock_single_note(store, note_id);
                    close();
                },
            ));
        }
        if !locked_hidden && is_owner {
            tiles.push(SheetQuickTile::new(
                "nb-sh-share",
                I::Share,
                store.tr("notebookShareBtn"),
                false,
                move || {
                    nb.share_selected_scope.set(scope_cur.clone());
                    nb.share_selected_channel_id
                        .set(ch_cur.or_else(|| Some(store.active_channel_id.get_untracked())));
                    nb.share_send_card.set(true);
                    store.overlay.set(Some(Ov::NotebookShare(note_id)));
                },
            ));
        }
        spec = spec.quick_tiles(tiles);

        let mut file_rows = vec![SheetRow::action(
            "nb-sh-move-folder",
            I::Folder,
            store.tr("notebookActionMoveToFolder"),
            move || {
                close();
                store.overlay.set(Some(Ov::NotebookMoveToFolder(note_id)));
            },
        )];
        if !locked_hidden {
            let is_source = nb.editor_mode.get_untracked() == NotebookEditorMode::MarkdownSource;
            file_rows.extend([
                SheetRow::action(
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
                SheetRow::action(
                    "nb-sh-export",
                    I::Download,
                    store.tr("notebookActionExportMd"),
                    move || {
                        close();
                        notebook_api::export_note_markdown(store, note_id);
                    },
                ),
                SheetRow::action(
                    "nb-sh-import-md",
                    I::Upload,
                    store.tr("notebookActionImportMd"),
                    move || {
                        close();
                        notebook_api::pick_and_import_markdown_file(store);
                    },
                ),
            ]);
            if note.is_locked && is_owner {
                file_rows.push(SheetRow::action(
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
        spec = spec.group(file_rows);

        spec = spec.group(vec![SheetRow::action(
            "nb-sh-security",
            I::Shield,
            store.tr("notebookSecurityTitle"),
            move || store.overlay.set(Some(Ov::NotebookSecurity)),
        )]);
        if is_owner {
            spec = spec.group(vec![SheetRow::danger(
                "nb-sh-trash",
                I::Trash,
                store.tr("notebookActionMoveTrash"),
                move || {
                    store
                        .overlay
                        .set(Some(Ov::ConfirmTrashNotebookNote(note_id)));
                },
            )]);
        }
    }

    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    oarchat_bottom_sheet_overlay(
        Some("nb-more-sheet-backdrop"),
        Some("nb-more-sheet-scrim"),
        spec,
        vp,
        safe_insets,
        close,
    )
}

pub(crate) fn render_mobile_folder_actions_sheet(
    store: ClientStore,
    folder_id: Uuid,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    let nb = store.notebook;
    let Some(folder) = nb.find_folder_untracked(folder_id) else {
        nsh_core::element::after_answer(close);
        return view();
    };
    let all_folders = nb.folders.get_untracked();
    let depth = NotebookClientState::folder_depth_in(&all_folders, folder_id);
    let note_cnt = nb.notes.with_untracked(|ns| {
        NotebookClientState::folder_note_count_in(&all_folders, ns, folder_id, true)
    });
    let mut rows = vec![SheetRow::action(
        "nb-m-folder-new-note",
        I::Plus,
        store.tr("notebookActionNewNoteInFolder"),
        move || {
            close();
            let flags = store.viewport_flags_memo.get_untracked();
            let vp_now = store.viewport.get_untracked();
            let fold = store.fold_geometry.get_untracked();
            let pane_width = match fold.posture {
                oarchat_ui::FoldPosture::BookVertical { hinge_right, .. } => {
                    (vp_now.width - hinge_right - vp_now.chrome.safe_right - 14.0).max(0.0)
                }
                _ => vp_now.width,
            };
            let is_compact =
                flags.is_compact_shell || pane_width < oarchat_ui::K_FOLDABLE_DUAL_PANE_BREAKPOINT;
            if is_compact {
                nb.mobile_folders_open.set(false);
                nb.mobile_active_folder_id.set(Some(folder_id));
            } else {
                // Tablet desktop shell shares this sheet (#072): switch desktop
                // scope to the folder and NEVER leak `mobile_active_folder_id` (W5-03).
                nb.mobile_active_folder_id.set(None);
                nb.scope_filter.set(NotebookScopeFilter::Folder(folder_id));
                nb.tag_filter.set(None);
                nb.desktop_dir_drawer_open.set(false);
            }
            notebook_api::create_encrypted_note(store, "blank");
        },
    )];
    if depth + 1 < NOTEBOOK_FOLDER_MAX_DEPTH {
        rows.push(SheetRow::action(
            "nb-m-folder-new-sub",
            I::Folder,
            store.tr("notebookActionNewSubfolder"),
            move || {
                close();
                open_folder_editor_overlay(store, None, Some(folder_id), None);
            },
        ));
    }
    rows.push(SheetRow::action(
        "nb-m-folder-edit",
        I::Edit,
        store.tr("notebookActionEditFolder"),
        move || {
            close();
            open_folder_editor_overlay(store, Some(folder_id), folder.parent_folder_id, None);
        },
    ));
    let spec = BottomSheetSpec::new("nb-m-folder-sheet")
        .header(SheetHeader {
            thumb: None,
            icon: Some((I::Folder, SheetBadgeTone::Accent)),
            title: folder.payload.name,
            subtitle: Some(store.tr_args(
                "notebookFolderDirectNotes",
                &[("count", &note_cnt.to_string())],
            )),
            close_id: Some("nb-m-folder-sheet-close".to_string()),
            close_label: store.tr("close"),
        })
        .group(rows)
        .group(vec![SheetRow::danger(
            "nb-m-folder-delete",
            I::Trash,
            store.tr("notebookActionDeleteFolder"),
            move || {
                close();
                store
                    .overlay
                    .set(Some(Ov::ConfirmDeleteNotebookFolder(folder_id)));
            },
        )]);
    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    oarchat_bottom_sheet_overlay(
        Some("nb-m-folder-sheet-backdrop"),
        Some("nb-m-folder-sheet-scrim"),
        spec,
        vp,
        safe_insets,
        close,
    )
}

/// Responsive `Ov::NotebookNewTemplate` overlay:
/// - **Mobile (`is_touch || is_compact_shell`)**: Touch-Native Ceramic Bottom
///   Sheet (`nb-new-template-sheet`, `>= 44pt` rows, `320pt`-safe).
/// - **Desktop**: Compact Quiet Precision `oarchat_context_menu_card` (never a
///   heavy dimmed modal dialog or mobile bottom sheet).
pub(crate) fn render_responsive_new_note_overlay(
    store: ClientStore,
    vp: oarchat_ui::ViewportProfile,
    close: impl Fn() + Copy + 'static,
) -> View {
    if !(vp.is_touch || vp.is_compact_shell()) {
        let spec = build_desktop_new_note_spec(store, close);
        let card = oarchat_context_menu_card(spec.bounded_height(), vp.reduce_motion, false);
        let top_off = (vp.chrome.titlebar_height.max(vp.chrome.safe_top) + 56.0).max(58.0);
        let left_off = if vp.width >= 900.0 { 268.0 } else { 16.0 };
        return view()
            .test_id("nb-new-template-dismiss")
            .absolute()
            .inset_0()
            .bg(P::transparent())
            .on_press(move |_: &()| close())
            .child(
                view()
                    .absolute()
                    .top(px(top_off))
                    .left(px(left_off))
                    .bottom(px(14.0))
                    .flex_col()
                    .items_start()
                    .child(card),
            );
    }

    let spec = BottomSheetSpec::new("nb-new-template-sheet")
        .header(SheetHeader::with_icon(
            I::BookOpen,
            SheetBadgeTone::Accent,
            store.tr("notebookNewTemplateTitle"),
            None,
            Some("nb-tpl-cancel".to_string()),
            store.tr("close"),
        ))
        .group(vec![
            SheetRow::action(
                "nb-tpl-blank",
                I::FileText,
                store.tr("notebookTemplateBlank"),
                move || {
                    close();
                    notebook_api::create_encrypted_note(store, "blank");
                },
            ),
            SheetRow::action(
                "nb-tpl-meeting",
                I::Users,
                store.tr("notebookTemplateMeeting"),
                move || {
                    close();
                    notebook_api::create_encrypted_note(store, "meeting");
                },
            ),
            SheetRow::action(
                "nb-tpl-secret",
                I::Lock,
                store.tr("notebookTemplateSecret"),
                move || {
                    close();
                    notebook_api::create_encrypted_note(store, "secret");
                },
            ),
        ])
        .group(vec![SheetRow::action(
            "nb-tpl-import-md",
            I::Upload,
            store.tr("notebookActionImportMd"),
            move || {
                close();
                notebook_api::pick_and_import_markdown_file(store);
            },
        )]);

    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };
    oarchat_bottom_sheet_overlay(
        Some("nb-new-template-backdrop"),
        Some("nb-new-template-scrim"),
        spec,
        vp,
        safe_insets,
        close,
    )
}

/// Mobile Touch-Native Bottom Sheets (`BottomSheetSpec` / Ceramic surface) for:
/// - Block long-press / active-block `⋯` button
/// - Note list card long-press
pub(super) fn render_mobile_context_sheet(
    store: ClientStore,
    ctx: NotebookContextMenuState,
) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let close = move || nb.close_context_menu();
    let safe_insets = move || {
        let c = store.viewport_chrome_memo.get();
        (c.safe_left, c.safe_right, c.safe_bottom)
    };

    match ctx.target {
        NotebookContextTarget::Block {
            note_id,
            block_id,
            selection_start,
            selection_end,
            ..
        } => {
            let Some(note) = nb.find_any_note(note_id) else {
                nsh_core::element::after_answer(move || nb.close_context_menu());
                return view();
            };
            let Some(idx) = note.payload.blocks.iter().position(|b| b.id() == block_id) else {
                nsh_core::element::after_answer(move || nb.close_context_menu());
                return view();
            };
            let block = note.payload.blocks[idx].clone();
            let total = note.payload.blocks.len();
            let editable = !note.is_trashed() && !note.is_locked_hidden();
            let has_text =
                notebook_api::block_plain_text(&block).is_some_and(|s| !s.trim().is_empty());
            if !editable && !has_text {
                nsh_core::element::after_answer(move || nb.close_context_menu());
                return view();
            }
            let convertible = !matches!(
                block,
                NoteBlock::Images { .. } | NoteBlock::Divider { .. } | NoteBlock::Unknown(_)
            );
            let active_kind = notebook_api::block_kind_tag(&block);
            let title = block_display_title(store, &block);
            let subtitle =
                store.tr_args("notebookCtxBlockSub", &[("index", &(idx + 1).to_string())]);

            let mut spec = BottomSheetSpec::new("nb-m-block-sheet").header(SheetHeader::with_icon(
                I::FileText,
                SheetBadgeTone::Accent,
                title,
                Some(subtitle),
                Some("nb-m-block-sheet-close".to_string()),
                store.tr("close"),
            ));

            if editable {
                let bid_dup = block_id.clone();
                let mut tiles = Vec::with_capacity(4);
                // Hide meaningless text Copy/Paste quick tiles on Divider / Images blocks (#099).
                if convertible {
                    let bid_cp = block_id.clone();
                    let bid_ps = block_id.clone();
                    tiles.push(SheetQuickTile::new(
                        "nb-m-blk-copy",
                        I::Copy,
                        store.tr("notebookCtxCopy"),
                        false,
                        move || {
                            notebook_api::copy_block_or_selection(
                                store,
                                note_id,
                                &bid_cp,
                                selection_start,
                                selection_end,
                                false,
                            );
                            close();
                        },
                    ));
                    tiles.push(SheetQuickTile::new(
                        "nb-m-blk-paste",
                        I::Clipboard,
                        store.tr("notebookCtxPaste"),
                        false,
                        move || {
                            notebook_api::paste_clipboard_into_block(
                                store,
                                note_id,
                                &bid_ps,
                                selection_start,
                                selection_end,
                                false,
                            );
                            close();
                        },
                    ));
                }
                tiles.push(SheetQuickTile::new(
                    "nb-m-blk-dup",
                    I::Layers,
                    store.tr("notebookCtxDuplicateBlock"),
                    false,
                    move || {
                        notebook_api::duplicate_block(store, note_id, &bid_dup);
                        close();
                    },
                ));
                tiles.push(SheetQuickTile::new(
                    "nb-m-blk-img",
                    I::Image,
                    store.tr("notebookCtxInsertImageShort"),
                    true,
                    move || {
                        close();
                        notebook_api::pick_and_insert_encrypted_images(store, note_id);
                    },
                ));
                spec = spec.quick_tiles(tiles);

                if convertible {
                    let turn_card = oarchat_sheet_inset_card(
                        SheetSurfaceTone::Ceramic,
                        ui_col(0.0)
                            .w_full()
                            .child(
                                view().px(px(14.0)).pt(px(10.0)).pb(px(2.0)).child(
                                    ui_txt(
                                        store.tr("notebookCtxTurnInto"),
                                        11.0,
                                        FontWeight::SEMIBOLD,
                                        P::ink3(),
                                    )
                                    .line_height(px(15.0)),
                                ),
                            )
                            .child(render_turn_into_grid(
                                store,
                                note_id,
                                block_id.clone(),
                                active_kind,
                                true,
                                close,
                            )),
                    );
                    spec = spec.custom_card(turn_card);
                }

                let bid_up = block_id.clone();
                let bid_dn = block_id.clone();
                let bid_ins = block_id.clone();
                let bid_del = block_id;
                let can_up = idx > 0;
                let can_dn = idx + 1 < total;
                spec = spec
                    .group(vec![
                        SheetRow::action(
                            "nb-m-blk-up",
                            I::ChevronUp,
                            store.tr("notebookCtxMoveUp"),
                            move || {
                                if can_up {
                                    notebook_api::move_block(store, note_id, &bid_up, -1);
                                }
                                close();
                            },
                        )
                        .with_disabled(!can_up),
                        SheetRow::action(
                            "nb-m-blk-down",
                            I::ChevronDown,
                            store.tr("notebookCtxMoveDown"),
                            move || {
                                if can_dn {
                                    notebook_api::move_block(store, note_id, &bid_dn, 1);
                                }
                                close();
                            },
                        )
                        .with_disabled(!can_dn),
                        SheetRow::action(
                            "nb-m-blk-insert",
                            I::Plus,
                            store.tr("notebookCtxInsertParagraphBelow"),
                            move || {
                                notebook_api::insert_paragraph_after_block(
                                    store, note_id, &bid_ins,
                                );
                                close();
                            },
                        ),
                    ])
                    .group({
                        // Only expose Reorder when hosted inside the compact mobile
                        // Notebook Detail view (the sole mount site of
                        // `render_mobile_reorder_screen`, W6-14).
                        let flags = store.viewport_flags_memo.get_untracked();
                        let vp_now = store.viewport.get_untracked();
                        let fold = store.fold_geometry.get_untracked();
                        let pane_width = match fold.posture {
                            oarchat_ui::FoldPosture::BookVertical { hinge_right, .. } => {
                                (vp_now.width - hinge_right - vp_now.chrome.safe_right - 14.0)
                                    .max(0.0)
                            }
                            _ => vp_now.width,
                        };
                        let is_compact = flags.is_compact_shell
                            || pane_width < oarchat_ui::K_FOLDABLE_DUAL_PANE_BREAKPOINT;
                        let can_reorder = store.rail_view.get_untracked()
                            == crate::state::RailView::Notebook
                            && store.right_panel.get_untracked() == crate::state::RightPanel::None
                            && is_compact
                            && nb.mobile_detail_open.get_untracked();
                        if can_reorder {
                            vec![
                                SheetRow::action(
                                    "nb-m-blk-reorder",
                                    I::ArrowUpDown,
                                    store.tr("notebookCtxReorderBlocks"),
                                    move || {
                                        close();
                                        nb.mobile_selection.set(None);
                                        nb.mobile_editing.set(true);
                                        nb.mobile_reordering.set(true);
                                    },
                                )
                                .with_disabled(total <= 1),
                            ]
                        } else {
                            Vec::new()
                        }
                    })
                    .group(vec![SheetRow::danger(
                        "nb-m-blk-del",
                        I::Trash,
                        store.tr("notebookCtxDeleteBlock"),
                        move || {
                            close();
                            let is_empty_text = notebook_api::block_plain_text(&block)
                                .is_some_and(|s| s.trim().is_empty());
                            if is_empty_text {
                                notebook_api::remove_block_from_note(store, note_id, &bid_del);
                                store.show_toast(
                                    store.tr("notebookCtxDeletedBlockToast"),
                                    oarchat_theme::OpsToastTone::Info,
                                );
                            } else {
                                store.overlay.set(Some(
                                    crate::state::ActiveOverlay::ConfirmDeleteNotebookBlock {
                                        note_id,
                                        block_id: bid_del.clone(),
                                    },
                                ));
                            }
                        },
                    )]);
            } else {
                let bid_cp = block_id;
                spec = spec.group(vec![SheetRow::action(
                    "nb-m-blk-copy-ro",
                    I::Copy,
                    store.tr("notebookCtxCopy"),
                    move || {
                        notebook_api::copy_block_or_selection(store, note_id, &bid_cp, 0, 0, false);
                        close();
                    },
                )]);
            }

            oarchat_bottom_sheet_overlay(
                Some("nb-m-block-sheet-backdrop"),
                Some("nb-m-block-sheet-scrim"),
                spec,
                vp,
                safe_insets,
                close,
            )
        }

        NotebookContextTarget::NoteCard { note_id } => {
            let Some(note) = nb.find_any_note(note_id) else {
                nsh_core::element::after_answer(move || nb.close_context_menu());
                return view();
            };
            let title = if note.payload.title.trim().is_empty() {
                store.tr("notebookUntitled")
            } else {
                note.payload.title.clone()
            };
            let sub = note_scope_subtitle(store, &note);
            let mut spec = BottomSheetSpec::new("nb-m-card-sheet").header(SheetHeader::with_icon(
                I::FileText,
                SheetBadgeTone::Accent,
                title,
                Some(sub),
                Some("nb-m-card-sheet-close".to_string()),
                store.tr("close"),
            ));

            let is_owner = store
                .current_user_id
                .get_untracked()
                .is_none_or(|me| me == note.owner_id);
            if note.is_trashed() && !is_owner {
                nsh_core::element::after_answer(move || nb.close_context_menu());
                return view();
            }
            if note.is_trashed() {
                if is_owner {
                    spec = spec
                        .group(vec![SheetRow::action(
                            "nb-m-card-restore",
                            I::RotateCcw,
                            store.tr("notebookActionRestore"),
                            move || {
                                notebook_api::restore_note_from_trash(store, note_id);
                                close();
                            },
                        )])
                        .group(vec![SheetRow::danger(
                            "nb-m-card-destroy",
                            I::Trash,
                            store.tr("notebookActionDestroy"),
                            move || {
                                close();
                                store
                                    .overlay
                                    .set(Some(Ov::ConfirmDestroyNotebookNote(note_id)));
                            },
                        )]);
                }
            } else {
                let locked_hidden = note.is_locked_hidden();
                let scope_cur = note.scope.clone();
                let ch_cur = note.channel_id;
                let mut tiles = vec![
                    SheetQuickTile::new(
                        "nb-m-card-pin",
                        if note.is_pinned { I::PinOff } else { I::Pin },
                        store.tr(if note.is_pinned {
                            "notebookActionUnpin"
                        } else {
                            "notebookActionPin"
                        }),
                        note.is_pinned,
                        move || {
                            notebook_api::toggle_note_pin(store, note_id);
                            close();
                        },
                    ),
                    SheetQuickTile::new(
                        "nb-m-card-star",
                        I::Star,
                        store.tr(if note.is_starred {
                            "notebookActionUnstar"
                        } else {
                            "notebookActionStar"
                        }),
                        note.is_starred,
                        move || {
                            notebook_api::toggle_note_star(store, note_id);
                            close();
                        },
                    ),
                ];
                let is_owner = store
                    .current_user_id
                    .get_untracked()
                    .is_none_or(|me| me == note.owner_id);
                if !locked_hidden && is_owner {
                    tiles.push(SheetQuickTile::new(
                        "nb-m-card-lock",
                        if note.is_locked { I::Unlock } else { I::Lock },
                        store.tr(if note.is_locked {
                            "notebookActionUnlockNote"
                        } else {
                            "notebookActionLockNote"
                        }),
                        note.is_locked,
                        move || {
                            notebook_api::toggle_note_lock(store, note_id);
                            close();
                        },
                    ));
                }
                if !locked_hidden && is_owner {
                    tiles.push(SheetQuickTile::new(
                        "nb-m-card-share",
                        I::Share,
                        store.tr("notebookShareBtn"),
                        false,
                        move || {
                            close();
                            nb.share_selected_scope.set(scope_cur.clone());
                            nb.share_selected_channel_id.set(
                                ch_cur.or_else(|| Some(store.active_channel_id.get_untracked())),
                            );
                            nb.share_send_card.set(true);
                            store.overlay.set(Some(Ov::NotebookShare(note_id)));
                        },
                    ));
                }
                spec = spec.quick_tiles(tiles);

                let mut card_rows = vec![SheetRow::action(
                    "nb-m-card-move-folder",
                    I::Folder,
                    store.tr("notebookActionMoveToFolder"),
                    move || {
                        close();
                        store.overlay.set(Some(Ov::NotebookMoveToFolder(note_id)));
                    },
                )];
                if !locked_hidden {
                    card_rows.extend([
                        SheetRow::action(
                            "nb-m-card-copy-md",
                            I::Code,
                            store.tr("notebookCtxCopyNoteMarkdown"),
                            move || {
                                notebook_api::copy_note_as_markdown(store, note_id);
                                close();
                            },
                        ),
                        SheetRow::action(
                            "nb-m-card-export",
                            I::Download,
                            store.tr("notebookActionExportMd"),
                            move || {
                                close();
                                notebook_api::export_note_markdown(store, note_id);
                            },
                        ),
                    ]);
                }
                spec = spec.group(card_rows);
                if is_owner {
                    spec = spec.group(vec![SheetRow::danger(
                        "nb-m-card-trash",
                        I::Trash,
                        store.tr("notebookActionMoveTrash"),
                        move || {
                            close();
                            store
                                .overlay
                                .set(Some(Ov::ConfirmTrashNotebookNote(note_id)));
                        },
                    )]);
                }
            }

            oarchat_bottom_sheet_overlay(
                Some("nb-m-card-sheet-backdrop"),
                Some("nb-m-card-sheet-scrim"),
                spec,
                vp,
                safe_insets,
                close,
            )
        }

        NotebookContextTarget::Folder { folder_id } => {
            render_mobile_folder_actions_sheet(store, folder_id, vp, close)
        }

        _ => {
            nsh_core::element::after_answer(move || nb.close_context_menu());
            view()
        }
    }
}

/// Mobile Touch-Native Floating Selection Pill (`剪切 | 复制 | 粘贴 | B | <>`),
/// shown above the mobile formatting bar whenever a user selects text inside an
/// editable block (`320pt`-safe single row, `>= 44pt` touch targets).
pub(crate) fn render_mobile_selection_pill(store: ClientStore, note_id: Uuid) -> View {
    let nb = store.notebook;
    view().w_full().items_center().child(dynamic(move || {
        let Some(sel) = nb.mobile_selection.get() else {
            return view();
        };
        if sel.note_id != note_id || sel.end <= sel.start || !nb.mobile_editing.get() {
            return view();
        }
        let bid = sel.block_id;
        let ss = sel.start;
        let se = sel.end;
        let vp_scale = store.viewport.get_untracked().text_scale;
        let sep = || view().w(px(1.0)).h(px(18.0)).bg(P::sheet_divider());
        let pbtn = |id: &'static str, lbl: String, mono: bool, bold: bool, cb: Box<dyn Fn()>| {
            let base_sz = if mono { 12.0 } else { 13.0 };
            let mut t = ui_txt(
                lbl,
                T::scaled(base_sz, vp_scale),
                if bold {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                },
                P::ink(),
            )
            .line_height(px(T::scaled_line_height(16.0, vp_scale)));
            if mono {
                t = t.font_family(F::MONO);
            }
            ui_pressable(id, cb)
                .min_w(px(44.0))
                .min_h(px(44.0))
                .px(px(8.0))
                .rounded(px(R::SM))
                .bg(P::transparent())
                .active(|s| s.bg(P::subtle()))
                .items_center()
                .justify_center()
                .child(t)
        };

        let bid_cut = bid.clone();
        let bid_copy = bid.clone();
        let bid_paste = bid.clone();
        let bid_bold = bid.clone();
        let bid_code = bid;

        view()
            .w_full()
            .px(px(10.0))
            .py(px(6.0))
            .items_center()
            .justify_center()
            .child(
                ui_row(2.0)
                    .test_id("nb-m-selection-pill")
                    .p(px(4.0))
                    .rounded(px(12.0))
                    .bg(P::menu_surface())
                    .border_1()
                    .border_color(P::menu_border())
                    .shadow_md()
                    .items_center()
                    .child(pbtn(
                        "nb-m-sel-cut",
                        store.tr("notebookCtxCut"),
                        false,
                        false,
                        Box::new(move || {
                            notebook_api::cut_block_or_selection(store, note_id, &bid_cut, ss, se);
                        }),
                    ))
                    .child(sep())
                    .child(pbtn(
                        "nb-m-sel-copy",
                        store.tr("notebookCtxCopy"),
                        false,
                        false,
                        Box::new(move || {
                            notebook_api::copy_block_or_selection(
                                store, note_id, &bid_copy, ss, se, false,
                            );
                        }),
                    ))
                    .child(sep())
                    .child(pbtn(
                        "nb-m-sel-paste",
                        store.tr("notebookCtxPaste"),
                        false,
                        false,
                        Box::new(move || {
                            notebook_api::paste_clipboard_into_block(
                                store, note_id, &bid_paste, ss, se, false,
                            );
                        }),
                    ))
                    .child(sep())
                    .child(pbtn(
                        "nb-m-sel-bold",
                        "B".to_string(),
                        false,
                        true,
                        Box::new(move || {
                            notebook_api::apply_inline_markdown_format(
                                store, note_id, &bid_bold, ss, se, "bold",
                            );
                        }),
                    ))
                    .child(sep())
                    .child(pbtn(
                        "nb-m-sel-code",
                        "<>".to_string(),
                        true,
                        false,
                        Box::new(move || {
                            notebook_api::apply_inline_markdown_format(
                                store, note_id, &bid_code, ss, se, "code",
                            );
                        }),
                    )),
            )
    }))
}
