use super::*;

pub(super) fn render_mobile_notebook_surface(store: ClientStore) -> View {
    let nb = store.notebook;
    view().size_full().flex_col().child(dynamic(move || {
        if nb.mobile_detail_open.get()
            && nb.mobile_editing.get()
            && nb.mobile_reordering.get()
            && nb.editor_mode.get() != NotebookEditorMode::MarkdownSource
        {
            render_mobile_reorder_screen(store).key("nb-m-reorder")
        } else if nb.mobile_detail_open.get() {
            render_mobile_detail_screen(store).key("nb-m-detail")
        } else if let Some(fid) = nb.mobile_active_folder_id.get() {
            render_mobile_folder_screen(store, fid).key(format!("nb-m-folder-{fid}"))
        } else if nb.mobile_folders_open.get() {
            render_mobile_folders_screen(store).key("nb-m-folders")
        } else {
            render_mobile_list_screen(store).key("nb-m-list")
        }
    }))
}

pub(super) fn render_mobile_list_screen(store: ClientStore) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();

    // Touch-native >= 44pt hit-box wrapping a sleek 32px Primary pill so the
    // 56px mobile header stays airy and balanced (Apple Notes / Craft parity).
    let new_btn = ui_pressable("nb-mobile-new-btn", move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        store.overlay.set(Some(Ov::NotebookNewTemplate));
    })
    .flex_shrink_0()
    .min_w(px(44.0))
    .min_h(px(44.0))
    .pr(px(8.0))
    .items_center()
    .justify_center()
    .active(|s| s.opacity(0.88).scale(0.96))
    .child(
        ui_row(4.5)
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(R::FULL))
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Plus, 14.0, P::on_brand()))
            .child(ui_txt(
                store.t("notebookNewNote"),
                13.5,
                FontWeight::SEMIBOLD,
                P::on_brand(),
            )),
    );

    let header = close_or_back_header_mobile(
        store,
        "notebook-page-header",
        store.t("notebookTitle"),
        new_btn,
    );

    let mobile_clear_search = when(
        move || !nb.search_query.with(|q| q.is_empty()),
        move || {
            center_v(
                ui_pressable("nb-m-search-clear-btn", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    notebook_api::flush_markdown_source_if_active(
                        store,
                        nb.active_note_id.get_untracked(),
                    );
                    nb.set_search_query(String::new());
                    nb.sync_active_note_to_filtered();
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::FULL))
                .active(|s| s.opacity(0.75)),
            )
            .child(tide_icon(I::Close, 14.0, P::ink3()))
        },
    );

    let search = view().w_full().px(px(14.0)).pt(px(10.0)).child(
        ui_row(8.0)
            .w_full()
            .min_h(px(44.0))
            .pl(px(12.0))
            .pr(px(2.0))
            .rounded(px(R::MD))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .items_center()
            .child(tide_icon(I::Search, 15.0, P::ink3()))
            .child(
                input()
                    .test_id("nb-mobile-search")
                    .flex_1()
                    .min_w(px(0.0))
                    .min_h(px(42.0))
                    .bg(P::transparent())
                    .value(move || nb.search_query.get())
                    .placeholder(store.tr("notebookSearchPlaceholder"))
                    .text_size(px(vp.ui_body_size()))
                    .text_color(P::ink())
                    .on_change(move |next: &str| {
                        notebook_api::flush_markdown_source_if_active(
                            store,
                            nb.active_note_id.get_untracked(),
                        );
                        nb.set_search_query(next.to_string());
                        nb.sync_active_note_to_filtered();
                    }),
            )
            .child(mobile_clear_search),
    );

    let scope_counts_memo = computed(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes.with(Vec::len);
        nb.notes.with_untracked(|all| {
            let mut counts = (0usize, 0, 0, 0, 0, 0, 0);
            for n in all {
                if n.is_trashed() {
                    counts.6 += 1;
                } else {
                    counts.0 += 1;
                    if n.folder_id.is_none() {
                        counts.1 += 1;
                    }
                    if n.scope == "private" {
                        counts.2 += 1;
                    } else if n.scope == "channel" {
                        counts.3 += 1;
                    }
                    if n.is_starred {
                        counts.4 += 1;
                    }
                    if n.is_locked {
                        counts.5 += 1;
                    }
                }
            }
            counts
        })
    });
    let scopes = dynamic(move || {
        let cur = nb.scope_filter.get();
        let has_tag_filter = nb.tag_filter.with(Option::is_some);
        let (all_c, unfiled_c, priv_c, ch_c, star_c, lock_c, trash_c) = scope_counts_memo.get();
        let mut pills = vec![
            (
                "nb-ms-all",
                store.tr("notebookScopeAll"),
                Some(all_c),
                NotebookScopeFilter::All,
            ),
            (
                "nb-ms-unfiled",
                store.tr("notebookScopeUnfiled"),
                Some(unfiled_c),
                NotebookScopeFilter::Unfiled,
            ),
            (
                "nb-ms-private",
                store.tr("notebookScopePrivate"),
                Some(priv_c),
                NotebookScopeFilter::Private,
            ),
            (
                "nb-ms-channel",
                store.tr("notebookScopeChannel"),
                Some(ch_c),
                NotebookScopeFilter::ChannelAll,
            ),
            (
                "nb-ms-starred",
                store.tr("notebookScopeStarred"),
                Some(star_c),
                NotebookScopeFilter::Starred,
            ),
            (
                "nb-ms-locked",
                store.tr("notebookScopeLocked"),
                Some(lock_c),
                NotebookScopeFilter::Locked,
            ),
        ];
        if trash_c > 0 {
            pills.push((
                "nb-ms-trash",
                store.tr("notebookScopeTrash"),
                Some(trash_c),
                NotebookScopeFilter::Trash,
            ));
        }
        let row = pills.into_iter().fold(
            ui_row(6.0).px(px(14.0)).py(px(2.0)),
            |r, (id, lbl, cnt, target)| {
                // Only highlight a scope chip when no tag filter is active, and
                // allow tapping "All" (or any scope) to clear an active tag filter (#025).
                let is_active = cur == target && !has_tag_filter;
                r.child(nb_filter_chip(id, lbl, cnt, is_active, vp, move || {
                    if nb.scope_filter.get_untracked() != target
                        || nb.tag_filter.with_untracked(Option::is_some)
                    {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        notebook_api::flush_markdown_source_if_active(store, None);
                        nb.scope_filter.set(target);
                        nb.tag_filter.set(None);
                        nb.sync_active_note_to_filtered();
                    }
                }))
            },
        );
        scroll()
            .w_full()
            .horizontal()
            .bounces(false)
            .scrollbar(ScrollbarSetting::Hidden)
            .child(row)
    });

    // Clearable active tag filter bar on mobile so users tapping a tag in read
    // mode always see why the list is filtered and can dismiss it in one tap (#025).
    let active_tag_bar = dynamic(move || {
        let Some(tag) = nb.tag_filter.get() else {
            return view();
        };
        let display = tag.trim_start_matches('#').to_string();
        view().w_full().px(px(14.0)).child(
            ui_pressable("nb-m-active-tag-chip", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                notebook_api::flush_markdown_source_if_active(store, None);
                nb.tag_filter.set(None);
                nb.sync_active_note_to_filtered();
            })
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
            .child(tide_icon(I::Hash, 13.0, P::accent()))
            .child(
                ui_txt(
                    display,
                    T::scaled(13.5, vp.text_scale),
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )
                .truncate(),
            )
            .child(tide_icon(I::Close, 14.0, P::accent())),
        )
    });

    let pbg_sec = row_press_wash();
    let sec_banner = view().w_full().px(px(14.0)).pb(px(6.0)).child(
        ui_pressable("nb-mobile-sec-banner", move || {
            store.overlay.set(Some(Ov::NotebookSecurity));
        })
        .w_full()
        .min_h(px(44.0))
        .px(px(12.0))
        .py(px(8.0))
        .rounded(px(R::MD))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .shadow_2xs()
        .active(move |s| s.opacity(1.0).bg(pbg_sec))
        .flex_row()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            ui_row(8.0)
                .flex_1()
                .min_w(px(0.0))
                .items_center()
                .child(tide_icon(I::Shield, 15.0, P::green()))
                .child(
                    tm(
                        move || {
                            if nb.has_recovery_code.get() {
                                store.tr("notebookSecurityBannerWithRecovery")
                            } else {
                                store.tr("notebookSecurityBannerNoRecovery")
                            }
                        },
                        T::CAPTION,
                        P::ink2(),
                    )
                    .truncate(),
                ),
        )
        .child(tide_icon(I::ChevronRight, 15.0, P::ink3())),
    );

    let folders_card = dynamic(move || {
        let show = nb.scope_filter.get() == NotebookScopeFilter::All
            && nb.search_query.with(|q| q.trim().is_empty())
            && nb.tag_filter.with(Option::is_none);
        if !show {
            return view();
        }
        // Subscribe only to structural changes (never keystrokes) and compute
        // folder counts in a single O(F + N) pass without cloning `nb.notes` (#081).
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes.with(Vec::len);
        let all_folders = nb.folders.get();
        let folder_counts = nb
            .notes
            .with_untracked(|ns| NotebookClientState::folder_recursive_counts_in(&all_folders, ns));
        let mut roots: Vec<_> = all_folders
            .iter()
            .filter(|f| f.parent_folder_id.is_none())
            .cloned()
            .collect();
        roots.sort_by(|a, b| {
            a.sort_order
                .cmp(&b.sort_order)
                .then_with(|| a.created_at.cmp(&b.created_at))
        });

        let header = ui_row(8.0)
            .w_full()
            .px(px(2.0))
            .items_center()
            .justify_between()
            .child(
                tm(
                    store.tr_args(
                        "notebookFoldersSectionCount",
                        &[("count", &all_folders.len().to_string())],
                    ),
                    12.5,
                    P::ink3(),
                )
                .truncate(),
            )
            .child(
                ui_pressable("nb-m-folders-manage", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    nb.mobile_folders_open.set(true);
                })
                .flex_shrink_0()
                .min_h(px(44.0))
                .px(px(4.0))
                .flex_row()
                .items_center()
                .gap(px(2.0))
                .active(|s| s.opacity(0.75))
                .child(tm(store.t("notebookFolderManageLink"), 12.5, P::accent()))
                .child(tide_icon(I::ChevronRight, 13.5, P::accent())),
            );

        let pbg = row_press_wash();
        let mut inset = ui_col(0.0)
            .w_full()
            .rounded(px(12.0))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .shadow_2xs()
            .overflow_hidden();

        if roots.is_empty() {
            inset = inset.child(
                ui_pressable("nb-m-folder-empty-create", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    nb_ctx::open_folder_editor_overlay(store, None, None, None);
                })
                .w_full()
                .min_h(px(52.0))
                .px(px(14.0))
                .py(px(10.0))
                .active(move |s| s.opacity(1.0).bg(pbg))
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    ui_row(10.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .items_center()
                        .child(
                            center_v(
                                view()
                                    .flex_shrink_0()
                                    .w(px(32.0))
                                    .h(px(32.0))
                                    .rounded(px(9.0))
                                    .bg(P::subtle())
                                    .border_1()
                                    .border_color(P::line()),
                            )
                            .child(tide_icon(
                                I::Plus,
                                15.0,
                                P::accent(),
                            )),
                        )
                        .child(
                            tm(store.t("notebookFolderEmptyCreate"), 15.0, P::ink())
                                .line_height(px(21.0))
                                .truncate(),
                        ),
                )
                .child(tide_icon(I::ChevronRight, 16.0, P::ink3())),
            );
        } else {
            for (idx, f) in roots.into_iter().take(3).enumerate() {
                if idx > 0 {
                    inset = inset.child(view().w_full().pl(px(56.0)).child(ui_divider()));
                }
                let fid = f.id;
                let sub_cnt = all_folders
                    .iter()
                    .filter(|c| c.parent_folder_id == Some(fid))
                    .count();
                let rec_cnt = folder_counts.get(&fid).copied().unwrap_or(0);
                let fcol = nb_ctx::folder_color_adaptive(f.payload.color);
                let mut text_col = ui_col(2.0).flex_1().min_w(px(0.0)).child(
                    tm(f.payload.name, 15.0, P::ink())
                        .line_height(px(21.0))
                        .truncate(),
                );
                if sub_cnt > 0 {
                    text_col = text_col.child(
                        tc(
                            store.tr_plural("notebookFolderSubCount", sub_cnt as i64, &[]),
                            12.5,
                            P::ink3(),
                        )
                        .line_height(px(17.0))
                        .truncate(),
                    );
                }
                inset = inset.child(
                    ui_pressable(&format!("nb-m-folder-row-{fid}"), move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        nb.mobile_active_folder_id.set(Some(fid));
                    })
                    .w_full()
                    .min_h(px(54.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .active(move |s| s.opacity(1.0).bg(pbg))
                    .on_long_press(move |_: &PressEvent| {
                        store.trigger_haptic(nsh_core::Haptic::Impact(
                            nsh_core::HapticImpact::Medium,
                        ));
                        store.overlay.set(Some(Ov::NotebookFolderActionsSheet(fid)));
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        ui_row(10.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .child(
                                center_v(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(32.0))
                                        .h(px(32.0))
                                        .rounded(px(9.0))
                                        .bg(P::subtle())
                                        .border_1()
                                        .border_color(P::line()),
                                )
                                .child(tide_icon(
                                    I::Folder,
                                    15.5,
                                    fcol,
                                )),
                            )
                            .child(text_col),
                    )
                    .child(
                        ui_row(6.0)
                            .flex_shrink_0()
                            .items_center()
                            .child(tm(rec_cnt.to_string(), 13.0, P::ink3()).tabular_nums())
                            .child(tide_icon(I::ChevronRight, 16.0, P::ink3())),
                    ),
                );
            }
        }

        ui_col(2.0)
            .test_id("nb-m-folders-card")
            .w_full()
            .px(px(14.0))
            .pb(px(6.0))
            .child(header)
            .child(inset)
    });

    // Structural note-ID memo + per-card reactive rendering so underlying mobile
    // nav-stack pages never clone `nb.notes` or rebuild all cards per keystroke (#081).
    let mobile_card_ids_memo = computed(move || {
        let _rev = nb.struct_rev.get();
        nb.filtered_note_ids()
    });
    let cards = dynamic(move || {
        let ids = mobile_card_ids_memo.get();
        if ids.is_empty() {
            return render_notebook_empty_canvas(store, true);
        }
        ids.iter()
            .fold(ui_col(8.0).w_full().px(px(14.0)).pb(px(28.0)), |c, &nid| {
                let k = format!("nb-m-card-{nid}");
                c.child(render_note_list_card_reactive(store, nid, true, None).key(k))
            })
    });

    let sc = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::canvas())
        .overflow_hidden()
        .child(
            scroll()
                .size_full()
                .bg(P::canvas())
                .bounces(false)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .child(
                    ui_col(6.0)
                        .w_full()
                        .child(search)
                        .child(scopes)
                        .child(active_tag_bar)
                        .child(sec_banner)
                        .child(folders_card)
                        .child(cards),
                ),
        );

    view()
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(header)
        .child(sc)
}

pub(super) fn render_mobile_folders_screen(store: ClientStore) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();

    let new_folder_btn = ui_pressable("nb-m-new-folder-btn", move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        nb_ctx::open_folder_editor_overlay(store, None, None, None);
    })
    .flex_shrink_0()
    .min_w(px(44.0))
    .min_h(px(44.0))
    .pr(px(8.0))
    .items_center()
    .justify_center()
    .active(|s| s.opacity(0.88).scale(0.96))
    .child(
        ui_row(4.5)
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(R::FULL))
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Plus, 14.0, P::on_brand()))
            .child(ui_txt(
                store.t("notebookNewNote"),
                13.5,
                FontWeight::SEMIBOLD,
                P::on_brand(),
            )),
    );

    let header = close_or_back_header_mobile(
        store,
        "nb-m-folders-header",
        store.t("notebookFolderAllTitle"),
        new_folder_btn,
    );

    let body = dynamic(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes.with(Vec::len);
        let all_folders = nb.folders.get();
        let folder_counts = nb
            .notes
            .with_untracked(|ns| NotebookClientState::folder_recursive_counts_in(&all_folders, ns));
        let flat = NotebookClientState::ordered_folders_with_depth(&all_folders);

        if flat.is_empty() {
            return center_v(view().w_full().px(px(20.0)).py(px(56.0))).child(
                ui_col(12.0)
                    .max_w(px(280.0))
                    .items_center()
                    .child(
                        center_v(
                            view()
                                .w(px(48.0))
                                .h(px(48.0))
                                .rounded(px(14.0))
                                .bg(P::surface())
                                .border_1()
                                .border_color(P::line()),
                        )
                        .child(tide_icon(I::Folder, 22.0, P::ink3())),
                    )
                    .child(
                        ui_txt(
                            store.tr("notebookFolderAllTitle"),
                            15.5,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .line_height(px(22.0))
                        .text_center(),
                    )
                    .child(
                        tc(store.t("notebookFolderE2eeFootnote"), 13.5, P::ink3())
                            .line_height(px(19.0))
                            .text_center(),
                    )
                    .child(nb_action_btn(
                        "nb-m-folders-empty-create",
                        I::Plus,
                        store.tr("notebookFolderEmptyCreate"),
                        OarChatButtonVariant::Secondary,
                        vp,
                        move || nb_ctx::open_folder_editor_overlay(store, None, None, None),
                    )),
            );
        }

        let pbg = row_press_wash();
        let mut card = ui_col(0.0)
            .w_full()
            .rounded(px(12.0))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .shadow_2xs()
            .overflow_hidden();

        for (idx, (f, depth)) in flat.into_iter().enumerate() {
            if idx > 0 {
                card = card.child(
                    view()
                        .w_full()
                        .pl(px(56.0 + (depth as f32) * 18.0))
                        .child(ui_divider()),
                );
            }
            let fid = f.id;
            let fcol = nb_ctx::folder_color_adaptive(f.payload.color);
            let rec_cnt = folder_counts.get(&fid).copied().unwrap_or(0);

            let open_row = ui_pressable(&format!("nb-m-tree-folder-{fid}"), move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                nb.mobile_active_folder_id.set(Some(fid));
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(54.0))
            .pl(px(14.0 + (depth as f32) * 18.0))
            .pr(px(4.0))
            .py(px(10.0))
            .active(move |s| s.opacity(1.0).bg(pbg))
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .items_center()
                    .child(
                        center_v(
                            view()
                                .flex_shrink_0()
                                .w(px(30.0))
                                .h(px(30.0))
                                .rounded(px(8.5))
                                .bg(P::subtle())
                                .border_1()
                                .border_color(P::line()),
                        )
                        .child(tide_icon(I::Folder, 15.0, fcol)),
                    )
                    .child(
                        tm(f.payload.name, 15.0, P::ink())
                            .line_height(px(21.0))
                            .truncate(),
                    ),
            )
            .child(tm(rec_cnt.to_string(), 13.0, P::ink3()).tabular_nums());

            let more_btn = center_v(with_icon_btn_feedback_store(
                ui_pressable(&format!("nb-m-tree-more-{fid}"), move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store.overlay.set(Some(Ov::NotebookFolderActionsSheet(fid)));
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .rounded(px(R::MD)),
                store,
            ))
            .child(tide_icon(I::MoreHoriz, 18.0, P::ink3()));

            card = card.child(
                ui_row(0.0)
                    .w_full()
                    .items_center()
                    .child(open_row)
                    .child(more_btn),
            );
        }

        ui_col(12.0)
            .w_full()
            .px(px(14.0))
            .pt(px(14.0))
            .pb(px(32.0))
            .child(card)
            .child(
                ui_row(6.0)
                    .w_full()
                    .px(px(4.0))
                    .items_start()
                    .child(
                        view()
                            .pt(px(2.0))
                            .child(tide_icon(I::Shield, 12.5, P::green())),
                    )
                    .child(
                        tc(store.t("notebookFolderE2eeFootnote"), 12.0, P::ink3())
                            .flex_1()
                            .line_height(px(17.0)),
                    ),
            )
    });

    view()
        .test_id("nb-m-folders-screen")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(header)
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(
                    scroll()
                        .size_full()
                        .bg(P::canvas())
                        .bounces(false)
                        .child(body),
                ),
        )
}

pub(super) fn render_mobile_folder_screen(store: ClientStore, folder_id: Uuid) -> View {
    let nb = store.notebook;
    let vp = store.viewport.get_untracked();
    let folder_title = move || {
        SharedString::from(
            nb.find_folder(folder_id)
                .map(|f| f.payload.name)
                .unwrap_or_else(|| store.tr("notebookFoldersHeader")),
        )
    };

    let more_btn = center_v(with_icon_btn_feedback_store(
        ui_pressable("nb-m-folder-more-btn", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store
                .overlay
                .set(Some(Ov::NotebookFolderActionsSheet(folder_id)));
        })
        .flex_shrink_0()
        .w(px(44.0))
        .h(px(44.0))
        .rounded(px(R::MD)),
        store,
    ))
    .child(tide_icon(I::MoreHoriz, 19.0, P::ink2()));

    let new_note_btn = ui_pressable("nb-m-folder-new-note-btn", move || {
        store.trigger_haptic(nsh_core::Haptic::Selection);
        notebook_api::create_encrypted_note(store, "blank");
    })
    .flex_shrink_0()
    .min_w(px(44.0))
    .min_h(px(44.0))
    .pr(px(8.0))
    .items_center()
    .justify_center()
    .active(|s| s.opacity(0.88).scale(0.96))
    .child(
        ui_row(4.5)
            .h(px(32.0))
            .px(px(12.0))
            .rounded(px(R::FULL))
            .bg(P::brand_surface())
            .items_center()
            .justify_center()
            .child(tide_icon(I::Plus, 14.0, P::on_brand()))
            .child(ui_txt(
                store.t("notebookNewNote"),
                13.5,
                FontWeight::SEMIBOLD,
                P::on_brand(),
            )),
    );

    let header = close_or_back_header_mobile(
        store,
        "nb-m-folder-header",
        folder_title,
        ui_row(0.0)
            .items_center()
            .child(more_btn)
            .child(new_note_btn),
    );

    let body = dynamic(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes.with(Vec::len);
        let all_folders = nb.folders.get();
        let (folder_counts, direct_note_ids) = nb.notes.with_untracked(|all_notes| {
            let counts = NotebookClientState::folder_recursive_counts_in(&all_folders, all_notes);
            let mut direct: Vec<(Uuid, bool, chrono::DateTime<chrono::Utc>)> = all_notes
                .iter()
                .filter(|n| !n.is_trashed() && n.folder_id == Some(folder_id))
                .map(|n| (n.id, n.is_pinned, n.updated_at))
                .collect();
            direct.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            let ids: Vec<Uuid> = direct.into_iter().map(|(id, _, _)| id).collect();
            (counts, ids)
        });
        let path = NotebookClientState::folder_path_in(&all_folders, folder_id);
        let subfolders = nb.folder_children(Some(folder_id), true);

        let mut col = ui_col(12.0).w_full().px(px(14.0)).pt(px(12.0)).pb(px(32.0));

        if path.len() > 1 {
            let ts = store.viewport.get_untracked().text_scale;
            let crumb_sz = T::scaled(12.5, ts);
            let mut crumbs = ui_row(4.0).items_center();
            crumbs = crumbs.child(
                ui_pressable("nb-m-crumb-all", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    nb.mobile_active_folder_id.set(None);
                    nb.mobile_folders_open.set(true);
                })
                .min_h(px(44.0))
                .px(px(6.0))
                .rounded(px(R::XS))
                .items_center()
                .justify_center()
                .child(tm(store.t("notebookFolderAllTitle"), crumb_sz, P::ink3())),
            );
            for (idx, seg) in path.iter().enumerate() {
                let sid = seg.id;
                let is_last = idx + 1 == path.len();
                crumbs = crumbs.child(tide_icon(I::ChevronRight, 12.0, P::ink4()));
                if is_last {
                    crumbs = crumbs.child(view().px(px(4.0)).child(ui_txt(
                        seg.payload.name.clone(),
                        crumb_sz,
                        FontWeight::SEMIBOLD,
                        P::ink(),
                    )));
                } else {
                    crumbs = crumbs.child(
                        ui_pressable(&format!("nb-m-crumb-{sid}"), move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            nb.mobile_active_folder_id.set(Some(sid));
                        })
                        .min_h(px(44.0))
                        .px(px(6.0))
                        .rounded(px(R::XS))
                        .items_center()
                        .justify_center()
                        .child(tm(
                            seg.payload.name.clone(),
                            crumb_sz,
                            P::ink3(),
                        )),
                    );
                }
            }
            col = col.child(
                scroll()
                    .test_id("nb-m-folder-breadcrumbs")
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .scrollbar(ScrollbarSetting::Hidden)
                    .child(crumbs),
            );
        }

        if !subfolders.is_empty() {
            let pbg = row_press_wash();
            let mut sub_card = ui_col(0.0)
                .test_id("nb-m-subfolders-card")
                .w_full()
                .rounded(px(12.0))
                .bg(P::surface())
                .border_1()
                .border_color(P::line())
                .shadow_2xs()
                .overflow_hidden();
            for (idx, sf) in subfolders.iter().enumerate() {
                if idx > 0 {
                    sub_card = sub_card.child(view().w_full().pl(px(56.0)).child(ui_divider()));
                }
                let sfid = sf.id;
                let fcol = nb_ctx::folder_color_adaptive(sf.payload.color);
                let cnt = folder_counts.get(&sfid).copied().unwrap_or(0);
                sub_card = sub_card.child(
                    ui_pressable(&format!("nb-m-sub-row-{sfid}"), move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        nb.mobile_active_folder_id.set(Some(sfid));
                    })
                    .w_full()
                    .min_h(px(52.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .active(move |s| s.opacity(1.0).bg(pbg))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        ui_row(10.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .items_center()
                            .child(
                                center_v(
                                    view()
                                        .flex_shrink_0()
                                        .w(px(30.0))
                                        .h(px(30.0))
                                        .rounded(px(8.5))
                                        .bg(P::subtle())
                                        .border_1()
                                        .border_color(P::line()),
                                )
                                .child(tide_icon(
                                    I::Folder,
                                    15.0,
                                    fcol,
                                )),
                            )
                            .child(
                                tm(sf.payload.name.clone(), 15.0, P::ink())
                                    .line_height(px(21.0))
                                    .truncate(),
                            ),
                    )
                    .child(
                        ui_row(6.0)
                            .flex_shrink_0()
                            .items_center()
                            .child(tm(cnt.to_string(), 13.0, P::ink3()).tabular_nums())
                            .child(tide_icon(I::ChevronRight, 16.0, P::ink3())),
                    ),
                );
            }
            col = col.child(
                ui_col(6.0)
                    .w_full()
                    .child(view().px(px(2.0)).child(tm(
                        store.tr_args(
                            "notebookFolderSubfolders",
                            &[("count", &subfolders.len().to_string())],
                        ),
                        12.5,
                        P::ink3(),
                    )))
                    .child(sub_card),
            );
        }

        if direct_note_ids.is_empty() {
            if subfolders.is_empty() {
                col = col.child(
                    center_v(view().w_full().px(px(16.0)).py(px(48.0))).child(
                        ui_col(10.0)
                            .max_w(px(280.0))
                            .items_center()
                            .child(
                                center_v(
                                    view()
                                        .w(px(48.0))
                                        .h(px(48.0))
                                        .rounded(px(14.0))
                                        .bg(P::surface())
                                        .border_1()
                                        .border_color(P::line()),
                                )
                                .child(tide_icon(
                                    I::Folder,
                                    22.0,
                                    P::ink3(),
                                )),
                            )
                            .child(
                                ui_txt(
                                    store.tr("notebookEmptyFolderTitle"),
                                    15.5,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                )
                                .line_height(px(22.0))
                                .text_center(),
                            )
                            .child(
                                tc(store.t("notebookEmptyFolderSub"), 14.0, P::ink3())
                                    .line_height(px(20.0))
                                    .text_center(),
                            )
                            .child(view().pt(px(4.0)).child(nb_action_btn(
                                "nb-m-folder-empty-new-note",
                                I::Plus,
                                store.tr("notebookEmptyFolderAction"),
                                OarChatButtonVariant::Secondary,
                                vp,
                                move || notebook_api::create_encrypted_note(store, "blank"),
                            ))),
                    ),
                );
            } else {
                col = col.child(view().w_full().py(px(16.0)).items_center().child(tc(
                    store.t("notebookEmptyFolderWhisper"),
                    13.0,
                    P::ink3(),
                )));
            }
        } else {
            let mut notes_col = ui_col(8.0).w_full().child(view().px(px(2.0)).child(tm(
                store.tr_args(
                    "notebookFolderDirectNotes",
                    &[("count", &direct_note_ids.len().to_string())],
                ),
                12.5,
                P::ink3(),
            )));
            for nid in direct_note_ids {
                let k = format!("nb-mf-card-{nid}");
                notes_col =
                    notes_col.child(render_note_list_card_reactive(store, nid, true, None).key(k));
            }
            col = col.child(notes_col);
        }

        col
    });

    view()
        .test_id("nb-m-folder-screen")
        .size_full()
        .flex_col()
        .bg(P::canvas())
        .child(header)
        .child(
            view()
                .flex_1()
                .min_h(px(0.0))
                .w_full()
                .overflow_hidden()
                .child(
                    scroll()
                        .size_full()
                        .bg(P::canvas())
                        .bounces(false)
                        .child(body),
                ),
        )
}

pub(super) fn render_mobile_reorder_screen(store: ClientStore) -> View {
    let nb = store.notebook;
    let struct_key = computed(move || (nb.active_note_id.get(), nb.struct_rev.get()));
    view().size_full().flex_col().child(dynamic(move || {
        let (active_id, _rev) = struct_key.get();
        let Some(note) = active_id.and_then(|id| {
            nb.notes.with_untracked(|all| {
                all.iter()
                    .find(|n| n.id == id && !n.is_trashed() && !n.is_locked_hidden())
                    .cloned()
            })
        }) else {
            nsh_core::element::after_answer(move || {
                nb.mobile_reordering.set(false);
                nb.mobile_drag.set(None);
            });
            return view();
        };
        let done_btn = ui_pressable("nb-m-reorder-done", move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            store.pop_mobile_screen(move || {
                nb.mobile_drag.set(None);
                nb.mobile_reordering.set(false);
            });
        })
        .flex_shrink_0()
        .min_w(px(44.0))
        .min_h(px(44.0))
        .pr(px(8.0))
        .items_center()
        .justify_center()
        .active(|s| s.opacity(0.88).scale(0.96))
        .child(
            view()
                .h(px(32.0))
                .px(px(14.0))
                .rounded(px(R::FULL))
                .bg(P::brand_surface())
                .items_center()
                .justify_center()
                .child(ui_txt(
                    store.t("notebookReorderDone"),
                    13.5,
                    FontWeight::SEMIBOLD,
                    P::on_brand(),
                )),
        );
        let header = close_or_back_header_mobile(
            store,
            "notebook-reorder-header",
            store.tr("notebookReorderTitle"),
            done_btn,
        );
        view()
            .size_full()
            .flex_col()
            .bg(P::canvas())
            .child(header)
            .child(nb_ctx::render_mobile_reorder_canvas(store, &note))
    }))
}

pub(super) fn render_mobile_detail_screen(store: ClientStore) -> View {
    let nb = store.notebook;
    let struct_key = computed(move || {
        (
            nb.active_note_id.get(),
            nb.mobile_editing.get(),
            nb.editor_mode.get(),
            nb.struct_rev.get(),
        )
    });

    view().size_full().flex_col().child(dynamic(move || {
        let (active_id, editing_flag, cur_mode, _rev) = struct_key.get();
        let Some(note) = active_id.and_then(|id| {
            nb.notes.with_untracked(|all| {
                all.iter()
                    .find(|n| n.id == id && !n.is_trashed() && !n.is_locked_hidden())
                    .cloned()
            })
        }) else {
            nsh_core::element::after_answer(move || {
                nb.mobile_detail_open.set(false);
                nb.mobile_reordering.set(false);
            });
            return view();
        };
        let nid = note.id;
        let trashed = note.is_trashed();
        let locked_hidden = note.is_locked_hidden();
        let editing = editing_flag && !trashed && !locked_hidden;
        let is_md_source = editing && cur_mode == NotebookEditorMode::MarkdownSource;
        let block_count = note.payload.blocks.len();

        let edit_btn = when(
            move || !trashed && !locked_hidden,
            move || {
                let lbl = if editing {
                    store.tr("notebookDoneBtn")
                } else {
                    store.tr("notebookEditBtn")
                };
                let visual = if editing {
                    view()
                        .h(px(32.0))
                        .px(px(13.0))
                        .rounded(px(R::FULL))
                        .bg(P::brand_surface())
                        .items_center()
                        .justify_center()
                        .child(ui_txt(lbl, 13.5, FontWeight::SEMIBOLD, P::on_brand()))
                } else {
                    view()
                        .h(px(32.0))
                        .px(px(10.0))
                        .rounded(px(R::FULL))
                        .items_center()
                        .justify_center()
                        .child(ui_txt(lbl, 14.5, FontWeight::SEMIBOLD, P::accent()))
                };
                ui_pressable("nb-m-edit-toggle", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    let next = !nb.mobile_editing.get_untracked();
                    if next {
                        // Refresh MarkdownSource draft from latest `note.payload`
                        // before re-entering edit mode so read-mode todo toggles
                        // or remote updates are never rolled back (#082).
                        nb.sync_md_source_draft_for_active();
                    } else {
                        notebook_api::flush_markdown_source_if_active(store, Some(nid));
                    }
                    nb.mobile_editing.set(next);
                    if !next {
                        nb.mobile_reordering.set(false);
                        nb.mobile_selection.set(None);
                        nb.mobile_drag.set(None);
                    }
                })
                .flex_shrink_0()
                .min_w(px(44.0))
                .min_h(px(44.0))
                .items_center()
                .justify_center()
                .active(|s| s.opacity(0.84).scale(0.96))
                .child(visual)
            },
        );

        let more_btn = with_icon_btn_feedback_store(
            ui_pressable("nb-m-detail-more", move || {
                store.overlay.set(Some(Ov::NotebookMoreSheet(nid)));
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD)),
            store,
        );
        let more_btn = center_v(more_btn).child(tide_icon(I::MoreHoriz, 19.0, P::ink2()));

        let header = close_or_back_header_mobile(
            store,
            "notebook-detail-header",
            e2ee_title_preview(&note, store),
            ui_row(2.0).items_center().child(edit_btn).child(more_btn),
        );

        let body = if locked_hidden {
            render_single_note_lock_gate(store, &note, true)
        } else if is_md_source {
            render_markdown_source_canvas(store, &note, true)
        } else {
            render_document_canvas(store, &note, true, editing)
        };

        let fmt_bar = when(
            move || editing,
            move || {
                if is_md_source {
                    let md_mbtn = |id: &'static str, lbl: String, snippet_key: &'static str| {
                        ui_pressable(id, move || {
                            let snip = store.tr(snippet_key);
                            notebook_api::append_markdown_source_snippet(store, nid, &snip);
                        })
                        .min_w(px(44.0))
                        .min_h(px(44.0))
                        .px(px(12.0))
                        .rounded(px(R::SM))
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .active(|s| s.opacity(0.82))
                        .items_center()
                        .justify_center()
                        .child(
                            tm(lbl, T::CAPTION, P::ink())
                                .font_family(oarchat_theme::TideFontFamilies::MONO),
                        )
                    };
                    return view()
                        .w_full()
                        .bg(P::sheet_bg())
                        .border_t_1()
                        .border_color(P::line())
                        .pb(move || px(store.viewport_chrome_memo.get().safe_bottom))
                        .child(
                            scroll()
                                .w_full()
                                .horizontal()
                                .bounces(false)
                                .scrollbar(ScrollbarSetting::Hidden)
                                .child(
                                    ui_row(6.0)
                                        .px(px(12.0))
                                        .py(px(6.0))
                                        .child(
                                            ui_pressable("nb-m-mode-switch", move || {
                                                store.trigger_haptic(nsh_core::Haptic::Selection);
                                                notebook_api::set_notebook_editor_mode(
                                                    store,
                                                    nid,
                                                    NotebookEditorMode::RichBlocks,
                                                );
                                            })
                                            .min_h(px(44.0))
                                            .px(px(10.0))
                                            .rounded(px(R::SM))
                                            .bg(P::accent_soft())
                                            .border_1()
                                            .border_color(P::accent_border())
                                            .active(|s| s.opacity(0.82))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(tide_icon(I::FileText, 14.0, P::accent()))
                                            .child(
                                                ui_txt(
                                                    store.t("notebookModeRich"),
                                                    T::CAPTION,
                                                    FontWeight::SEMIBOLD,
                                                    P::accent(),
                                                ),
                                            ),
                                        )
                                        .child(md_mbtn(
                                            "nb-m-md-bold",
                                            "B".into(),
                                            "notebookMdSnippetBold",
                                        ))
                                        .child(md_mbtn(
                                            "nb-m-md-italic",
                                            "I".into(),
                                            "notebookMdSnippetItalic",
                                        ))
                                        .child(md_mbtn(
                                            "nb-m-md-code",
                                            "<>".into(),
                                            "notebookMdSnippetCode",
                                        ))
                                        .child(md_mbtn(
                                            "nb-m-md-h2",
                                            "H2".into(),
                                            "notebookMdSnippetH2",
                                        ))
                                        .child(md_mbtn(
                                            "nb-m-md-todo",
                                            "[ ]".into(),
                                            "notebookMdSnippetTodo",
                                        ))
                                        .child(md_mbtn(
                                            "nb-m-md-table",
                                            store.tr("notebookMdToolbarTable"),
                                            "notebookMdSnippetTable",
                                        ))
                                        .child(
                                            ui_pressable("nb-m-md-img", move || {
                                                notebook_api::pick_and_insert_encrypted_images(
                                                    store, nid,
                                                );
                                            })
                                            .min_h(px(44.0))
                                            .px(px(10.0))
                                            .rounded(px(R::SM))
                                            .bg(P::surface())
                                            .border_1()
                                            .border_color(P::line())
                                            .active(|s| s.opacity(0.82))
                                            .flex_row()
                                            .items_center()
                                            .gap(px(5.0))
                                            .child(tide_icon(I::Image, 15.0, P::ink()))
                                            .child(
                                                tm(
                                                    store.t("notebookInsertImage"),
                                                    T::CAPTION,
                                                    P::ink(),
                                                ),
                                            ),
                                        ),
                                ),
                        );
                }
                let mbtn =
                    |id: &'static str, ic: I, key: &'static str, f: Box<dyn Fn() + 'static>| {
                        ui_pressable(id, f)
                            .min_h(px(44.0))
                            .px(px(10.0))
                            .rounded(px(R::SM))
                            .bg(P::surface())
                            .border_1()
                            .border_color(P::line())
                            .active(|s| s.opacity(0.82))
                            .flex_row()
                            .items_center()
                            .gap(px(5.0))
                            .child(tide_icon(ic, 15.0, P::ink()))
                            .child(tm(store.t(key), T::CAPTION, P::ink()))
                    };
                view()
                    .w_full()
                    .bg(P::sheet_bg())
                    .border_t_1()
                    .border_color(P::line())
                    .pb(move || px(store.viewport_chrome_memo.get().safe_bottom))
                    .child(
                        scroll()
                            .w_full()
                            .horizontal()
                            .bounces(false)
                            .scrollbar(ScrollbarSetting::Hidden)
                            .child(
                                ui_row(6.0)
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .child(
                                        ui_pressable("nb-m-mode-switch", move || {
                                            store.trigger_haptic(nsh_core::Haptic::Selection);
                                            notebook_api::set_notebook_editor_mode(
                                                store,
                                                nid,
                                                NotebookEditorMode::MarkdownSource,
                                            );
                                        })
                                        .min_h(px(44.0))
                                        .px(px(10.0))
                                        .rounded(px(R::SM))
                                        .bg(P::accent_soft())
                                        .border_1()
                                        .border_color(P::accent_border())
                                        .active(|s| s.opacity(0.82))
                                        .flex_row()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(tide_icon(I::Code, 14.0, P::accent()))
                                        .child(ui_txt(
                                            store.t("notebookModeSource"),
                                            T::CAPTION,
                                            FontWeight::SEMIBOLD,
                                            P::accent(),
                                        )),
                                    )
                                    .child(if block_count > 1 {
                                        mbtn(
                                            "nb-m-reorder-btn",
                                            I::ArrowUpDown,
                                            "notebookReorderBtn",
                                            Box::new(move || {
                                                store.trigger_haptic(nsh_core::Haptic::Selection);
                                                nb.mobile_selection.set(None);
                                                nb.mobile_reordering.set(true);
                                            }),
                                        )
                                    } else {
                                        view()
                                    })
                                    .child(mbtn(
                                        "nb-m-tag-btn",
                                        I::Hash,
                                        "notebookTagsHeader",
                                        Box::new(move || {
                                            store.trigger_haptic(nsh_core::Haptic::Selection);
                                            nb.open_tag_editor(nid);
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-img",
                                        I::Image,
                                        "notebookInsertImage",
                                        Box::new(move || {
                                            notebook_api::pick_and_insert_encrypted_images(
                                                store, nid,
                                            )
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-p",
                                        I::FileText,
                                        "notebookInsertParagraph",
                                        Box::new(move || {
                                            notebook_api::insert_block_into_note(
                                                store,
                                                nid,
                                                "paragraph",
                                            )
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-h2",
                                        I::Heading,
                                        "notebookInsertHeading",
                                        Box::new(move || {
                                            notebook_api::insert_block_into_note(store, nid, "h2")
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-todo",
                                        I::ListChecks,
                                        "notebookInsertTodo",
                                        Box::new(move || {
                                            notebook_api::insert_block_into_note(store, nid, "todo")
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-code",
                                        I::Code,
                                        "notebookInsertCode",
                                        Box::new(move || {
                                            notebook_api::insert_block_into_note(store, nid, "code")
                                        }),
                                    ))
                                    .child(mbtn(
                                        "nb-m-fmt-quote",
                                        I::Quote,
                                        "notebookInsertQuote",
                                        Box::new(move || {
                                            notebook_api::insert_block_into_note(
                                                store, nid, "quote",
                                            )
                                        }),
                                    )),
                            ),
                    )
            },
        );

        view()
            .size_full()
            .flex_col()
            .bg(P::surface())
            .child(header)
            .child(body)
            .child(nb_ctx::render_mobile_selection_pill(store, nid))
            .child(fmt_bar)
    }))
}
