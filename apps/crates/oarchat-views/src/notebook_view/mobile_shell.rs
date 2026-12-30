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
                13.0,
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
        let _nlen = nb.notes_len_memo.get();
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
            .oarchat_horizontal_scroll()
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
            .max_w_full()
            .overflow_hidden()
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
                    T::scaled(13.0, vp.text_scale),
                    FontWeight::SEMIBOLD,
                    P::accent(),
                )
                .flex_shrink(1.0)
                .min_w(px(0.0))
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
                .overflow_hidden()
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
                    .flex_1()
                    .min_w(px(0.0))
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
            return view().key("nb-m-folders-hidden");
        }
        // Subscribe only to structural changes via equality-filtered `notes_len_memo`
        // and shared `folder_counts_memo` so typing in Detail NEVER rebuilds
        // underlying navigation stack screens (#081, W5-10).
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes_len_memo.get();
        let all_folders = nb.folders.get();
        let folder_counts = nb.folder_counts_memo.get();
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
                    12.0,
                    P::ink3(),
                )
                .flex_1()
                .min_w(px(0.0))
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
                .child(tm(store.t("notebookFolderManageLink"), 12.0, P::accent()))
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
                .key("nb-m-folder-empty-create")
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
                        .overflow_hidden()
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
                                .flex_1()
                                .min_w(px(0.0))
                                .line_height(px(21.0))
                                .truncate(),
                        ),
                )
                .child(tide_icon(I::ChevronRight, 16.0, P::ink3())),
            );
        } else {
            let total_roots = roots.len();
            for (idx, f) in roots.into_iter().take(3).enumerate() {
                let fid = f.id;
                if idx > 0 {
                    inset = inset.child(
                        view()
                            .key(format!("nb-m-root-div-{fid}"))
                            .w_full()
                            .pl(px(56.0))
                            .child(ui_divider()),
                    );
                }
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
                            12.0,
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
                    .key(format!("nb-m-root-{fid}"))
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
            if total_roots > 3 {
                inset = inset
                    .child(
                        view()
                            .key("nb-m-folders-see-all-div")
                            .w_full()
                            .pl(px(14.0))
                            .child(ui_divider()),
                    )
                    .child(
                        ui_pressable("nb-m-folders-see-all", move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            nb.mobile_folders_open.set(true);
                        })
                        .key("nb-m-folders-see-all")
                        .w_full()
                        .min_h(px(46.0))
                        .px(px(14.0))
                        .active(move |s| s.opacity(1.0).bg(pbg))
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .gap(px(8.0))
                        .child(
                            tm(store.t("notebookFolderAllTitle"), 14.0, P::accent())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                        )
                        .child(
                            ui_row(4.0)
                                .flex_shrink_0()
                                .items_center()
                                .child(
                                    tm(all_folders.len().to_string(), 13.0, P::ink3())
                                        .tabular_nums(),
                                )
                                .child(tide_icon(I::ChevronRight, 15.0, P::ink3())),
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
                .oarchat_vertical_scroll(true)
                .keyboard_dismiss_mode(KeyboardDismissMode::OnDrag)
                .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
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
                13.0,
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
        let _nlen = nb.notes_len_memo.get();
        let all_folders = nb.folders.get();
        let folder_counts = nb.folder_counts_memo.get();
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
                            15.0,
                            FontWeight::SEMIBOLD,
                            P::ink(),
                        )
                        .line_height(px(22.0))
                        .text_center(),
                    )
                    .child(
                        tc(store.t("notebookFolderE2eeFootnote"), 13.0, P::ink3())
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
            .on_long_press(move |_: &PressEvent| {
                store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
                store.overlay.set(Some(Ov::NotebookFolderActionsSheet(fid)));
            })
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .child(
                ui_row(10.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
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
                            .flex_1()
                            .min_w(px(0.0))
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
                        .oarchat_vertical_scroll(true)
                        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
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
                13.0,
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
        let _nlen = nb.notes_len_memo.get();
        let all_folders = nb.folders.get();
        let folder_counts = nb.folder_counts_memo.get();
        let direct_note_ids = nb.notes.with_untracked(|all_notes| {
            let mut direct: Vec<(Uuid, bool, chrono::DateTime<chrono::Utc>)> = all_notes
                .iter()
                .filter(|n| !n.is_trashed() && n.folder_id == Some(folder_id))
                .map(|n| (n.id, n.is_pinned, n.updated_at))
                .collect();
            direct.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.2.cmp(&a.2)));
            direct
                .into_iter()
                .map(|(id, _, _)| id)
                .collect::<Vec<Uuid>>()
        });
        let path = NotebookClientState::folder_path_in(&all_folders, folder_id);
        let subfolders = nb.folder_children(Some(folder_id), false);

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
                    crumbs = crumbs.child(
                        view().px(px(4.0)).child(
                            ui_txt(
                                seg.payload.name.clone(),
                                crumb_sz,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .max_w(px(150.0))
                            .truncate(),
                        ),
                    );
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
                        .child(
                            tm(seg.payload.name.clone(), crumb_sz, P::ink3())
                                .max_w(px(120.0))
                                .truncate(),
                        ),
                    );
                }
            }
            col = col.child(
                scroll()
                    .test_id("nb-m-folder-breadcrumbs")
                    .w_full()
                    .horizontal()
                    .bounces(false)
                    .oarchat_horizontal_scroll()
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
                    .on_long_press(move |_: &PressEvent| {
                        store.trigger_haptic(nsh_core::Haptic::Impact(
                            nsh_core::HapticImpact::Medium,
                        ));
                        store
                            .overlay
                            .set(Some(Ov::NotebookFolderActionsSheet(sfid)));
                    })
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        ui_row(10.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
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
                                    .flex_1()
                                    .min_w(px(0.0))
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
            let can_nest_sub = path.len() < 3;
            let mut sub_hdr = ui_row(8.0)
                .w_full()
                .px(px(2.0))
                .items_center()
                .justify_between()
                .child(
                    tm(
                        store.tr_args(
                            "notebookFolderSubfolders",
                            &[("count", &subfolders.len().to_string())],
                        ),
                        12.0,
                        P::ink3(),
                    )
                    .flex_1()
                    .min_w(px(0.0))
                    .truncate(),
                );
            if can_nest_sub {
                sub_hdr = sub_hdr.child(
                    ui_pressable("nb-m-sub-new-btn", move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        nb_ctx::open_folder_editor_overlay(store, None, Some(folder_id), None);
                    })
                    .flex_shrink_0()
                    .min_h(px(44.0))
                    .px(px(4.0))
                    .flex_row()
                    .items_center()
                    .gap(px(3.0))
                    .active(|s| s.opacity(0.75))
                    .child(tide_icon(I::Plus, 13.0, P::accent()))
                    .child(tm(
                        store.t("notebookActionNewSubfolder"),
                        12.0,
                        P::accent(),
                    )),
                );
            }
            col = col.child(ui_col(2.0).w_full().child(sub_hdr).child(sub_card));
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
                                    15.0,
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
                12.0,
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
                        .oarchat_vertical_scroll(true)
                        .fading_edge_length(|| vertical_feed_fade(K_VERTICAL_FEED_FADE_PT))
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
                    13.0,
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
        // Lookup strictly by ID (NEVER filter out trashed or single-locked notes)
        // because Detail is the sole mobile host for the single-note lock gate and
        // trash banner / restore UI (W5-01).
        let Some(note) = active_id.and_then(|id| {
            nb.notes
                .with_untracked(|all| all.iter().find(|n| n.id == id).cloned())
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
        let is_owner = store
            .current_user_id
            .get_untracked()
            .is_none_or(|me| me == note.owner_id);
        let is_ch_scope = note.scope == "channel";
        let scope_name = if is_ch_scope {
            note.channel_id
                .and_then(|cid| {
                    store.channels.with_untracked(|chs| {
                        chs.iter().find(|c| c.id == cid).map(|c| c.name.clone())
                    })
                })
                .unwrap_or_else(|| "general".to_string())
        } else {
            store.tr("notebookScopePrivate")
        };
        let header_title = if trashed {
            e2ee_title_preview(&note, store)
        } else if is_ch_scope {
            format!("# {scope_name}")
        } else {
            scope_name.clone()
        };
        let folder_leaf = if !trashed {
            note.folder_id.and_then(|fid| {
                nb.folders.with_untracked(|fs| {
                    NotebookClientState::folder_path_in(fs, fid)
                        .last()
                        .map(|leaf| {
                            (
                                leaf.payload.name.clone(),
                                nb_ctx::folder_color_adaptive(leaf.payload.color),
                            )
                        })
                })
            })
        } else {
            None
        };
        let show_mobile_relock = !editing && !trashed && !locked_hidden && note.is_locked;
        let use_leading_align = editing || show_mobile_relock;
        let e2ee_sub = if locked_hidden {
            store.tr("notebookLockedBadge")
        } else if is_ch_scope {
            store.tr_plural("notebookE2eeChannelBadge", note.member_count.max(1), &[])
        } else {
            store.tr("notebookE2eePrivateBadge")
        };

        let make_header_crumb_row = |centered: bool| -> AnyElement {
            if trashed {
                let mut t = ui_txt(header_title.clone(), 14.0, FontWeight::SEMIBOLD, P::ink())
                    .w_full()
                    .min_w(px(0.0))
                    .line_height(px(18.0))
                    .truncate();
                if centered {
                    t = t.text_center();
                }
                return t.into_element();
            }
            let has_folder = folder_leaf.is_some();
            let mut row = ui_row(4.0)
                .max_w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .items_center()
                .child(tide_icon(
                    if is_ch_scope { I::Hash } else { I::Lock },
                    12.0,
                    if is_ch_scope { P::accent() } else { P::ink3() },
                ))
                .child(
                    ui_txt(
                        scope_name.clone(),
                        13.5,
                        if has_folder {
                            FontWeight::MEDIUM
                        } else {
                            FontWeight::SEMIBOLD
                        },
                        if has_folder { P::ink2() } else { P::ink() },
                    )
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .line_height(px(18.0))
                    .truncate(),
                );
            if let Some((ref fname, fcolor)) = folder_leaf {
                row = row
                    .child(tide_icon(I::ChevronRight, 11.5, P::ink4()))
                    .child(tide_icon(I::Folder, 12.0, fcolor))
                    .child(
                        ui_txt(fname.clone(), 13.5, FontWeight::SEMIBOLD, P::ink())
                            .flex_shrink(1.0)
                            .min_w(px(0.0))
                            .line_height(px(18.0))
                            .truncate(),
                    );
            }
            if centered {
                row = row.justify_center();
            }
            row.into_element()
        };

        let toggle_edit = move || {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            nb.toc_popover_open.set(false);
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
        };

        let back_btn = center_v(with_icon_btn_feedback_store(
            ui_pressable("rail-mobile-back", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                nb.toc_popover_open.set(false);
                store.pop_mobile_screen(move || {
                    if !store.notebook.step_back_mobile() {
                        store.rail_view.set(RV::Home);
                    }
                });
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD)),
            store,
        ))
        .child(tide_icon(I::ArrowLeft, 20.0, P::ink2()));

        let center_col = if editing || trashed {
            let center_sub: AnyElement = if editing {
                ui_row(5.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::green_dot()),
                    )
                    .child(
                        tc(
                            move || match nb.sync_status.get() {
                                NotebookSyncStatus::Synced => store.tr("notebookSynced"),
                                NotebookSyncStatus::Syncing => store.tr("notebookSyncing"),
                                NotebookSyncStatus::OfflineSaved => {
                                    store.tr("notebookOfflineSaved")
                                }
                            },
                            T::MICRO,
                            P::ink3(),
                        )
                        .line_height(px(14.0)),
                    )
                    .into_element()
            } else {
                tc(store.t("notebookTrashBanner"), T::MICRO, P::ink3())
                    .line_height(px(14.0))
                    .truncate()
                    .into_element()
            };
            let mut col = ui_col(1.5)
                .test_id("nb-m-header-title-col")
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .justify_center();
            col = if use_leading_align {
                col.items_start().pl(px(2.0))
            } else {
                col.items_center()
            };
            col.child(make_header_crumb_row(!use_leading_align))
                .child(center_sub)
                .into_element()
        } else {
            // Make the entire header block (breadcrumb + E2EE badge) pressable
            // with >= 44pt height so tapping the E2EE indicator meets touch target rules.
            let mut sub_row = ui_row(4.0)
                .max_w_full()
                .min_w(px(0.0))
                .overflow_hidden()
                .items_center()
                .child(tide_icon(
                    if locked_hidden { I::Lock } else { I::Shield },
                    11.0,
                    if locked_hidden {
                        P::amber_text()
                    } else {
                        P::green()
                    },
                ))
                .child(
                    tc(
                        e2ee_sub,
                        T::MICRO,
                        if locked_hidden {
                            P::amber_text()
                        } else {
                            P::ink3()
                        },
                    )
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .line_height(px(14.0))
                    .truncate(),
                );
            if !use_leading_align {
                sub_row = sub_row.justify_center();
            }
            let mut pill = ui_pressable("nb-ed-e2ee-pill", move || {
                store.trigger_haptic(nsh_core::Haptic::Selection);
                store.overlay.set(Some(Ov::NotebookSecurity));
            })
            .flex_1()
            .min_w(px(0.0))
            .min_h(px(44.0))
            .overflow_hidden()
            .flex_col()
            .gap(px(1.5))
            .justify_center()
            .active(|s| s.opacity(0.76));
            pill = if use_leading_align {
                pill.items_start().pl(px(2.0))
            } else {
                pill.items_center()
            };
            pill.child(make_header_crumb_row(!use_leading_align))
                .child(sub_row)
                .into_element()
        };

        let relock_btn = when(
            move || show_mobile_relock,
            move || {
                ui_pressable("nb-m-relock-btn", move || {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    notebook_api::relock_single_note(store, nid);
                })
                .flex_shrink_0()
                .w(px(44.0))
                .h(px(44.0))
                .items_center()
                .justify_center()
                .active(|s| s.opacity(0.82).scale(0.95))
                .child(
                    center_v(
                        view()
                            .w(px(32.0))
                            .h(px(32.0))
                            .rounded(px(R::SM))
                            .bg(P::amber_soft())
                            .border_1()
                            .border_color(P::amber_border()),
                    )
                    .child(tide_icon(I::Lock, 15.0, P::amber_text())),
                )
            },
        );

        let done_btn = when(
            move || editing,
            move || {
                ui_pressable("nb-m-edit-toggle", toggle_edit)
                    .flex_shrink_0()
                    .min_w(px(44.0))
                    .min_h(px(44.0))
                    .items_center()
                    .justify_center()
                    .active(|s| s.opacity(0.84).scale(0.96))
                    .child(
                        view()
                            .h(px(32.0))
                            .px(px(14.0))
                            .rounded(px(R::FULL))
                            .bg(P::brand_surface())
                            .items_center()
                            .justify_center()
                            .child(
                                ui_txt(
                                    store.t("notebookDoneBtn"),
                                    13.0,
                                    FontWeight::SEMIBOLD,
                                    P::on_brand(),
                                )
                                .line_height(px(18.0)),
                            ),
                    )
            },
        );

        let more_btn = with_icon_btn_feedback_store(
            ui_pressable("nb-m-detail-more", move || {
                nb.toc_popover_open.set(false);
                store.overlay.set(Some(Ov::NotebookMoreSheet(nid)));
            })
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(R::MD)),
            store,
        );
        let more_btn = center_v(more_btn).child(tide_icon(I::MoreHoriz, 19.0, P::ink2()));

        let header = ui_row(4.0)
            .test_id("notebook-detail-header")
            .flex_shrink_0()
            .w_full()
            .h(move || px(K_MOBILE_TOP_BAR_HEIGHT + store.viewport_chrome_memo.get().safe_top))
            .pt(move || px(store.viewport_chrome_memo.get().safe_top))
            .pl(move || px(4.0 + store.viewport_chrome_memo.get().safe_left))
            .pr(move || px(6.0 + store.viewport_chrome_memo.get().safe_right))
            .bg(P::surface())
            .border_b_1()
            .border_color(P::line())
            .items_center()
            .justify_between()
            .overflow_hidden()
            .child(back_btn)
            .child(center_col)
            .child(
                ui_row(2.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(relock_btn)
                    .child(done_btn)
                    .child(more_btn),
            );

        let body = if locked_hidden {
            render_single_note_lock_gate(store, &note, true)
        } else if is_md_source {
            render_markdown_source_canvas(store, &note, true)
        } else {
            render_document_canvas(store, &note, true, editing)
        };

        // Mobile Read Mode: Floating Liquid Glass Action Capsule
        // (1:1 visual parity with OarChat's flagship Mobile 4-Tab Liquid Glass Dock)
        let note_starred = note.is_starred;
        let share_scope = note.scope.clone();
        let share_ch = note.channel_id;
        let read_glass_dock = when(
            move || !editing && !trashed && !locked_hidden,
            move || {
                let share_scope_outer = share_scope.clone();
                let capsule = dynamic(move || {
                    let is_dark = match store.theme.get() {
                        crate::state::ThemePreference::Dark => true,
                        crate::state::ThemePreference::Light => false,
                        crate::state::ThemePreference::System => dark(),
                    };
                    let toc_btn = center_v(
                        ui_pressable("nb-m-dock-toc", move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            let next = !nb.toc_popover_open.get_untracked();
                            nb.toc_popover_open.set(next);
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(22.0))
                        .active(|s| s.bg(P::subtle()).scale(0.94)),
                    )
                    .child(tide_icon(I::ListBulleted, 18.0, P::ink2()));

                    let star_btn = center_v(
                        ui_pressable("nb-m-dock-star", move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            notebook_api::toggle_note_star(store, nid);
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(22.0))
                        .active(|s| s.bg(P::subtle()).scale(0.94)),
                    )
                    .child(tide_icon(
                        I::Star,
                        18.0,
                        if note_starred { P::amber() } else { P::ink2() },
                    ));

                    let mut left_cluster = ui_row(2.0)
                        .flex_shrink_0()
                        .items_center()
                        .child(toc_btn)
                        .child(star_btn);

                    if is_owner {
                        let s_scope = share_scope_outer.clone();
                        let share_member_cnt = if is_ch_scope && note.member_count > 0 {
                            Some(note.member_count)
                        } else {
                            None
                        };
                        let share_visual: AnyElement = if is_ch_scope {
                            let mut pill = ui_row(4.0)
                                .h(px(34.0))
                                .px(px(10.0))
                                .rounded(px(17.0))
                                .bg(P::accent_soft())
                                .border_1()
                                .border_color(P::accent_border())
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Share, 15.5, P::accent()));
                            if let Some(cnt) = share_member_cnt {
                                pill = pill.child(
                                    ui_txt(
                                        cnt.to_string(),
                                        12.0,
                                        FontWeight::SEMIBOLD,
                                        P::accent(),
                                    )
                                    .line_height(px(15.0))
                                    .tabular_nums(),
                                );
                            }
                            pill.into_element()
                        } else {
                            tide_icon(I::Share, 17.5, P::ink2()).into_element()
                        };
                        let share_btn = center_v(
                            ui_pressable("nb-m-dock-share", move || {
                                store.trigger_haptic(nsh_core::Haptic::Selection);
                                nb.toc_popover_open.set(false);
                                nb.share_selected_scope.set(s_scope.clone());
                                nb.share_selected_channel_id.set(
                                    share_ch.or_else(|| {
                                        Some(store.active_channel_id.get_untracked())
                                    }),
                                );
                                nb.share_send_card.set(true);
                                store.overlay.set(Some(Ov::NotebookShare(nid)));
                            })
                            .min_w(px(44.0))
                            .h(px(44.0))
                            .rounded(px(22.0))
                            .active(|s| s.bg(P::subtle()).scale(0.94)),
                        )
                        .child(share_visual);
                        left_cluster = left_cluster.child(share_btn);
                    }

                    // Single Primary Focus CTA on mobile read screen
                    let edit_cta = ui_pressable("nb-m-edit-toggle", toggle_edit)
                        .flex_shrink_0()
                        .min_h(px(44.0))
                        .flex_row()
                        .items_center()
                        .justify_center()
                        .active(|s| s.opacity(0.86).scale(0.96))
                        .child(
                            ui_row(6.0)
                                .h(px(42.0))
                                .px(px(18.0))
                                .rounded(px(21.0))
                                .bg(P::brand_surface())
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Edit, 15.0, P::on_brand()))
                                .child(
                                    ui_txt(
                                        store.t("notebookEditBtn"),
                                        14.0,
                                        FontWeight::SEMIBOLD,
                                        P::on_brand(),
                                    )
                                    .line_height(px(18.0)),
                                ),
                        );

                    let dock_inner = ui_row(4.0)
                        .w_full()
                        .h(px(54.0))
                        .pl(px(8.0))
                        .pr(px(6.0))
                        .items_center()
                        .justify_between()
                        .child(left_cluster)
                        .child(edit_cta);

                    let (lg_l, lg_d) = (
                        LiquidGlassSpec::palette(false),
                        LiquidGlassSpec::palette(true),
                    );
                    let glass_top = oarchat_ui::adaptive(lg_l.top_tint, lg_d.top_tint);
                    let glass_bot = oarchat_ui::adaptive(lg_l.bottom_tint, lg_d.bottom_tint);
                    let glass_border =
                        oarchat_ui::adaptive(lg_l.outer_hairline, lg_d.outer_hairline);
                    let glass_rim = oarchat_ui::adaptive(lg_l.rim_top_left, lg_d.rim_top_left);

                    let spec: BoxShadowSpec = if is_dark {
                        LiquidGlassSpec::DARK_OUTER_SHADOW
                    } else {
                        LiquidGlassSpec::LIGHT_OUTER_SHADOW
                    };
                    let glass_shadow = [BoxShadow {
                        offset_x: px(spec.offset_x),
                        offset_y: px(spec.offset_y),
                        blur: px(spec.blur_radius),
                        spread: px(spec.spread_radius),
                        color: nsh_core::Color::from(oarchat_ui::to_nsh_color(spec.color)),
                        inset: false,
                    }];

                    view()
                        .test_id("nb-m-read-glass-dock")
                        .relative()
                        .w_full()
                        .max_w(px(440.0))
                        .rounded(px(LiquidGlassSpec::BORDER_RADIUS_PX))
                        .backdrop_blur(px(LiquidGlassSpec::BLUR_SIGMA))
                        .backdrop_material(BackdropMaterial::Thin)
                        .bg_linear_to_b()
                        .gradient_from(glass_top)
                        .gradient_to(glass_bot)
                        .border_1()
                        .border_color(glass_border)
                        .shadow(glass_shadow)
                        .overflow_hidden()
                        .child(
                            view()
                                .absolute()
                                .top(px(0.0))
                                .left(px(18.0))
                                .right(px(18.0))
                                .h(px(1.0))
                                .bg(glass_rim)
                                .pointer_events(PointerEvents::None),
                        )
                        .child(dock_inner)
                });

                view()
                    .absolute()
                    .left(move || px(12.0 + store.viewport_chrome_memo.get().safe_left))
                    .right(move || px(12.0 + store.viewport_chrome_memo.get().safe_right))
                    .bottom(move || {
                        px(store.viewport_chrome_memo.get().safe_bottom.max(10.0) + 12.0)
                    })
                    .pointer_events(PointerEvents::BoxNone)
                    .items_center()
                    .child(capsule)
            },
        );

        // Mobile TOC Bottom Sheet (opened by tapping `nb-m-dock-toc` in Liquid Glass dock)
        let mobile_toc_sheet = when(
            move || nb.toc_popover_open.get() && !trashed && !locked_hidden,
            move || {
                let vp = store.viewport.get_untracked();
                let close = move || nb.toc_popover_open.set(false);
                let headings: Vec<(String, String)> = nb.notes.with_untracked(|all| {
                    all.iter()
                        .find(|n| n.id == nid)
                        .map_or_else(Vec::new, |n| n.payload.headings())
                });
                let mut spec = BottomSheetSpec::new("nb-m-toc-sheet").header(
                    SheetHeader::with_icon(
                        I::ListBulleted,
                        SheetBadgeTone::Accent,
                        store.tr("notebookTocTitle"),
                        None,
                        Some("nb-m-toc-close".to_string()),
                        store.tr("close"),
                    ),
                );
                if headings.is_empty() {
                    spec = spec.group(vec![
                        SheetRow::action(
                            "nb-m-toc-empty",
                            I::FileText,
                            store.tr("notebookTocEmpty"),
                            close,
                        )
                        .with_muted(true),
                    ]);
                } else {
                    let rows = headings
                        .into_iter()
                        .enumerate()
                        .map(|(idx, (hid, htxt))| {
                            SheetRow::action(
                                format!("nb-m-toc-item-{idx}"),
                                I::Heading,
                                htxt,
                                move || {
                                    store.trigger_haptic(nsh_core::Haptic::Selection);
                                    close();
                                    nb.request_focus_block(hid.clone());
                                },
                            )
                        })
                        .collect();
                    spec = spec.group(rows);
                }
                oarchat_bottom_sheet_overlay(
                    None,
                    Some("nb-m-toc-scrim"),
                    spec,
                    vp,
                    move || {
                        let c = store.viewport_chrome_memo.get();
                        (c.safe_left, c.safe_right, c.safe_bottom)
                    },
                    close,
                )
            },
        );

        // Mobile Edit Mode: Frameless Keyboard Accessory Bar (Apple Notes / Craft touch-native)
        let fmt_bar = when(
            move || editing,
            move || {
                if is_md_source {
                    let md_mbtn = |id: &'static str, lbl: String, snippet_key: &'static str| {
                        ui_pressable(id, move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            let snip = store.tr(snippet_key);
                            notebook_api::append_markdown_source_snippet(store, nid, &snip);
                        })
                        .min_w(px(44.0))
                        .min_h(px(44.0))
                        .px(px(10.0))
                        .rounded(px(R::SM))
                        .bg(P::transparent())
                        .active(|s| s.bg(P::well()))
                        .items_center()
                        .justify_center()
                        .child(
                            tm(lbl, T::CAPTION, P::ink2())
                                .font_family(oarchat_theme::TideFontFamilies::MONO),
                        )
                    };
                    let mode_pin = view()
                        .flex_shrink_0()
                        .pl(px(8.0))
                        .border_l_1()
                        .border_color(P::line())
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
                            .flex_row()
                            .items_center()
                            .active(|s| s.opacity(0.82))
                            .child(
                                ui_row(4.0)
                                    .h(px(28.0))
                                    .px(px(9.0))
                                    .rounded(px(7.0))
                                    .bg(P::surface())
                                    .border_1()
                                    .border_color(P::line_strong())
                                    .items_center()
                                    .child(tide_icon(I::LayoutGrid, 13.0, P::ink()))
                                    .child(
                                        ui_txt(
                                            store.t("notebookModeRich"),
                                            11.0,
                                            FontWeight::SEMIBOLD,
                                            P::ink(),
                                        )
                                        .line_height(px(15.0)),
                                    ),
                            ),
                        );
                    return view()
                        .test_id("nb-m-kbd-bar")
                        .w_full()
                        .bg(P::sheet_bg())
                        .border_t_1()
                        .border_color(P::line())
                        .pb(move || px(store.viewport_chrome_memo.get().safe_bottom))
                        .child(
                            ui_row(4.0)
                                .w_full()
                                .px(px(8.0))
                                .py(px(3.0))
                                .items_center()
                                .child(
                                    view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                                        scroll()
                                            .w_full()
                                            .horizontal()
                                            .bounces(false)
                                            .oarchat_horizontal_scroll()
                                            .scrollbar(ScrollbarSetting::Hidden)
                                            .child(
                                                ui_row(2.0)
                                                    .items_center()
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
                                                        center_v(
                                                            ui_pressable("nb-m-md-img", move || {
                                                                store.trigger_haptic(
                                                                    nsh_core::Haptic::Selection,
                                                                );
                                                                notebook_api::pick_and_insert_encrypted_images(
                                                                    store, nid,
                                                                );
                                                            })
                                                            .w(px(44.0))
                                                            .h(px(44.0))
                                                            .rounded(px(R::SM))
                                                            .active(|s| s.bg(P::well())),
                                                        )
                                                        .child(tide_icon(I::Image, 18.0, P::ink2())),
                                                    ),
                                            ),
                                    ),
                                )
                                .child(mode_pin),
                        );
                }

                let frameless_ic = |id: &'static str, ic: I, f: Box<dyn Fn() + 'static>| {
                    center_v(
                        ui_pressable(id, move || {
                            store.trigger_haptic(nsh_core::Haptic::Selection);
                            f();
                        })
                        .w(px(44.0))
                        .h(px(44.0))
                        .rounded(px(R::SM))
                        .bg(P::transparent())
                        .active(|s| s.bg(P::well())),
                    )
                    .child(tide_icon(ic, 18.0, P::ink2()))
                };

                let left_plus = center_v(
                    ui_pressable("nb-m-fmt-p", move || {
                        store.trigger_haptic(nsh_core::Haptic::Selection);
                        notebook_api::insert_block_into_note(store, nid, "paragraph");
                    })
                    .flex_shrink_0()
                    .w(px(44.0))
                    .h(px(44.0))
                    .rounded(px(R::SM))
                    .active(|s| s.opacity(0.82)),
                )
                .child(
                    center_v(
                        view()
                            .w(px(30.0))
                            .h(px(30.0))
                            .rounded(px(R::SM))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border()),
                    )
                    .child(tide_icon(I::Plus, 16.0, P::accent())),
                );

                let right_mode = view()
                    .flex_shrink_0()
                    .pl(px(8.0))
                    .border_l_1()
                    .border_color(P::line())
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
                        .flex_row()
                        .items_center()
                        .active(|s| s.opacity(0.82))
                        .child(
                            center_v(
                                view()
                                    .h(px(28.0))
                                    .px(px(9.0))
                                    .rounded(px(7.0))
                                    .bg(P::surface())
                                    .border_1()
                                    .border_color(P::line_strong()),
                            )
                            .child(
                                ui_txt(
                                    store.t("notebookModeMdShort"),
                                    11.0,
                                    FontWeight::SEMIBOLD,
                                    P::ink(),
                                )
                                .font_family(oarchat_theme::TideFontFamilies::MONO)
                                .line_height(px(15.0)),
                            ),
                        ),
                    );

                view()
                    .test_id("nb-m-kbd-bar")
                    .w_full()
                    .bg(P::sheet_bg())
                    .border_t_1()
                    .border_color(P::line())
                    .pb(move || px(store.viewport_chrome_memo.get().safe_bottom))
                    .child(
                        ui_row(4.0)
                            .w_full()
                            .px(px(8.0))
                            .py(px(3.0))
                            .items_center()
                            .child(left_plus)
                            .child(
                                view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                                    scroll()
                                        .w_full()
                                        .horizontal()
                                        .bounces(false)
                                        .oarchat_horizontal_scroll()
                                        .scrollbar(ScrollbarSetting::Hidden)
                                        .child(
                                            ui_row(2.0)
                                                .items_center()
                                                .child(frameless_ic(
                                                    "nb-m-fmt-h2",
                                                    I::Heading,
                                                    Box::new(move || {
                                                        notebook_api::insert_block_into_note(
                                                            store, nid, "h2",
                                                        )
                                                    }),
                                                ))
                                                .child(frameless_ic(
                                                    "nb-m-fmt-todo",
                                                    I::ListChecks,
                                                    Box::new(move || {
                                                        notebook_api::insert_block_into_note(
                                                            store, nid, "todo",
                                                        )
                                                    }),
                                                ))
                                                .child(frameless_ic(
                                                    "nb-m-fmt-img",
                                                    I::Image,
                                                    Box::new(move || {
                                                        notebook_api::pick_and_insert_encrypted_images(
                                                            store, nid,
                                                        )
                                                    }),
                                                ))
                                                .child(frameless_ic(
                                                    "nb-m-fmt-code",
                                                    I::Code,
                                                    Box::new(move || {
                                                        notebook_api::insert_block_into_note(
                                                            store, nid, "code",
                                                        )
                                                    }),
                                                ))
                                                .child(frameless_ic(
                                                    "nb-m-fmt-quote",
                                                    I::Quote,
                                                    Box::new(move || {
                                                        notebook_api::insert_block_into_note(
                                                            store, nid, "quote",
                                                        )
                                                    }),
                                                ))
                                                .child(frameless_ic(
                                                    "nb-m-tag-btn",
                                                    I::Hash,
                                                    Box::new(move || {
                                                        nb.open_tag_editor(nid);
                                                    }),
                                                ))
                                                .child(if block_count > 1 {
                                                    frameless_ic(
                                                        "nb-m-reorder-btn",
                                                        I::ArrowUpDown,
                                                        Box::new(move || {
                                                            nb.mobile_selection.set(None);
                                                            nb.mobile_reordering.set(true);
                                                        }),
                                                    )
                                                } else {
                                                    view()
                                                }),
                                        ),
                                ),
                            )
                            .child(right_mode),
                    )
            },
        );

        view()
            .relative()
            .size_full()
            .flex_col()
            .bg(P::surface())
            .child(header)
            .child(body)
            .child(read_glass_dock)
            .child(nb_ctx::render_mobile_selection_pill(store, nid))
            .child(fmt_bar)
            .child(mobile_toc_sheet)
    }))
}
