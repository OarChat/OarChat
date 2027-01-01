use super::*;

pub(super) fn render_desktop_notebook_surface(store: ClientStore) -> View {
    let nb = store.notebook;
    // Ensure any stale mobile folder drill-in ID is cleared when entering the
    // desktop layout so desktop New Note / Import always follow `scope_filter` (#070).
    if nb.mobile_active_folder_id.with_untracked(Option::is_some) {
        nsh_core::element::after_answer(move || nb.mobile_active_folder_id.set(None));
    }
    let is_three_pane = computed(move || {
        let vp = store.viewport.get();
        let fold = store.fold_geometry.get();
        vp.width >= oarchat_ui::K_THREE_PANE_BREAKPOINT
            && !matches!(fold.posture, oarchat_ui::FoldPosture::BookVertical { .. })
    });

    let dir_pane_docked = when(
        move || !nb.focus_mode.get() && is_three_pane.get(),
        move || render_desktop_directory_pane(store),
    );
    let list_pane_docked = when(
        move || !nb.focus_mode.get(),
        move || render_desktop_list_pane(store),
    );
    let dir_drawer_overlay = when(
        move || !is_three_pane.get() && !nb.focus_mode.get() && nb.desktop_dir_drawer_open.get(),
        move || {
            let key_opts = KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            };
            on_key_with("escape", key_opts, move |_| {
                if nb.desktop_dir_drawer_open.get_untracked()
                    && store.overlay.with_untracked(Option::is_none)
                    && nb.context_menu.with_untracked(Option::is_none)
                {
                    nb.desktop_dir_drawer_open.set(false);
                }
            });
            view()
                .absolute()
                .inset_0()
                .flex_row()
                .child(
                    view()
                        .test_id("nb-dir-drawer-backdrop")
                        .absolute()
                        .inset_0()
                        .bg(P::backdrop())
                        .on_press(move |_: &PressEvent| nb.desktop_dir_drawer_open.set(false)),
                )
                .child(
                    view()
                        .relative()
                        .h_full()
                        .shadow_lg()
                        .child(render_desktop_directory_pane(store)),
                )
        },
    );

    ui_row(0.0)
        .test_id("notebook-desktop-workspace")
        .relative()
        .flex_1()
        .size_full()
        .min_w(px(0.0))
        .min_h(px(0.0))
        .child(dir_pane_docked)
        .child(list_pane_docked)
        .child(render_desktop_editor_pane(store))
        .child(dir_drawer_overlay)
}

#[derive(Clone, PartialEq, Eq)]
pub(super) struct DesktopDirStats {
    all: usize,
    unfiled: usize,
    private: usize,
    channel_all: usize,
    starred: usize,
    locked: usize,
    trash: usize,
    folder_counts: std::collections::HashMap<Uuid, usize>,
    linked_channels: Vec<(Uuid, String, usize)>,
    all_tags: Vec<String>,
}

pub(super) fn render_desktop_directory_pane(store: ClientStore) -> View {
    let nb = store.notebook;
    let dir_hover_gate = new_scroll_hover_gate();

    // Single structural O(F + N) memo for directory counts, folder counts,
    // linked channels, and tags: subscribes ONLY to `struct_rev`,
    // equality-filtered `notes_len_memo`, `folders`, and `store.channels`
    // (borrowed, zero cloning) — never re-scans on keystrokes (#071, W5-04).
    let dir_stats_memo = computed(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes_len_memo.get();
        let ordered_reg_chs = store.ordered_regular_channels();
        nb.folders.with(|fs| {
            nb.notes.with_untracked(|notes| {
                let mut all = 0usize;
                let mut unfiled = 0usize;
                let mut private = 0usize;
                let mut channel_all = 0usize;
                let mut starred = 0usize;
                let mut locked = 0usize;
                let mut trash = 0usize;
                let mut ch_counts: std::collections::HashMap<Uuid, usize> =
                    std::collections::HashMap::new();
                let mut tags_set = std::collections::BTreeSet::new();

                for n in notes {
                    if n.is_trashed() {
                        trash += 1;
                        continue;
                    }
                    all += 1;
                    if n.folder_id.is_none() {
                        unfiled += 1;
                    }
                    if n.scope == "private" {
                        private += 1;
                    } else if n.scope == "channel" {
                        channel_all += 1;
                        if let Some(cid) = n.channel_id {
                            *ch_counts.entry(cid).or_insert(0) += 1;
                        }
                    }
                    if n.is_starred {
                        starred += 1;
                    }
                    if n.is_locked {
                        locked += 1;
                    }
                    for t in &n.payload.tags {
                        tags_set.insert(t.clone());
                    }
                }
                let folder_counts = NotebookClientState::folder_recursive_counts_in(fs, notes);
                let linked_channels = ordered_reg_chs
                    .iter()
                    .filter_map(|c| {
                        let cnt = ch_counts.get(&c.id).copied().unwrap_or(0);
                        (cnt > 0).then(|| (c.id, c.name.clone(), cnt))
                    })
                    .collect();
                DesktopDirStats {
                    all,
                    unfiled,
                    private,
                    channel_all,
                    starred,
                    locked,
                    trash,
                    folder_counts,
                    linked_channels,
                    all_tags: tags_set.into_iter().collect(),
                }
            })
        })
    });

    let dir_row = move |id: &'static str,
                        ic: I,
                        lbl_key: &'static str,
                        target: NotebookScopeFilter,
                        count_fn: fn(&DesktopDirStats) -> usize| {
        let touch = store.viewport.get_untracked().is_touch;
        let row_h = if touch { 44.0 } else { 32.0 };
        let active = computed(move || {
            nb.scope_filter.get() == target && nb.tag_filter.with(Option::is_none)
        });
        let hov = signal(false);
        let row_uid = Uuid::new_v4();
        let pill_id = format!("{id}-active-pill");
        let pill = when(
            move || active.get(),
            move || {
                view()
                    .test_id(&pill_id)
                    .absolute()
                    .inset_0()
                    .rounded(px(8.5))
                    .bg(P::active_pill())
                    .border_1()
                    .border_color(P::line())
                    .shadow_2xs()
                    .pointer_events(nsh_core::PointerEvents::None)
            },
        );
        let btn = ui_pressable(id, move || {
            notebook_api::flush_markdown_source_if_active(store, None);
            nb.mobile_active_folder_id.set(None);
            nb.scope_filter.set(target);
            nb.tag_filter.set(None);
            nb.desktop_dir_drawer_open.set(false);
            nb.sync_active_note_to_filtered();
        })
        .relative()
        .w_full()
        .h(px(row_h))
        .px(px(10.0))
        .rounded(px(8.5))
        .bg(move || {
            if !active.get() && !touch && hov.get() {
                P::subtle()
            } else {
                P::transparent()
            }
        })
        .on_mouse_enter(move |_: &MouseEvent| {
            if !touch {
                dir_hover_gate.enter_item(row_uid, hov);
            }
        })
        .on_mouse_leave(move |_: &MouseEvent| {
            if !touch {
                dir_hover_gate.leave_item(row_uid, hov);
            }
        })
        .active(|s| s.opacity(0.86))
        .flex_row()
        .items_center()
        .justify_between();

        let cnt_txt = move || dir_stats_memo.with(count_fn).to_string();
        let label_el = view()
            .flex_1()
            .min_w(px(0.0))
            .overflow_hidden()
            .child(dynamic(move || {
                let a = active.get() as usize;
                ui_txt(
                    store.t(lbl_key),
                    T::SUBHEAD,
                    [FontWeight::NORMAL, FontWeight::SEMIBOLD][a],
                    [P::ink2(), P::ink()][a],
                )
                .w_full()
                .min_w(px(0.0))
                .truncate()
            }));
        btn.child(pill)
            .child(
                ui_row(8.0)
                    .flex_1()
                    .min_w(px(0.0))
                    .overflow_hidden()
                    .items_center()
                    .child(tide_icon(ic, 14.5, move || {
                        [P::ink3(), P::ink()][active.get() as usize]
                    }))
                    .child(label_el),
            )
            .child(
                tm(cnt_txt, T::MICRO, move || {
                    [P::ink3(), P::ink2()][active.get() as usize]
                })
                .flex_shrink_0()
                .tabular_nums(),
            )
    };

    let unfiled_row = {
        let mut row = dir_row(
            "nb-scope-unfiled",
            I::Inbox,
            "notebookScopeUnfiled",
            NotebookScopeFilter::Unfiled,
            |s| s.unfiled,
        );
        let drop_hl = when(
            move || nb.drag_hover_folder.get() == Some(None),
            move || {
                view()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.5))
                    .bg(P::accent_soft())
                    .border_1()
                    .border_color(P::accent_border())
                    .pointer_events(PointerEvents::None)
            },
        );
        row = row
            .child(drop_hl)
            .can_drop(CanDrop::new(|val: &DragValue| {
                val.downcast_ref::<nb_ctx::NotebookNoteDragPayload>()
                    .is_some()
            }))
            .on_drag_over(move |ev: &DragEvent| {
                if ev
                    .value
                    .downcast_ref::<nb_ctx::NotebookNoteDragPayload>()
                    .is_some()
                    && nb.drag_hover_folder.get_untracked() != Some(None)
                {
                    nb.drag_hover_folder.set(Some(None));
                }
            })
            .on_drag_leave(move |_: &DragEvent| {
                if nb.drag_hover_folder.get_untracked() == Some(None) {
                    nb.drag_hover_folder.set(None);
                }
            })
            .on_drop(move |ev: &DragEvent| {
                nb.drag_hover_folder.set(None);
                nb.dragging_note_id.set(None);
                if let Some(payload) = ev.value.downcast_ref::<nb_ctx::NotebookNoteDragPayload>() {
                    notebook_api::move_note_to_folder(store, payload.note_id, None);
                }
            });
        row
    };

    let scopes = ui_col(2.0)
        .w_full()
        .child(dir_row(
            "nb-scope-all",
            I::BookOpen,
            "notebookScopeAll",
            NotebookScopeFilter::All,
            |s| s.all,
        ))
        .child(unfiled_row)
        .child(dir_row(
            "nb-scope-private",
            I::Lock,
            "notebookScopePrivate",
            NotebookScopeFilter::Private,
            |s| s.private,
        ))
        .child(dir_row(
            "nb-scope-channel",
            I::Users,
            "notebookScopeChannel",
            NotebookScopeFilter::ChannelAll,
            |s| s.channel_all,
        ))
        .child(dir_row(
            "nb-scope-starred",
            I::Star,
            "notebookScopeStarred",
            NotebookScopeFilter::Starred,
            |s| s.starred,
        ))
        .child(dir_row(
            "nb-scope-locked",
            I::KeyRound,
            "notebookScopeLocked",
            NotebookScopeFilter::Locked,
            |s| s.locked,
        ))
        .child(dir_row(
            "nb-scope-trash",
            I::Trash,
            "notebookScopeTrash",
            NotebookScopeFilter::Trash,
            |s| s.trash,
        ));

    let folders_section = render_desktop_folders_section(store, dir_hover_gate, dir_stats_memo);

    let linked_channels_memo = computed(move || dir_stats_memo.with(|s| s.linked_channels.clone()));
    let channels_section =
        dynamic(move || {
            let linked = linked_channels_memo.get();
            if linked.is_empty() {
                return view().key("nb-dir-channels-empty");
            }
            let mut col = ui_col(2.0)
                .key("nb-dir-channels-col")
                .w_full()
                .pt(px(10.0))
                .child(
                    view()
                        .key("nb-dir-channels-hdr")
                        .px(px(10.0))
                        .pb(px(4.0))
                        .child(tm(store.t("notebookLinkedChannels"), T::MICRO, P::ink3())),
                );
            let touch = store.viewport.get_untracked().is_touch;
            let row_h = if touch { 44.0 } else { 32.0 };
            for (cid, cname, cnt) in linked {
                let active = computed(move || {
                    nb.scope_filter.get() == NotebookScopeFilter::Channel(cid)
                        && nb.tag_filter.with(Option::is_none)
                });
                let hov = signal(false);
                let row_uid = Uuid::new_v4();
                let row =
                    ui_pressable(&format!("nb-dir-ch-{cid}"), move || {
                        notebook_api::flush_markdown_source_if_active(store, None);
                        nb.mobile_active_folder_id.set(None);
                        nb.scope_filter.set(NotebookScopeFilter::Channel(cid));
                        nb.tag_filter.set(None);
                        nb.desktop_dir_drawer_open.set(false);
                        nb.sync_active_note_to_filtered();
                    })
                    .key(format!("nb-dir-ch-{cid}"))
                    .w_full()
                    .h(px(row_h))
                    .px(px(10.0))
                    .rounded(px(8.5))
                    .border_1()
                    .bg(move || {
                        if active.get() {
                            P::active_pill()
                        } else if !touch && hov.get() {
                            P::subtle()
                        } else {
                            P::transparent()
                        }
                    })
                    .border_color(move || {
                        if active.get() {
                            P::line()
                        } else {
                            P::transparent()
                        }
                    })
                    .on_mouse_enter(move |_: &MouseEvent| {
                        if !touch {
                            dir_hover_gate.enter_item(row_uid, hov);
                        }
                    })
                    .on_mouse_leave(move |_: &MouseEvent| {
                        if !touch {
                            dir_hover_gate.leave_item(row_uid, hov);
                        }
                    })
                    .active(|s| s.opacity(0.86))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .child(
                        ui_row(7.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .items_center()
                            .child(tide_icon(I::Hash, 13.5, move || {
                                [P::ink3(), P::ink()][active.get() as usize]
                            }))
                            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                                dynamic(move || {
                                    let a = active.get() as usize;
                                    ui_txt(
                                        cname.clone(),
                                        T::SUBHEAD,
                                        [FontWeight::NORMAL, FontWeight::SEMIBOLD][a],
                                        [P::ink2(), P::ink()][a],
                                    )
                                    .w_full()
                                    .min_w(px(0.0))
                                    .truncate()
                                }),
                            )),
                    )
                    .child(
                        tm(cnt.to_string(), T::MICRO, move || {
                            [P::ink3(), P::ink2()][active.get() as usize]
                        })
                        .flex_shrink_0()
                        .tabular_nums(),
                    );
                col = col.child(row);
            }
            col
        });

    let all_tags_memo = computed(move || dir_stats_memo.with(|s| s.all_tags.clone()));
    let tags_section = dynamic(move || {
        let tags = all_tags_memo.get();
        if tags.is_empty() {
            return view().key("nb-dir-tags-empty");
        }
        let touch = store.viewport.get_untracked().is_touch;
        let chips = tags.into_iter().fold(
            view()
                .w_full()
                .flex_row()
                .flex_wrap()
                .gap(px(4.0))
                .px(px(8.0)),
            |wrap, tag| {
                let t_act = tag.clone();
                let active = computed(move || {
                    nb.tag_filter
                        .with(|cur| cur.as_deref() == Some(t_act.as_str()))
                });
                let hov = signal(false);
                let tag_uid = Uuid::new_v4();
                let t_click = tag.clone();
                let t_lbl = tag.clone();
                wrap.child(
                    ui_pressable(&format!("nb-tag-{tag}"), move || {
                        notebook_api::flush_markdown_source_if_active(store, None);
                        nb.mobile_active_folder_id.set(None);
                        let next =
                            if nb.tag_filter.get_untracked().as_deref() == Some(t_click.as_str()) {
                                None
                            } else {
                                nb.scope_filter.set(NotebookScopeFilter::All);
                                Some(t_click.clone())
                            };
                        nb.tag_filter.set(next);
                        nb.desktop_dir_drawer_open.set(false);
                        nb.sync_active_note_to_filtered();
                    })
                    .key(format!("nb-tag-{tag}"))
                    .px(px(9.0))
                    .py(px(4.0))
                    .rounded(px(R::FULL))
                    .bg(move || {
                        if active.get() {
                            P::accent_soft()
                        } else if !touch && hov.get() {
                            P::subtle()
                        } else {
                            P::surface()
                        }
                    })
                    .border_1()
                    .border_color(move || {
                        if active.get() {
                            P::accent_border()
                        } else if !touch && hov.get() {
                            P::line_strong()
                        } else {
                            P::line()
                        }
                    })
                    .on_mouse_enter(move |_: &MouseEvent| {
                        if !touch {
                            dir_hover_gate.enter_item(tag_uid, hov);
                        }
                    })
                    .on_mouse_leave(move |_: &MouseEvent| {
                        if !touch {
                            dir_hover_gate.leave_item(tag_uid, hov);
                        }
                    })
                    .active(|s| s.opacity(0.86))
                    .child(dynamic(move || {
                        let a = active.get() as usize;
                        ui_txt(
                            t_lbl.clone(),
                            T::MICRO,
                            [FontWeight::MEDIUM, FontWeight::SEMIBOLD][a],
                            [P::ink2(), P::accent()][a],
                        )
                    })),
                )
            },
        );
        ui_col(6.0)
            .key("nb-dir-tags-col")
            .w_full()
            .pt(px(10.0))
            .child(view().px(px(10.0)).child(tm(
                store.t("notebookTagsHeader"),
                T::MICRO,
                P::ink3(),
            )))
            .child(chips)
    });

    let sec_footer = ui_pressable("nb-dir-security-btn", move || {
        nb.desktop_dir_drawer_open.set(false);
        store.overlay.set(Some(Ov::NotebookSecurity));
    })
    .w_full()
    .p(px(10.0))
    .rounded(px(R::MD))
    .bg(P::surface())
    .border_1()
    .border_color(P::line())
    .shadow_2xs()
    .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
    .active(|s| s.opacity(0.86))
    .flex_row()
    .items_center()
    .gap(px(8.0))
    .child(tide_icon(I::Shield, 15.0, P::green()))
    .child(
        ui_col(2.0)
            .flex_1()
            .min_w(px(0.0))
            .child(tm(
                store.t("notebookSecurityFooterTitle"),
                T::CAPTION,
                P::ink(),
            ))
            .child(tc(store.t("notebookSecurityFooterSub"), T::MICRO, P::ink3()).truncate()),
    );

    let dir_scroll = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::canvas())
        .overflow_hidden()
        .child(
            scroll()
                .test_id("nb-dir-scroll")
                .size_full()
                .bg(P::canvas())
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                .on_scroll(move |ev: &ScrollEvent| {
                    dir_hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .child(
                    ui_col(4.0)
                        .w_full()
                        .p(px(8.0))
                        .child(scopes)
                        .child(folders_section)
                        .child(channels_section)
                        .child(tags_section),
                ),
        );

    view()
        .test_id("notebook-dir-pane")
        .w(px(224.0))
        .h_full()
        .flex_col()
        .bg(P::canvas())
        .border_r_1()
        .border_color(P::line())
        .child(
            ui_row(8.0)
                .w_full()
                .h(px(52.0))
                .px(px(14.0))
                .bg(P::canvas())
                .border_b_1()
                .border_color(P::line())
                .window_drag(true)
                .items_center()
                .justify_between()
                .child(tb(store.t("notebookTitle"), 15.0, P::ink()))
                .child(
                    ui_pressable("nb-dir-e2ee-btn", move || {
                        nb.desktop_dir_drawer_open.set(false);
                        store.overlay.set(Some(Ov::NotebookSecurity));
                    })
                    .h(px(24.0))
                    .px(px(7.0))
                    .rounded(px(R::FULL))
                    .bg(P::transparent())
                    .hover(|s| s.bg(P::subtle()))
                    .active(|s| s.opacity(0.82))
                    .tooltip(oarchat_tooltip(store.tr("notebookSecurityFooterTitle")))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(tide_icon(I::Shield, 12.0, P::green()))
                    .child(tm(
                        store.t("notebookE2eePill"),
                        T::MICRO,
                        P::ink3(),
                    )),
                ),
        )
        .child(dir_scroll)
        .child(
            view()
                .p(px(8.0))
                .bg(P::canvas())
                .border_t_1()
                .border_color(P::line())
                .child(sec_footer),
        )
}

pub(super) fn render_desktop_folders_section(
    store: ClientStore,
    dir_hover_gate: StreamHoverGate,
    dir_stats_memo: Memo<DesktopDirStats>,
) -> View {
    let nb = store.notebook;
    let touch_hdr = store.viewport.get_untracked().is_touch;
    let header = ui_row(6.0)
        .w_full()
        .pl(px(10.0))
        .pr(px(if touch_hdr { 2.0 } else { 4.0 }))
        .pb(px(4.0))
        .items_center()
        .justify_between()
        .child(tm(store.t("notebookFoldersHeader"), T::MICRO, P::ink3()))
        .child(
            center_v(
                ui_pressable("nb-dir-new-folder-btn", move || {
                    nb.desktop_dir_drawer_open.set(false);
                    nb_ctx::open_folder_editor_overlay(store, None, None, None);
                })
                .w(px(if touch_hdr { 44.0 } else { 22.0 }))
                .h(px(if touch_hdr { 44.0 } else { 22.0 }))
                .rounded(px(R::XS))
                .cursor(Cursor::Pointer)
                .bg(P::transparent())
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.80))
                .tooltip(oarchat_tooltip(store.tr("notebookFolderCreateTitle"))),
            )
            .child(tide_icon(
                I::Plus,
                if touch_hdr { 16.0 } else { 13.0 },
                P::ink3(),
            )),
        );

    let tree_body =
        dynamic(move || {
            let all_folders = nb.folders.get();
            let expanded = nb.expanded_folder_ids.get();
            let touch = store.viewport.get_untracked().is_touch;
            if all_folders.is_empty() {
                return ui_pressable("nb-dir-empty-folder-btn", move || {
                    nb.desktop_dir_drawer_open.set(false);
                    nb_ctx::open_folder_editor_overlay(store, None, None, None);
                })
                .key("nb-folders-empty")
                .w_full()
                .h(px(if touch { 44.0 } else { 32.0 }))
                .px(px(10.0))
                .rounded(px(8.5))
                .border_1()
                .border_color(P::line())
                .bg(P::transparent())
                .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
                .active(|s| s.opacity(0.84))
                .flex_row()
                .items_center()
                .gap(px(7.0))
                .overflow_hidden()
                .child(tide_icon(I::Plus, 13.0, P::ink3()))
                .child(
                    tc(store.t("notebookFolderEmptyCreate"), T::CAPTION, P::ink3())
                        .flex_1()
                        .min_w(px(0.0))
                        .truncate(),
                );
            }
            let flat = NotebookClientState::visible_folders_with_depth(&all_folders, &expanded);

            let row_h = if touch { 44.0 } else { 32.0 };
            let mut col = ui_col(2.0).key("nb-folders-col").w_full();
            for (folder, depth, has_children) in flat {
                let fid = folder.id;
                let is_expanded = expanded.contains(&fid);
                let folder_name = folder.payload.name.clone();
                let folder_color = nb_ctx::folder_color_adaptive(folder.payload.color);
                let active = computed(move || {
                    nb.scope_filter.get() == NotebookScopeFilter::Folder(fid)
                        && nb.tag_filter.with(Option::is_none)
                });
                let hov = signal(false);
                let row_uid = Uuid::new_v4();
                let indent_l = 6.0 + (depth as f32) * 14.0;

                let pill = when(
                    move || active.get(),
                    move || {
                        view()
                            .test_id(&format!("nb-folder-active-pill-{fid}"))
                            .absolute()
                            .inset_0()
                            .rounded(px(8.5))
                            .bg(P::active_pill())
                            .border_1()
                            .border_color(P::line())
                            .shadow_2xs()
                            .pointer_events(PointerEvents::None)
                    },
                );
                let drop_hl = when(
                    move || nb.drag_hover_folder.get() == Some(Some(fid)),
                    move || {
                        view()
                            .test_id(&format!("nb-folder-drop-hl-{fid}"))
                            .absolute()
                            .inset_0()
                            .rounded(px(8.5))
                            .bg(P::accent_soft())
                            .border_1()
                            .border_color(P::accent_border())
                            .pointer_events(PointerEvents::None)
                    },
                );

                let chevron = if has_children {
                    center_v(
                        ui_pressable(&format!("nb-folder-toggle-{fid}"), move || {
                            nb.toggle_folder_expanded(fid);
                        })
                        .flex_shrink_0()
                        .w(px(if touch { 44.0 } else { 16.0 }))
                        .h(px(if touch { 44.0 } else { 22.0 }))
                        .rounded(px(4.0))
                        .cursor(Cursor::Pointer)
                        .hover(|s| s.bg(P::well())),
                    )
                    .child(tide_icon(
                        if is_expanded {
                            I::ChevronDown
                        } else {
                            I::ChevronRight
                        },
                        if touch { 14.0 } else { 11.0 },
                        P::ink3(),
                    ))
                } else {
                    view().flex_shrink_0().w(px(16.0)).h(px(16.0))
                };

                let count_txt = move || {
                    dir_stats_memo
                        .with(|s| s.folder_counts.get(&fid).copied().unwrap_or(0))
                        .to_string()
                };

                // Touch tablets have no mouse hover: render an always-visible >=44pt
                // action button opening the folder actions sheet, plus long-press support (#072).
                let trailing_slot = if touch {
                    ui_row(4.0)
                        .flex_shrink_0()
                        .items_center()
                        .child(
                            tm(count_txt, T::MICRO, move || {
                                [P::ink3(), P::ink2()][active.get() as usize]
                            })
                            .tabular_nums(),
                        )
                        .child(
                            view()
                                .test_id(&format!("nb-folder-more-{fid}"))
                                .w(px(44.0))
                                .h(px(44.0))
                                .rounded(px(R::SM))
                                .items_center()
                                .justify_center()
                                .active(|s| s.bg(P::well()))
                                .on_press(move |_: &PressEvent| {
                                    store.trigger_haptic(nsh_core::Haptic::Selection);
                                    nb.desktop_dir_drawer_open.set(false);
                                    store.overlay.set(Some(Ov::NotebookFolderActionsSheet(fid)));
                                })
                                .child(tide_icon(I::MoreHoriz, 16.0, P::ink3())),
                        )
                } else {
                    let show_more = move || hov.get() || nb_ctx::is_folder_ctx_target(nb, fid);
                    let more_btn = view()
                        .test_id(&format!("nb-folder-more-{fid}"))
                        .absolute()
                        .inset_0()
                        .rounded(px(5.0))
                        .cursor(Cursor::Pointer)
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(P::well()))
                        .opacity(move || if show_more() { 1.0_f32 } else { 0.0_f32 })
                        .on_press(move |ev: &PressEvent| {
                            nb.open_context_menu(
                                NotebookContextTarget::Folder { folder_id: fid },
                                ev.page_position.x.0,
                                ev.page_position.y.0 + 6.0,
                                false,
                            );
                        })
                        .child(tide_icon(I::MoreHoriz, 13.0, P::ink3()));
                    view()
                        .relative()
                        .flex_shrink_0()
                        .w(px(24.0))
                        .h(px(22.0))
                        .items_center()
                        .justify_center()
                        .child(
                            view()
                                .opacity(move || if show_more() { 0.0_f32 } else { 1.0_f32 })
                                .pointer_events(PointerEvents::None)
                                .child(
                                    tm(count_txt, T::MICRO, move || {
                                        [P::ink3(), P::ink2()][active.get() as usize]
                                    })
                                    .tabular_nums(),
                                ),
                        )
                        .child(more_btn)
                };

                let mut row = ui_pressable(&format!("nb-folder-row-{fid}"), move || {
                    notebook_api::flush_markdown_source_if_active(store, None);
                    nb.mobile_active_folder_id.set(None);
                    nb.scope_filter.set(NotebookScopeFilter::Folder(fid));
                    nb.tag_filter.set(None);
                    if has_children {
                        nb.ensure_folder_expanded(fid);
                    }
                    nb.desktop_dir_drawer_open.set(false);
                    nb.sync_active_note_to_filtered();
                })
                .key(format!("nb-folder-row-{fid}"))
                .relative()
                .w_full()
                .h(px(row_h))
                .pl(px(indent_l))
                .pr(px(if touch { 2.0 } else { 6.0 }))
                .rounded(px(8.5))
                .bg(move || {
                    let ctx_hit = nb_ctx::is_folder_ctx_target(nb, fid);
                    if ctx_hit {
                        P::accent_soft()
                    } else if !active.get() && !touch && hov.get() {
                        P::subtle()
                    } else {
                        P::transparent()
                    }
                })
                .on_mouse_enter(move |_: &MouseEvent| {
                    if !touch {
                        dir_hover_gate.enter_item(row_uid, hov);
                    }
                })
                .on_mouse_leave(move |_: &MouseEvent| {
                    if !touch {
                        dir_hover_gate.leave_item(row_uid, hov);
                    }
                })
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    nb.open_context_menu(
                        NotebookContextTarget::Folder { folder_id: fid },
                        ev.page_position.x.0,
                        ev.page_position.y.0,
                        false,
                    );
                });
                if touch {
                    row = row.on_long_press(move |_: &PressEvent| {
                        store.trigger_haptic(nsh_core::Haptic::Impact(
                            nsh_core::HapticImpact::Medium,
                        ));
                        nb.desktop_dir_drawer_open.set(false);
                        store.overlay.set(Some(Ov::NotebookFolderActionsSheet(fid)));
                    });
                }
                let row = row
                    .can_drop(CanDrop::new(|val: &DragValue| {
                        val.downcast_ref::<nb_ctx::NotebookNoteDragPayload>()
                            .is_some()
                    }))
                    .on_drag_over(move |ev: &DragEvent| {
                        if ev
                            .value
                            .downcast_ref::<nb_ctx::NotebookNoteDragPayload>()
                            .is_some()
                            && nb.drag_hover_folder.get_untracked() != Some(Some(fid))
                        {
                            nb.drag_hover_folder.set(Some(Some(fid)));
                        }
                    })
                    .on_drag_leave(move |_: &DragEvent| {
                        if nb.drag_hover_folder.get_untracked() == Some(Some(fid)) {
                            nb.drag_hover_folder.set(None);
                        }
                    })
                    .on_drop(move |ev: &DragEvent| {
                        nb.drag_hover_folder.set(None);
                        nb.dragging_note_id.set(None);
                        if let Some(payload) =
                            ev.value.downcast_ref::<nb_ctx::NotebookNoteDragPayload>()
                        {
                            notebook_api::move_note_to_folder(store, payload.note_id, Some(fid));
                        }
                    })
                    .active(|s| s.opacity(0.86))
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(4.0))
                    .child(pill)
                    .child(drop_hl)
                    .child(
                        ui_row(5.0)
                            .flex_1()
                            .min_w(px(0.0))
                            .overflow_hidden()
                            .items_center()
                            .child(chevron)
                            .child(tide_icon(I::Folder, 14.0, folder_color))
                            .child(view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                                dynamic(move || {
                                    let a = active.get() as usize;
                                    ui_txt(
                                        folder_name.clone(),
                                        T::SUBHEAD,
                                        [FontWeight::NORMAL, FontWeight::SEMIBOLD][a],
                                        [P::ink2(), P::ink()][a],
                                    )
                                    .w_full()
                                    .min_w(px(0.0))
                                    .truncate()
                                }),
                            )),
                    )
                    .child(trailing_slot);
                col = col.child(row);
            }
            col
        });

    ui_col(2.0)
        .test_id("nb-dir-folders-section")
        .w_full()
        .pt(px(10.0))
        .child(header)
        .child(tree_body)
}

pub(super) fn render_desktop_list_pane(store: ClientStore) -> View {
    let nb = store.notebook;
    let list_hover_gate = new_scroll_hover_gate();
    let active_locked_memo = computed(move || {
        let _rev = nb.struct_rev.get();
        let _nlen = nb.notes_len_memo.get();
        nb.visible_active_note_id().is_some_and(|id| {
            nb.notes.with_untracked(|all| {
                all.iter()
                    .find(|n| n.id == id)
                    .is_some_and(DecryptedNotebookNote::is_locked_hidden)
            })
        })
    });

    let clear_search_btn = when(
        move || !nb.search_query.with(|q| q.is_empty()),
        move || {
            center_v(
                ui_pressable("nb-search-clear-btn", move || {
                    notebook_api::flush_markdown_source_if_active(store, None);
                    nb.set_search_query(String::new());
                    nb.sync_active_note_to_filtered();
                })
                .flex_shrink_0()
                .w(px(18.0))
                .h(px(18.0))
                .rounded(px(R::FULL))
                .bg(P::transparent())
                .hover(|s| s.bg(P::subtle()))
                .active(|s| s.opacity(0.80)),
            )
            .child(tide_icon(I::Close, 11.0, P::ink3()))
        },
    );

    let search_field = ui_row(6.0)
        .test_id("notebook-search-box")
        .flex_1()
        .min_w(px(0.0))
        .h(px(30.0))
        .px(px(8.0))
        .rounded(px(R::SM))
        .bg(P::surface())
        .border_1()
        .border_color(P::line())
        .hover(|s| s.border_color(P::line_strong()))
        .window_drag(false)
        .items_center()
        .child(tide_icon(I::Search, 13.5, P::ink3()))
        .child(
            input()
                .test_id("notebook-search-input")
                .flex_1()
                .min_w(px(0.0))
                .h(px(28.0))
                .bg(P::transparent())
                .value(move || nb.search_query.get())
                .placeholder(store.tr("notebookSearchPlaceholder"))
                .text_size(px(12.0))
                .text_color(P::ink())
                .on_change(move |next: &str| {
                    notebook_api::flush_markdown_source_if_active(store, None);
                    nb.set_search_query(next.to_string());
                    nb.sync_active_note_to_filtered();
                })
                .on_selection_change(move |sel: &Selection| {
                    nb.record_selection("__nb_search__", sel.start, sel.end);
                })
                .on_context_menu(move |ev: &ContextMenuEvent| {
                    nb_ctx::open_field_context_menu(
                        store,
                        None,
                        NotebookTextFieldKind::Search,
                        "__nb_search__",
                        ev.page_position.x.0,
                        ev.page_position.y.0,
                    );
                }),
        )
        .child(clear_search_btn);

    let show_dir_drawer_btn = computed(move || {
        let vp = store.viewport.get();
        let fold = store.fold_geometry.get();
        vp.width < oarchat_ui::K_THREE_PANE_BREAKPOINT
            || matches!(fold.posture, oarchat_ui::FoldPosture::BookVertical { .. })
    });
    let dir_drawer_btn = when(
        move || show_dir_drawer_btn.get(),
        move || {
            ui_pressable("nb-dir-drawer-btn", move || {
                nb.desktop_dir_drawer_open
                    .set(!nb.desktop_dir_drawer_open.get_untracked());
            })
            .flex_shrink_0()
            .w(px(30.0))
            .h(px(30.0))
            .rounded(px(R::SM))
            .border_1()
            .bg(move || {
                if nb.desktop_dir_drawer_open.get() {
                    P::accent_soft()
                } else {
                    P::surface()
                }
            })
            .border_color(move || {
                if nb.desktop_dir_drawer_open.get() {
                    P::accent_border()
                } else {
                    P::line()
                }
            })
            .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
            .items_center()
            .justify_center()
            .tooltip(oarchat_tooltip(store.tr("notebookDirToggle")))
            .child(tide_icon(I::Folder, 14.5, P::ink2()))
        },
    );

    let search_bar = ui_row(6.0)
        .w_full()
        .h(px(52.0))
        .px(px(10.0))
        .bg(P::sheet_bg())
        .border_b_1()
        .border_color(P::line())
        .window_drag(true)
        .items_center()
        .child(dir_drawer_btn)
        .child(search_field)
        .child({
            let new_btn_ref = element_ref();
            let new_btn_wrap = view().element_ref(&new_btn_ref).child(dynamic(move || {
                let active_locked = active_locked_memo.get();
                // Single Primary Focus: soften compose CTA when Single-Note Lock Gate holds primary focus.
                let mut btn = ui_pressable("notebook-new-note-btn", move || {
                    let next = !nb.new_note_popover_open.get_untracked();
                    nb.close_popovers();
                    nb.new_note_popover_open.set(next);
                })
                .w(px(30.0))
                .h(px(30.0))
                .rounded(px(R::SM))
                .items_center()
                .justify_center()
                .active(|s| s.opacity(0.90).scale(0.96))
                .tooltip(oarchat_tooltip(store.tr("notebookNewNote")));
                btn = if active_locked {
                    btn.bg(P::surface())
                        .border_1()
                        .border_color(P::line_strong())
                        .hover(|s| s.bg(P::subtle()))
                        .child(tide_icon(I::Plus, 15.5, P::ink()))
                } else {
                    btn.bg(P::brand_surface())
                        .hover(|s| s.bg(P::brand_surface_deep()))
                        .child(tide_icon(I::Plus, 15.5, P::on_brand()))
                };
                btn
            }));
            let new_menu = when(
                move || nb.new_note_popover_open.get(),
                move || nb_ctx::render_desktop_new_note_menu(store, &new_btn_ref),
            );
            view().flex_shrink_0().child(new_btn_wrap).child(new_menu)
        });

    // Structural list-order memo: ONLY updates when filtered IDs or `struct_rev`
    // change (never on plain text keystrokes), eliminating full-list cloning and
    // N-card DOM rebuilds per keystroke (#071).
    let list_order_memo = computed(move || {
        let ids = nb.filtered_note_ids();
        let _rev = nb.struct_rev.get();
        nb.notes.with_untracked(|all| {
            let mut by_id: std::collections::HashMap<Uuid, bool> =
                std::collections::HashMap::with_capacity(all.len());
            for n in all {
                by_id.insert(n.id, n.is_pinned);
            }
            let mut pinned = Vec::new();
            let mut recent = Vec::new();
            for &id in ids.iter() {
                if let Some(&is_pinned) = by_id.get(&id) {
                    if is_pinned {
                        pinned.push(id);
                    } else {
                        recent.push(id);
                    }
                }
            }
            (pinned, recent)
        })
    });
    let list_body = dynamic(move || {
        let (pinned, recent) = list_order_memo.get();
        if pinned.is_empty() && recent.is_empty() {
            return render_desktop_list_empty_whisper(store);
        }
        let has_pinned = !pinned.is_empty();
        let mut col = ui_col(4.0).w_full().px(px(8.0)).py(px(10.0));
        if has_pinned {
            let hdr = store.tr_args(
                "notebookSectionPinned",
                &[("count", &pinned.len().to_string())],
            );
            col = col.child(view().px(px(10.0)).pt(px(2.0)).pb(px(4.0)).child(ui_txt(
                hdr,
                11.0,
                FontWeight::SEMIBOLD,
                P::ink3(),
            )));
            for nid in pinned {
                let k = format!("nb-card-{nid}");
                col = col.child(
                    render_note_list_card_reactive(store, nid, false, Some(list_hover_gate)).key(k),
                );
            }
        }
        if !recent.is_empty() {
            let hdr = store.tr_args(
                "notebookSectionRecent",
                &[("count", &recent.len().to_string())],
            );
            col = col.child(
                view()
                    .px(px(10.0))
                    .pt(px(if has_pinned { 10.0 } else { 2.0 }))
                    .pb(px(4.0))
                    .child(ui_txt(hdr, 11.0, FontWeight::SEMIBOLD, P::ink3())),
            );
            for nid in recent {
                let k = format!("nb-card-{nid}");
                col = col.child(
                    render_note_list_card_reactive(store, nid, false, Some(list_hover_gate)).key(k),
                );
            }
        }
        col
    });

    let sc = view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::sheet_bg())
        .overflow_hidden()
        .child(
            scroll()
                .test_id("nb-list-scroll")
                .size_full()
                .bg(P::sheet_bg())
                .bounces(false)
                .oarchat_vertical_scroll(false)
                .fading_edge_length(|| vertical_feed_fade(K_COMPACT_VERTICAL_FADE_PT))
                .on_scroll(move |ev: &ScrollEvent| {
                    list_hover_gate.on_scroll_offset(ev.offset.y.0);
                })
                .child(list_body),
        );

    let folder_banner = dynamic(move || {
        let NotebookScopeFilter::Folder(fid) = nb.scope_filter.get() else {
            return view();
        };
        let all_folders = nb.folders.get();
        let path = NotebookClientState::folder_path_in(&all_folders, fid);
        let Some(cur_folder) = path.last().cloned() else {
            return view();
        };
        let sub_folders = nb.folder_children(Some(fid), true);
        let mut crumb_row = ui_row(4.0)
            .flex_1()
            .min_w(px(0.0))
            .items_center()
            .overflow_hidden();
        for (idx, seg) in path.iter().enumerate() {
            let sid = seg.id;
            let is_last = idx + 1 == path.len();
            if idx > 0 {
                crumb_row = crumb_row.child(tide_icon(I::ChevronRight, 11.0, P::ink4()));
            }
            let seg_color = nb_ctx::folder_color_adaptive(seg.payload.color);
            if is_last {
                crumb_row = crumb_row.child(
                    ui_row(5.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .items_center()
                        .child(tide_icon(I::Folder, 13.0, seg_color))
                        .child(
                            ui_txt(
                                seg.payload.name.clone(),
                                12.0,
                                FontWeight::SEMIBOLD,
                                P::ink(),
                            )
                            .flex_1()
                            .min_w(px(0.0))
                            .truncate(),
                        ),
                );
            } else {
                crumb_row = crumb_row.child(
                    ui_pressable(&format!("nb-list-crumb-{sid}"), move || {
                        notebook_api::flush_markdown_source_if_active(store, None);
                        nb.mobile_active_folder_id.set(None);
                        nb.scope_filter.set(NotebookScopeFilter::Folder(sid));
                        nb.sync_active_note_to_filtered();
                    })
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .max_w(px(92.0))
                    .overflow_hidden()
                    .px(px(4.0))
                    .py(px(2.0))
                    .rounded(px(R::XS))
                    .cursor(Cursor::Pointer)
                    .hover(|s| s.bg(P::subtle()))
                    .child(
                        tm(seg.payload.name.clone(), 12.0, P::ink3())
                            .min_w(px(0.0))
                            .truncate(),
                    ),
                );
            }
        }
        let touch_banner = store.viewport.get_untracked().is_touch;
        let more_btn = view()
            .test_id("nb-list-folder-more")
            .flex_shrink_0()
            .w(px(if touch_banner { 44.0 } else { 24.0 }))
            .h(px(if touch_banner { 44.0 } else { 24.0 }))
            .rounded(px(R::XS))
            .cursor(Cursor::Pointer)
            .items_center()
            .justify_center()
            .hover(|s| s.bg(P::subtle()))
            .on_press(move |ev: &PressEvent| {
                if touch_banner {
                    store.trigger_haptic(nsh_core::Haptic::Selection);
                    store
                        .overlay
                        .set(Some(Ov::NotebookFolderActionsSheet(cur_folder.id)));
                } else {
                    nb.open_context_menu(
                        NotebookContextTarget::Folder {
                            folder_id: cur_folder.id,
                        },
                        ev.page_position.x.0,
                        ev.page_position.y.0 + 6.0,
                        false,
                    );
                }
            })
            .child(tide_icon(
                I::MoreHoriz,
                if touch_banner { 16.0 } else { 13.5 },
                P::ink3(),
            ));

        let mut wrap = ui_col(6.0)
            .test_id("nb-list-folder-banner")
            .w_full()
            .px(px(10.0))
            .py(px(8.0))
            .bg(P::sheet_bg())
            .border_b_1()
            .border_color(P::line())
            .child(
                ui_row(6.0)
                    .w_full()
                    .items_center()
                    .justify_between()
                    .child(crumb_row)
                    .child(more_btn),
            );
        if !sub_folders.is_empty() {
            let sub_chips = sub_folders.into_iter().fold(
                view().w_full().flex_row().flex_wrap().gap(px(5.0)),
                |row, sf| {
                    let sf_id = sf.id;
                    let sf_col = nb_ctx::folder_color_adaptive(sf.payload.color);
                    row.child(
                        ui_pressable(&format!("nb-list-sub-{sf_id}"), move || {
                            notebook_api::flush_markdown_source_if_active(store, None);
                            nb.mobile_active_folder_id.set(None);
                            nb.ensure_folder_expanded(fid);
                            nb.scope_filter.set(NotebookScopeFilter::Folder(sf_id));
                            nb.sync_active_note_to_filtered();
                        })
                        .h(px(24.0))
                        .px(px(8.0))
                        .rounded(px(R::FULL))
                        .cursor(Cursor::Pointer)
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
                        .flex_row()
                        .items_center()
                        .gap(px(4.0))
                        .child(tide_icon(I::Folder, 11.0, sf_col))
                        .child(
                            tm(sf.payload.name, 11.0, P::ink2())
                                .max_w(px(110.0))
                                .truncate(),
                        ),
                    )
                },
            );
            wrap = wrap.child(sub_chips);
        }
        wrap
    });

    let list_w = computed(move || {
        let vp = store.viewport.get();
        let fold = store.fold_geometry.get();
        match fold.posture {
            oarchat_ui::FoldPosture::BookVertical { hinge_left, .. } if hinge_left >= 220.0 => {
                (hinge_left - 64.0).clamp(220.0, 320.0)
            }
            _ if vp.width < oarchat_ui::K_EXPANDED_SHELL_BREAKPOINT => 236.0,
            _ => 272.0,
        }
    });

    view()
        .test_id("notebook-list-pane")
        .w(move || px(list_w.get()))
        .h_full()
        .flex_col()
        .bg(P::sheet_bg())
        .border_r_1()
        .border_color(P::line())
        .child(search_bar)
        .child(folder_banner)
        .child(sc)
}

/// Per-card reactive wrapper: gates updates via an O(1) `(struct_rev,
/// notes_len, folders_len, my_edit_seq)` memo so typing in one note refreshes
/// ONLY that 1 card while skipping the other N-1 cards in O(1) without scanning
/// `nb.notes` (#071, #081, W5-05).
pub(super) fn render_note_list_card_reactive(
    store: ClientStore,
    nid: Uuid,
    is_mobile: bool,
    hover_gate: Option<StreamHoverGate>,
) -> View {
    let nb = store.notebook;
    let my_edit_seq = stored(0u64);
    let card_rev = computed(move || {
        let srev = nb.struct_rev.get();
        let nlen = nb.notes_len_memo.get();
        let flen = nb.folders.with(Vec::len);
        let (edited_id, edit_seq) = nb.last_edited_note.get();
        let mine = if edited_id == Some(nid) {
            my_edit_seq.replace(edit_seq);
            edit_seq
        } else {
            my_edit_seq.get()
        };
        (srev, nlen, flen, mine)
    });
    let snap_memo = computed(move || {
        let _ = card_rev.get();
        nb.notes.with_untracked(|all| {
            all.iter()
                .find(|n| n.id == nid)
                .map(|n| snapshot_note_list_card(store, n))
        })
    });
    view().w_full().child(dynamic(move || {
        let Some(snap) = snap_memo.get() else {
            return view();
        };
        render_note_list_card(store, snap, is_mobile, hover_gate)
    }))
}

pub(super) fn render_note_list_card(
    store: ClientStore,
    note: NotebookListCardSnap,
    is_mobile: bool,
    hover_gate: Option<StreamHoverGate>,
) -> View {
    let nb = store.notebook;
    let nid = note.id;
    let locked_hidden = note.locked_hidden;
    let title = note.title;
    let snippet = note.snippet;
    let prog = note.todo_prog;
    let img_cnt = note.img_cnt;
    let scope_label = note.scope_label;
    let time_label = note.time_label;

    let active = computed(move || !is_mobile && nb.visible_active_note_id() == Some(nid));
    let hov = signal(false);

    let pbg = row_press_wash();
    let mut btn = ui_pressable(&format!("nb-card-{nid}"), move || {
        let prev_id = nb.active_note_id.get_untracked();
        if prev_id != Some(nid) {
            notebook_api::flush_markdown_source_if_active(store, None);
            // Clear stale single-note lock input/error and drag drop targets
            // when switching to a different note (#059, #066).
            nb.single_lock_pw_input.set(String::new());
            nb.single_lock_error.set(None);
            nb.block_drop_target.set(None);
        }
        nb.active_note_id.set(Some(nid));
        nb.sync_md_source_draft_for_active();
        nb.close_popovers();
        if is_mobile {
            store.trigger_haptic(nsh_core::Haptic::Selection);
            nb.mobile_detail_open.set(true);
            nb.mobile_editing.set(false);
            nb.mobile_reordering.set(false);
            nb.mobile_drag.set(None);
        }
    })
    .relative()
    .w_full()
    .min_w(px(0.0))
    .overflow_hidden()
    .min_h(px(if is_mobile { 70.0 } else { 60.0 }))
    .px(px(if is_mobile { 14.0 } else { 12.0 }))
    .py(px(if is_mobile { 12.0 } else { 10.0 }))
    .rounded(px(if is_mobile { 12.0 } else { 10.0 }))
    .bg(move || {
        let hovered = !is_mobile && hov.get() && !store.viewport_flags_memo.get().is_touch;
        let ctx_hit = nb_ctx::is_card_ctx_target(nb, nid);
        if is_mobile {
            if ctx_hit {
                P::accent_soft()
            } else {
                P::surface()
            }
        } else if active.get() {
            P::active_pill()
        } else if ctx_hit || hovered {
            P::subtle()
        } else {
            P::transparent()
        }
    })
    .border_1()
    .border_color(move || {
        let ctx_hit = nb_ctx::is_card_ctx_target(nb, nid);
        if ctx_hit {
            P::accent_border()
        } else if is_mobile || active.get() {
            P::line()
        } else {
            P::transparent()
        }
    })
    .active(move |s| {
        if is_mobile {
            s.scale(0.985).opacity(0.92).bg(pbg)
        } else {
            s.opacity(1.0)
                .bg(move || if active.get() { P::active_pill() } else { pbg })
        }
    });

    if !is_mobile {
        btn = btn.cursor(Cursor::Pointer);
        if !note.is_trashed {
            let drag_preview = nb_ctx::note_card_drag_preview(title.clone());
            btn = btn
                .drag_value(DragValue::new(nb_ctx::NotebookNoteDragPayload {
                    note_id: nid,
                }))
                .drag_preview(drag_preview);
        }
    }
    if is_mobile {
        btn = btn.shadow_2xs().on_long_press(move |ev: &PressEvent| {
            store.trigger_haptic(nsh_core::Haptic::Impact(nsh_core::HapticImpact::Medium));
            nb.open_context_menu(
                NotebookContextTarget::NoteCard { note_id: nid },
                ev.page_position.x.0,
                ev.page_position.y.0,
                true,
            );
        });
    } else {
        btn = btn.on_context_menu(move |ev: &ContextMenuEvent| {
            nb.open_context_menu(
                NotebookContextTarget::NoteCard { note_id: nid },
                ev.page_position.x.0,
                ev.page_position.y.0,
                false,
            );
        });
    }
    if let Some(gate) = hover_gate
        && !is_mobile
    {
        btn = btn
            .on_mouse_enter(move |_: &MouseEvent| {
                if !store.viewport_flags_memo.get_untracked().is_touch {
                    gate.enter_item(nid, hov);
                }
            })
            .on_mouse_leave(move |_: &MouseEvent| {
                gate.leave_item(nid, hov);
            });
    }

    // Quiet Precision v5.0 desktop active bar: slender 2.5px Tide Accent edge
    // capsule on elevated pure ceramic card (Bear / Linear / Craft clarity
    // without heavy blue fills).
    let active_accent_bar = when(
        move || !is_mobile && active.get(),
        move || {
            view()
                .test_id(&format!("nb-card-active-bar-{nid}"))
                .absolute()
                .left(px(0.0))
                .top(px(11.0))
                .bottom(px(11.0))
                .w(px(2.5))
                .rounded(px(R::FULL))
                .bg(P::accent())
                .pointer_events(PointerEvents::None)
        },
    );

    let is_locked_note = note.is_locked;
    let is_ch_scope = note.is_ch_scope;
    let meta_fs = if is_mobile { 12.0 } else { 11.5 };

    // Whisper-quiet borderless inline metadata (zero box-in-box pill clutter).
    let mut meta = ui_row(10.0)
        .w_full()
        .min_w(px(0.0))
        .overflow_hidden()
        .pt(px(2.0))
        .items_center()
        .child(
            ui_row(3.5)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .overflow_hidden()
                .items_center()
                .child(tide_icon(
                    if is_locked_note {
                        I::Lock
                    } else if is_ch_scope {
                        I::Hash
                    } else {
                        I::Lock
                    },
                    10.5,
                    if is_locked_note {
                        P::amber_text()
                    } else if is_ch_scope {
                        P::accent()
                    } else {
                        P::ink4()
                    },
                ))
                .child(
                    tm(
                        scope_label,
                        meta_fs,
                        if is_locked_note {
                            P::amber_text()
                        } else {
                            P::ink3()
                        },
                    )
                    .flex_shrink(1.0)
                    .min_w(px(0.0))
                    .truncate(),
                ),
        );
    let show_inline_folder = note.folder_id.is_some_and(|fid| {
        if is_mobile {
            nb.mobile_active_folder_id.get_untracked() != Some(fid)
        } else {
            nb.scope_filter.get_untracked() != NotebookScopeFilter::Folder(fid)
        }
    });
    if show_inline_folder && let Some(ref fname) = note.folder_name {
        let fcol = note
            .folder_color
            .map_or_else(P::ink4, nb_ctx::folder_color_adaptive);
        meta = meta.child(
            ui_row(3.5)
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .max_w(px(116.0))
                .overflow_hidden()
                .items_center()
                .child(tide_icon(I::Folder, 10.5, fcol))
                .child(
                    tc(fname.clone(), meta_fs, P::ink3())
                        .flex_shrink(1.0)
                        .min_w(px(0.0))
                        .truncate(),
                ),
        );
    }
    if let Some((done, total)) = prog {
        meta = meta.child(
            ui_row(3.0)
                .flex_shrink_0()
                .items_center()
                .child(tide_icon(I::CheckCircle, 10.5, P::ink4()))
                .child(tc(format!("{done}/{total}"), meta_fs, P::ink3())),
        );
    }
    if img_cnt > 0 {
        meta = meta.child(
            ui_row(3.0)
                .flex_shrink_0()
                .items_center()
                .child(tide_icon(I::Image, 10.5, P::ink4()))
                .child(tc(img_cnt.to_string(), meta_fs, P::ink3())),
        );
    }

    let title_sz = if is_mobile { 15.5 } else { 14.0 };
    let title_lh = if is_mobile { 22.0 } else { 20.0 };
    let snippet_sz = if is_mobile { 13.5 } else { 12.5 };
    let snippet_lh = if is_mobile { 19.0 } else { 18.0 };

    btn.flex_col()
        .gap(px(if is_mobile { 4.0 } else { 3.0 }))
        .child(active_accent_bar)
        .child(
            ui_row(8.0)
                .w_full()
                .min_w(px(0.0))
                .items_center()
                .justify_between()
                .child(
                    ui_row(5.0)
                        .flex_1()
                        .min_w(px(0.0))
                        .overflow_hidden()
                        .items_center()
                        .child(when(
                            move || note.is_locked,
                            move || {
                                tide_icon(
                                    I::Lock,
                                    12.0,
                                    if locked_hidden {
                                        P::amber_text()
                                    } else {
                                        P::green()
                                    },
                                )
                            },
                        ))
                        .child(
                            tb(title, title_sz, P::ink())
                                .test_id(&format!("nb-card-title-{nid}"))
                                .flex_1()
                                .min_w(px(0.0))
                                .line_height(px(title_lh))
                                .truncate(),
                        ),
                )
                .child(
                    ui_row(5.0)
                        .test_id(&format!("nb-card-time-{nid}"))
                        .flex_shrink_0()
                        .items_center()
                        .child(when(
                            move || note.is_starred,
                            move || tide_icon(I::Star, 11.5, P::amber()),
                        ))
                        .child(tc(time_label, meta_fs, P::ink3())),
                ),
        )
        .child({
            let has_snippet = !snippet.is_empty();
            when(
                move || has_snippet,
                move || {
                    tc(snippet.clone(), snippet_sz, P::ink2())
                        .w_full()
                        .min_w(px(0.0))
                        .line_height(px(snippet_lh))
                        .truncate()
                },
            )
        })
        .child(meta)
}

#[derive(Clone, Copy)]
pub(super) enum NotebookEmptyAction {
    ClearSearch,
    ClearTag,
    CreateBlank,
    CreateChannel,
    CreateLocked,
}

pub(super) struct NotebookEmptySpec {
    icon: I,
    title_key: &'static str,
    sub_key: &'static str,
    list_whisper_key: &'static str,
    action: Option<(&'static str, I, NotebookEmptyAction)>,
}

pub(super) fn resolve_notebook_empty_spec(store: ClientStore) -> NotebookEmptySpec {
    let nb = store.notebook;
    let q = nb.search_query.get();
    if !q.trim().is_empty() {
        return NotebookEmptySpec {
            icon: I::Search,
            title_key: "notebookEmptyTitle",
            sub_key: "notebookEmptySearchSub",
            list_whisper_key: "notebookEmptyListSearch",
            action: Some((
                "notebookEmptyActionClearSearch",
                I::Close,
                NotebookEmptyAction::ClearSearch,
            )),
        };
    }
    if nb.tag_filter.get().is_some() {
        return NotebookEmptySpec {
            icon: I::Hash,
            title_key: "notebookEmptyTagTitle",
            sub_key: "notebookEmptyTagSub",
            list_whisper_key: "notebookEmptyTagTitle",
            action: Some((
                "notebookEmptyActionClearTag",
                I::Close,
                NotebookEmptyAction::ClearTag,
            )),
        };
    }
    match nb.scope_filter.get() {
        NotebookScopeFilter::Private => NotebookEmptySpec {
            icon: I::Lock,
            title_key: "notebookEmptyPrivateTitle",
            sub_key: "notebookEmptyPrivateSub",
            list_whisper_key: "notebookEmptyListNone",
            action: Some((
                "notebookEmptyActionNewPrivate",
                I::Plus,
                NotebookEmptyAction::CreateBlank,
            )),
        },
        NotebookScopeFilter::ChannelAll => NotebookEmptySpec {
            icon: I::Users,
            title_key: "notebookEmptySharedTitle",
            sub_key: "notebookEmptySharedSub",
            list_whisper_key: "notebookEmptyListNone",
            action: Some((
                "notebookEmptyActionNewChannel",
                I::Plus,
                NotebookEmptyAction::CreateChannel,
            )),
        },
        NotebookScopeFilter::Channel(_) => NotebookEmptySpec {
            icon: I::Hash,
            title_key: "notebookEmptySharedTitle",
            sub_key: "notebookEmptySharedSub",
            list_whisper_key: "notebookEmptyListNone",
            action: Some((
                "notebookEmptyActionNewChannel",
                I::Plus,
                NotebookEmptyAction::CreateChannel,
            )),
        },
        NotebookScopeFilter::Starred => NotebookEmptySpec {
            icon: I::Star,
            title_key: "notebookEmptyStarredTitle",
            sub_key: "notebookEmptyStarredSub",
            list_whisper_key: "notebookEmptyListNone",
            action: None,
        },
        NotebookScopeFilter::Locked => NotebookEmptySpec {
            icon: I::KeyRound,
            title_key: "notebookEmptyLockedTitle",
            sub_key: "notebookEmptyLockedSub",
            list_whisper_key: "notebookEmptyListNone",
            action: Some((
                "notebookEmptyActionNewLocked",
                I::Plus,
                NotebookEmptyAction::CreateLocked,
            )),
        },
        NotebookScopeFilter::Trash => NotebookEmptySpec {
            icon: I::Trash,
            title_key: "notebookEmptyTrashTitle",
            sub_key: "notebookEmptyTrashSub",
            list_whisper_key: "notebookEmptyTrashTitle",
            action: None,
        },
        NotebookScopeFilter::Unfiled => NotebookEmptySpec {
            icon: I::Inbox,
            title_key: "notebookEmptyUnfiledTitle",
            sub_key: "notebookEmptyUnfiledSub",
            list_whisper_key: "notebookEmptyUnfiledWhisper",
            action: None,
        },
        NotebookScopeFilter::Folder(_) => NotebookEmptySpec {
            icon: I::Folder,
            title_key: "notebookEmptyFolderTitle",
            sub_key: "notebookEmptyFolderSub",
            list_whisper_key: "notebookEmptyFolderWhisper",
            action: Some((
                "notebookEmptyFolderAction",
                I::Plus,
                NotebookEmptyAction::CreateBlank,
            )),
        },
        NotebookScopeFilter::All => NotebookEmptySpec {
            icon: I::BookOpen,
            title_key: "notebookEmptyAllTitle",
            sub_key: "notebookEmptyAllSub",
            list_whisper_key: "notebookEmptyListNone",
            action: Some((
                "notebookEmptyActionNewNote",
                I::Plus,
                NotebookEmptyAction::CreateBlank,
            )),
        },
    }
}

pub(super) fn run_notebook_empty_action(store: ClientStore, action: NotebookEmptyAction) {
    let nb = store.notebook;
    match action {
        NotebookEmptyAction::ClearSearch => {
            notebook_api::flush_markdown_source_if_active(store, None);
            nb.set_search_query(String::new());
            nb.sync_active_note_to_filtered();
        }
        NotebookEmptyAction::ClearTag => {
            notebook_api::flush_markdown_source_if_active(store, None);
            nb.tag_filter.set(None);
            nb.sync_active_note_to_filtered();
        }
        NotebookEmptyAction::CreateBlank => {
            notebook_api::create_encrypted_note(store, "blank");
        }
        NotebookEmptyAction::CreateChannel => {
            notebook_api::create_encrypted_note(store, "meeting");
        }
        NotebookEmptyAction::CreateLocked => {
            notebook_api::create_encrypted_note(store, "secret");
        }
    }
}

/// Whisper-quiet single-line empty hint for the Desktop middle list column so
/// it never competes with the right editor canvas or flashes a misleading
/// search icon when browsing an empty folder.
pub(super) fn render_desktop_list_empty_whisper(store: ClientStore) -> View {
    view()
        .test_id("nb-list-empty")
        .w_full()
        .py(px(56.0))
        .px(px(16.0))
        .items_center()
        .justify_center()
        .child(dynamic(move || {
            let spec = resolve_notebook_empty_spec(store);
            tc(store.t(spec.list_whisper_key), T::CAPTION, P::ink3()).text_center()
        }))
}

/// Quiet Precision v5.0 contextual empty state shared between Desktop Right
/// Editor Pane (`is_mobile == false`) and Mobile Single-Column List
/// (`is_mobile == true`). Preserves Single Primary Focus by rendering any
/// contextual shortcut as a calm Secondary button (`+ 新建` stays sole Primary).
pub(super) fn render_notebook_empty_canvas(store: ClientStore, is_mobile: bool) -> View {
    let vp = store.viewport.get_untracked();
    let wrap_id = if is_mobile {
        "nb-mobile-list-empty"
    } else {
        "nb-editor-empty"
    };
    let action_id = if is_mobile {
        "nb-mobile-empty-action"
    } else {
        "nb-editor-empty-action"
    };
    let badge_sz = if is_mobile { 48.0 } else { 44.0 };
    let badge_r = if is_mobile { 14.0 } else { 12.0 };
    let icon_sz = if is_mobile { 22.0 } else { 20.0 };
    let badge_bg = if is_mobile { P::surface() } else { P::subtle() };

    center_v(
        view()
            .test_id(wrap_id)
            .w_full()
            .px(px(if is_mobile { 20.0 } else { 32.0 }))
            .py(px(if is_mobile { 52.0 } else { 40.0 })),
    )
    .child(dynamic(move || {
        let spec = resolve_notebook_empty_spec(store);
        let mut col = ui_col(10.0)
            .w_full()
            .max_w(px(if is_mobile { 280.0 } else { 320.0 }))
            .items_center()
            .child(
                center_v(
                    view()
                        .w(px(badge_sz))
                        .h(px(badge_sz))
                        .rounded(px(badge_r))
                        .bg(badge_bg)
                        .border_1()
                        .border_color(P::line()),
                )
                .child(tide_icon(spec.icon, icon_sz, P::ink3())),
            )
            .child(
                ui_txt(
                    store.tr(spec.title_key),
                    15.0,
                    FontWeight::SEMIBOLD,
                    P::ink(),
                )
                .line_height(px(22.0))
                .text_center(),
            )
            .child(
                ui_txt(
                    store.tr(spec.sub_key),
                    if is_mobile { 14.0 } else { 13.0 },
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .line_height(px(20.0))
                .text_center(),
            );

        if let Some((lbl_key, act_ic, act_kind)) = spec.action {
            col = col.child(view().pt(px(4.0)).child(nb_action_btn(
                action_id,
                act_ic,
                store.tr(lbl_key),
                OarChatButtonVariant::Secondary,
                vp,
                move || run_notebook_empty_action(store, act_kind),
            )));
        }
        col
    }))
}

pub(super) fn render_desktop_editor_pane(store: ClientStore) -> View {
    let nb = store.notebook;
    // 240Hz Zero-Remount Structural Memo: ONLY remounts the editor DOM when
    // the visible active note changes or structural operations occur (block
    // add/remove, lock/trash/scope toggle, todo done toggle). Plain text
    // keystrokes mutate `nb.notes` WITHOUT changing `visible_active_note_id`
    // or `struct_rev`, preserving input focus, caret, and CJK IME composition
    // with < 0.5ms frame time, while ensuring an empty scope/filter never
    // leaves a stale note from another folder on screen.
    // Keep `active_note_id`, lock-gate inputs, and `md_source_draft` strictly
    // synchronized with `visible_active_note_id()` inside `untracked(...)` so
    // neither the `effect` nor the editor `dynamic` EVER subscribes to `nb.notes`
    // (avoiding focus/IME-destroying remounts after 80ms edits, #001, W5-06).
    let sync_visible_note = move |vis_id: Option<Uuid>| {
        nsh_core::prelude::untracked(|| {
            if nb.active_note_id.get_untracked() != vis_id {
                notebook_api::flush_markdown_source_if_active(store, None);
                batch(|| {
                    nb.active_note_id.set(vis_id);
                    nb.single_lock_pw_input.set(String::new());
                    nb.single_lock_error.set(None);
                    nb.block_drop_target.set(None);
                });
                nb.sync_md_source_draft_for_active();
            }
        });
    };
    effect(move || {
        let vis_id = nb.visible_active_note_id();
        sync_visible_note(vis_id);
    });
    let struct_key = computed(move || {
        (
            nb.visible_active_note_id(),
            nb.editor_mode.get(),
            nb.struct_rev.get(),
        )
    });
    view()
        .test_id("notebook-editor-pane")
        .relative()
        .flex_1()
        .h_full()
        .min_w(px(0.0))
        .flex_col()
        .bg(P::surface())
        .child(dynamic(move || {
            let (active_id, _mode, _rev) = struct_key.get();
            // Guard against `dynamic` running before the sync `effect` on the
            // same reactive tick so `render_markdown_source_canvas` NEVER reads
            // a stale/empty `md_source_draft` from another note (#001, W5-06).
            sync_visible_note(active_id);
            let Some(note) = active_id.and_then(|id| {
                nb.notes
                    .with_untracked(|all| all.iter().find(|n| n.id == id).cloned())
            }) else {
                let focus_btn = center_v(
                    ui_pressable("nb-ed-focus-btn", move || {
                        nb.focus_mode.set(!nb.focus_mode.get_untracked());
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .bg(move || [P::transparent(), P::accent_soft()][nb.focus_mode.get() as usize])
                    .border_color(move || {
                        [P::transparent(), P::accent_border()][nb.focus_mode.get() as usize]
                    })
                    .hover(move |s| {
                        s.bg(move || [P::subtle(), P::accent_soft()][nb.focus_mode.get() as usize])
                    })
                    .active(|s| s.opacity(0.82))
                    .tooltip(oarchat_tooltip(store.tr("notebookFocusMode"))),
                )
                .child(tide_icon(I::PanelLeft, 15.5, move || {
                    [P::ink2(), P::accent()][nb.focus_mode.get() as usize]
                }));

                return view()
                    .flex_1()
                    .size_full()
                    .min_w(px(0.0))
                    .min_h(px(0.0))
                    .flex_col()
                    .child(
                        ui_row(8.0)
                            .test_id("nb-editor-empty-topbar")
                            .w_full()
                            .h(px(52.0))
                            .px(px(14.0))
                            .bg(P::surface())
                            .border_b_1()
                            .border_color(P::line())
                            .window_drag(true)
                            .items_center()
                            .justify_between()
                            .child(focus_btn),
                    )
                    .child(
                        view()
                            .flex_1()
                            .w_full()
                            .items_center()
                            .justify_center()
                            .child(render_notebook_empty_canvas(store, false)),
                    );
            };
            render_desktop_editor_for_note(store, note)
        }))
}

pub(super) fn render_desktop_editor_for_note(
    store: ClientStore,
    note: DecryptedNotebookNote,
) -> View {
    let nb = store.notebook;
    let nid = note.id;
    let trashed = note.is_trashed();
    let locked_hidden = note.is_locked_hidden();
    let is_owner = store
        .current_user_id
        .get_untracked()
        .is_none_or(|me| me == note.owner_id);

    let is_ch_scope = note.scope == "channel";
    let scope_name = if is_ch_scope {
        note.channel_id
            .and_then(|cid| {
                store
                    .channels
                    .with_untracked(|chs| chs.iter().find(|c| c.id == cid).map(|c| c.name.clone()))
            })
            .unwrap_or_else(|| "general".to_string())
    } else {
        store.tr("notebookScopePrivate")
    };

    let e2ee_label = if locked_hidden {
        store.tr("notebookLockedBadge")
    } else if is_ch_scope {
        store.tr_plural("notebookE2eeChannelBadge", note.member_count.max(1), &[])
    } else {
        store.tr("notebookE2eePrivateBadge")
    };

    let focus_btn = center_v(
        ui_pressable("nb-ed-focus-btn", move || {
            nb.focus_mode.set(!nb.focus_mode.get_untracked());
        })
        .flex_shrink_0()
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(R::SM))
        .border_1()
        .bg(move || [P::transparent(), P::accent_soft()][nb.focus_mode.get() as usize])
        .border_color(move || [P::transparent(), P::accent_border()][nb.focus_mode.get() as usize])
        .hover(move |s| s.bg(move || [P::subtle(), P::accent_soft()][nb.focus_mode.get() as usize]))
        .active(|s| s.opacity(0.82))
        .tooltip(oarchat_tooltip(store.tr("notebookFocusMode"))),
    )
    .child(tide_icon(I::PanelLeft, 15.5, move || {
        [P::ink2(), P::accent()][nb.focus_mode.get() as usize]
    }));

    let scope_crumb_view = {
        let crumb_scope = note.scope.clone();
        let crumb_ch = note.channel_id;
        let inner = ui_row(5.0)
            .min_w(px(0.0))
            .overflow_hidden()
            .items_center()
            .child(tide_icon(
                if is_ch_scope { I::Hash } else { I::Lock },
                if is_ch_scope { 13.5 } else { 12.5 },
                if is_ch_scope { P::accent() } else { P::ink3() },
            ))
            .child(
                ui_txt(
                    scope_name,
                    12.5,
                    if is_ch_scope {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    },
                    if is_ch_scope { P::ink() } else { P::ink2() },
                )
                .flex_shrink(1.0)
                .min_w(px(0.0))
                .line_height(px(17.0))
                .truncate(),
            );
        if !trashed && !locked_hidden && is_owner {
            ui_pressable("nb-ed-scope-crumb", move || {
                nb.share_selected_scope.set(crumb_scope.clone());
                nb.share_selected_channel_id
                    .set(crumb_ch.or_else(|| Some(store.active_channel_id.get_untracked())));
                nb.share_send_card.set(true);
                store.overlay.set(Some(Ov::NotebookShare(nid)));
            })
            .min_w(px(0.0))
            .max_w(px(184.0))
            .h(px(30.0))
            .px(px(7.0))
            .rounded(px(R::SM))
            .bg(P::transparent())
            .hover(|s| s.bg(P::subtle()))
            .active(|s| s.opacity(0.84))
            .flex_row()
            .items_center()
            .child(inner)
        } else {
            view()
                .test_id("nb-ed-scope-crumb")
                .min_w(px(0.0))
                .max_w(px(184.0))
                .h(px(30.0))
                .px(px(6.0))
                .flex_row()
                .items_center()
                .child(inner)
        }
    };

    // Compute actual editor pane available width (subtracting rail, docked
    // dir/list panes, docked right panel, and BookVertical hinge) so topbar
    // actions never overflow or squish the left breadcrumb across 716..900pt,
    // 1180..1320pt 3-pane, or foldables. Windows/Linux caption controls live in
    // the dedicated `desktop-window-titlebar` above the Floating Island.
    let editor_avail_w = computed(move || {
        let vp = store.viewport.get();
        let flags = store.viewport_flags_memo.get();
        let fold = store.fold_geometry.get();
        let rp = store.right_panel.get();
        let host_w = match fold.posture {
            oarchat_ui::FoldPosture::BookVertical { hinge_right, .. } => {
                (vp.width - hinge_right - vp.chrome.safe_right - 14.0).max(0.0)
            }
            _ => {
                let rail_w = if flags.is_compact_shell { 0.0 } else { 60.0 };
                // Match `desktop_island.rs:331-342` exact docked right-panel widths
                // starting at `Expanded` (`>= 1024pt`, `!right_panel_as_overlay`) (#074).
                let rp_w = if rp != RP::None && !flags.right_panel_as_overlay {
                    match rp {
                        RP::Pinned => 372.0,
                        RP::ChannelNotebook => 408.0,
                        RP::ChannelSettings => 352.0,
                        _ => 328.0,
                    }
                } else {
                    0.0
                };
                (vp.width - rail_w - rp_w).max(0.0)
            }
        };
        if nb.focus_mode.get() {
            host_w
        } else {
            let is_book = matches!(fold.posture, oarchat_ui::FoldPosture::BookVertical { .. });
            let dir_w = if !is_book && vp.width >= oarchat_ui::K_THREE_PANE_BREAKPOINT {
                224.0
            } else {
                0.0
            };
            // Match `render_desktop_list_pane` exact width including `BookVertical` (#074).
            let list_w = match fold.posture {
                oarchat_ui::FoldPosture::BookVertical { hinge_left, .. } if hinge_left >= 220.0 => {
                    (hinge_left - 64.0).clamp(220.0, 320.0)
                }
                _ if vp.width < oarchat_ui::K_EXPANDED_SHELL_BREAKPOINT => 236.0,
                _ => 272.0,
            };
            (host_w - dir_w - list_w).max(0.0)
        }
    });

    let locked_topbar_badge = if locked_hidden {
        let e2ee_tip = e2ee_label.clone();
        ui_pressable("nb-ed-e2ee-pill", move || {
            store.overlay.set(Some(Ov::NotebookSecurity));
        })
        .flex_shrink_0()
        .hover(|s| s.opacity(0.86))
        .tooltip(oarchat_tooltip(e2ee_tip))
        .flex_row()
        .items_center()
        .child(e2ee_badge_pill(e2ee_label, true))
    } else {
        view()
    };

    let make_vsep = || {
        view()
            .flex_shrink_0()
            .w(px(1.0))
            .h(px(14.0))
            .mx(px(4.0))
            .bg(P::line())
    };

    let mut right_actions = ui_row(4.0).flex_shrink_0().items_center();

    let show_mode_trigger = computed(move || editor_avail_w.get() >= 340.0);
    let show_secondary_icons = computed(move || editor_avail_w.get() >= 360.0);

    let mode_btn_ref = element_ref();
    let cur_mode = nb.editor_mode.get_untracked();
    if !trashed && !locked_hidden {
        let (mode_ic, mode_lbl_key) = match cur_mode {
            NotebookEditorMode::RichBlocks => (I::LayoutGrid, "notebookModeRich"),
            NotebookEditorMode::MarkdownSource => (I::Code, "notebookModeSource"),
            NotebookEditorMode::ReadPreview => (I::Eye, "notebookModePreview"),
        };
        right_actions = right_actions.child(when(
            move || show_mode_trigger.get(),
            move || {
                ui_pressable("nb-editor-mode-switcher", move || {
                    let next = !nb.mode_popover_open.get_untracked();
                    nb.close_popovers();
                    nb.mode_popover_open.set(next);
                })
                .element_ref(&mode_btn_ref)
                .flex_shrink_0()
                .h(px(30.0))
                .px(px(8.5))
                .rounded(px(R::SM))
                .border_1()
                .bg(move || {
                    [P::transparent(), P::accent_soft()][nb.mode_popover_open.get() as usize]
                })
                .border_color(move || {
                    [P::line(), P::accent_border()][nb.mode_popover_open.get() as usize]
                })
                .hover(move |s| {
                    s.bg(move || {
                        [P::subtle(), P::accent_soft()][nb.mode_popover_open.get() as usize]
                    })
                    .border_color(move || {
                        [P::line_strong(), P::accent_border()][nb.mode_popover_open.get() as usize]
                    })
                })
                .active(|s| s.opacity(0.84))
                .tooltip(oarchat_tooltip(store.tr("notebookModeMenuTitle")))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tide_icon(mode_ic, 13.5, move || {
                    [P::ink2(), P::accent()][nb.mode_popover_open.get() as usize]
                }))
                .child(
                    tm(store.t(mode_lbl_key), 12.0, move || {
                        [P::ink2(), P::accent()][nb.mode_popover_open.get() as usize]
                    })
                    .line_height(px(16.0)),
                )
                .child(tide_icon(I::ChevronDown, 11.5, move || {
                    [P::ink3(), P::accent()][nb.mode_popover_open.get() as usize]
                }))
            },
        ));
    }

    let toc_btn_ref = element_ref();
    if !trashed {
        let note_starred = note.is_starred;
        let note_locked_now = note.is_locked;
        let show_locked_pill = !locked_hidden && note_locked_now;
        right_actions = right_actions.child(when(
            move || show_secondary_icons.get(),
            move || {
                let toc_btn = center_v(
                    ui_pressable("nb-ed-toc-btn", move || {
                        let next = !nb.toc_popover_open.get_untracked();
                        nb.close_popovers();
                        nb.toc_popover_open.set(next);
                    })
                    .element_ref(&toc_btn_ref)
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(R::SM))
                    .border_1()
                    .bg(move || {
                        [P::transparent(), P::accent_soft()][nb.toc_popover_open.get() as usize]
                    })
                    .border_color(move || {
                        [P::transparent(), P::accent_border()][nb.toc_popover_open.get() as usize]
                    })
                    .hover(move |s| {
                        s.bg(move || {
                            [P::subtle(), P::accent_soft()][nb.toc_popover_open.get() as usize]
                        })
                    })
                    .active(|s| s.opacity(0.82))
                    .tooltip(oarchat_tooltip(store.tr("notebookTocTitle"))),
                )
                .child(tide_icon(I::ListBulleted, 15.5, move || {
                    [P::ink2(), P::accent()][nb.toc_popover_open.get() as usize]
                }));

                let star_btn = with_icon_btn_feedback_store(
                    ui_pressable("nb-ed-star-btn", move || {
                        notebook_api::toggle_note_star(store, nid);
                    })
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(R::SM))
                    .tooltip(oarchat_tooltip(store.tr("notebookActionStar"))),
                    store,
                );
                let mut grp = ui_row(2.0)
                    .flex_shrink_0()
                    .items_center()
                    .child(toc_btn)
                    .child(center_v(star_btn).child(tide_icon(
                        I::Star,
                        15.5,
                        if note_starred { P::amber() } else { P::ink2() },
                    )));

                if show_locked_pill {
                    let lock_btn = ui_pressable("nb-ed-lock-btn", move || {
                        notebook_api::relock_single_note(store, nid);
                    })
                    .h(px(30.0))
                    .px(px(8.5))
                    .rounded(px(R::SM))
                    .bg(P::amber_soft())
                    .border_1()
                    .border_color(P::amber_border())
                    .hover(|s| s.opacity(0.86))
                    .active(|s| s.opacity(0.80))
                    .tooltip(oarchat_tooltip(store.tr("notebookActionRelockNow")))
                    .flex_row()
                    .items_center()
                    .gap(px(4.0))
                    .child(tide_icon(I::Lock, 13.0, P::amber_text()))
                    .child(
                        ui_txt(
                            store.t("notebookRelockShortBtn"),
                            11.5,
                            FontWeight::SEMIBOLD,
                            P::amber_text(),
                        )
                        .line_height(px(15.0)),
                    );
                    grp = grp.child(lock_btn);
                }
                grp.child(make_vsep())
            },
        ));

        if !locked_hidden && is_owner {
            let share_scope = note.scope.clone();
            let share_ch = note.channel_id;
            let share_member_cnt = if is_ch_scope && note.member_count > 0 {
                Some(note.member_count)
            } else {
                None
            };
            let show_share_text = computed(move || editor_avail_w.get() >= 420.0);
            let mut share_btn = ui_pressable("nb-ed-share-btn", move || {
                nb.share_selected_scope.set(share_scope.clone());
                nb.share_selected_channel_id
                    .set(share_ch.or_else(|| Some(store.active_channel_id.get_untracked())));
                nb.share_send_card.set(true);
                store.overlay.set(Some(Ov::NotebookShare(nid)));
            })
            .flex_shrink_0()
            .h(px(30.0))
            .px(px(10.0))
            .rounded(px(R::SM))
            .border_1()
            .active(|s| s.opacity(0.86).scale(0.98))
            .tooltip(oarchat_tooltip(store.tr(if is_ch_scope {
                "notebookSharedBtn"
            } else {
                "notebookShareBtn"
            })))
            .flex_row()
            .items_center()
            .gap(px(5.0));
            share_btn = if is_ch_scope {
                share_btn
                    .bg(P::accent_soft())
                    .border_color(P::accent_border())
                    .hover(|s| s.bg(P::accent_soft_hover()))
            } else {
                share_btn
                    .bg(P::surface())
                    .border_color(P::line_strong())
                    .shadow_2xs()
                    .hover(|s| s.bg(P::subtle()))
            };
            let share_ic_fg = if is_ch_scope { P::accent() } else { P::ink2() };
            let share_txt_fg = if is_ch_scope { P::accent() } else { P::ink() };
            let share_lbl_key = if is_ch_scope {
                "notebookSharedBtn"
            } else {
                "notebookShareBtn"
            };
            share_btn = share_btn
                .child(tide_icon(I::Share, 13.5, share_ic_fg))
                .child(when(
                    move || show_share_text.get(),
                    move || {
                        let mut lbl_row = ui_row(4.0).items_center().child(
                            ui_txt(
                                store.t(share_lbl_key),
                                12.0,
                                if is_ch_scope {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                },
                                share_txt_fg,
                            )
                            .line_height(px(16.0)),
                        );
                        if let Some(cnt) = share_member_cnt {
                            lbl_row = lbl_row.child(
                                tc(cnt.to_string(), 11.0, P::accent())
                                    .tabular_nums()
                                    .line_height(px(15.0)),
                            );
                        }
                        lbl_row
                    },
                ));
            right_actions = right_actions.child(share_btn);
        }
    }

    let more_btn_ref = element_ref();
    let more_btn = center_v(
        ui_pressable("nb-ed-more-btn", move || {
            let next = !nb.more_popover_open.get_untracked();
            nb.close_popovers();
            nb.more_popover_open.set(next);
        })
        .element_ref(&more_btn_ref)
        .w(px(30.0))
        .h(px(30.0))
        .rounded(px(R::SM))
        .border_1()
        .bg(move || [P::transparent(), P::accent_soft()][nb.more_popover_open.get() as usize])
        .border_color(move || {
            [P::transparent(), P::accent_border()][nb.more_popover_open.get() as usize]
        })
        .hover(move |s| {
            s.bg(move || [P::subtle(), P::accent_soft()][nb.more_popover_open.get() as usize])
        })
        .active(|s| s.opacity(0.82))
        .tooltip(oarchat_tooltip(store.tr("notebookMoreActions"))),
    )
    .child(tide_icon(I::MoreHoriz, 16.0, move || {
        [P::ink2(), P::accent()][nb.more_popover_open.get() as usize]
    }));
    right_actions = right_actions.child(more_btn);

    let folder_btn_ref = element_ref();
    let folder_crumb_view = if !trashed {
        let note_folder_id = note.folder_id;
        let folder_path = note_folder_id.map(|fid| {
            nb.folders
                .with_untracked(|fs| NotebookClientState::folder_path_in(fs, fid))
        });
        let (lbl, tip, icon_color, is_filed) = match folder_path {
            Some(ref path) if !path.is_empty() => {
                let leaf = path.last().unwrap();
                let full_path = path
                    .iter()
                    .map(|f| f.payload.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                (
                    leaf.payload.name.clone(),
                    full_path,
                    nb_ctx::folder_color_adaptive(leaf.payload.color),
                    true,
                )
            }
            _ => (
                store.tr("notebookFolderFileHint"),
                store.tr("notebookFolderMoveTitle"),
                P::ink3(),
                false,
            ),
        };
        let btn = ui_pressable("nb-ed-folder-crumb", move || {
            let next = !nb.folder_picker_popover_open.get_untracked();
            nb.close_popovers();
            nb.folder_picker_popover_open.set(next);
        })
        .element_ref(&folder_btn_ref)
        .min_w(px(0.0))
        .max_w(px(168.0))
        .overflow_hidden()
        .h(px(30.0))
        .px(px(7.0))
        .rounded(px(R::SM))
        .border_1()
        .bg(move || {
            if nb.folder_picker_popover_open.get() {
                P::accent_soft()
            } else {
                P::transparent()
            }
        })
        .border_color(move || {
            if nb.folder_picker_popover_open.get() {
                P::accent_border()
            } else {
                P::transparent()
            }
        })
        .hover(move |s| {
            s.bg(move || {
                if nb.folder_picker_popover_open.get() {
                    P::accent_soft()
                } else {
                    P::subtle()
                }
            })
        })
        .active(|s| s.opacity(0.84))
        .tooltip(oarchat_tooltip(tip))
        .flex_row()
        .items_center()
        .gap(px(5.0))
        .child(tide_icon(I::Folder, 13.0, icon_color))
        .child(
            ui_txt(
                lbl,
                12.5,
                if is_filed {
                    FontWeight::MEDIUM
                } else {
                    FontWeight::NORMAL
                },
                if is_filed { P::ink() } else { P::ink3() },
            )
            .flex_shrink(1.0)
            .min_w(px(0.0))
            .line_height(px(17.0))
            .truncate(),
        )
        .child(tide_icon(I::ChevronDown, 11.5, P::ink3()));
        ui_row(2.0)
            .min_w(px(0.0))
            .items_center()
            .child(tide_icon(I::ChevronRight, 12.0, P::ink4()))
            .child(btn)
    } else {
        view()
    };

    let topbar = ui_row(12.0)
        .test_id("nb-editor-topbar")
        .w_full()
        .h(px(52.0))
        .px(px(14.0))
        .bg(P::surface())
        .border_b_1()
        .border_color(P::line())
        .overflow_hidden()
        .window_drag(true)
        .items_center()
        .justify_between()
        .child(
            ui_row(4.0)
                .flex_1()
                .min_w(px(0.0))
                .overflow_hidden()
                .items_center()
                .child(focus_btn)
                .child(make_vsep())
                .child(scope_crumb_view)
                .child(folder_crumb_view)
                .child(locked_topbar_badge),
        )
        .child(right_actions);

    let make_foot_status = move || {
        ui_row(10.0)
            .test_id("nb-foot-stats")
            .flex_shrink_0()
            .items_center()
            .child(
                ui_row(5.0)
                    .items_center()
                    .child(
                        view()
                            .w(px(6.0))
                            .h(px(6.0))
                            .rounded(px(R::FULL))
                            .bg(P::green_dot()),
                    )
                    .child(tc(
                        move || match nb.sync_status.get() {
                            NotebookSyncStatus::Synced => store.tr("notebookSynced"),
                            NotebookSyncStatus::Syncing => store.tr("notebookSyncing"),
                            NotebookSyncStatus::OfflineSaved => store.tr("notebookOfflineSaved"),
                        },
                        T::MICRO,
                        P::ink3(),
                    )),
            )
            .child(tc(
                move || {
                    let (w, im) = nb.notes.with(|all| {
                        all.iter().find(|n| n.id == nid).map_or((0, 0), |n| {
                            (n.payload.word_count(), n.payload.image_count())
                        })
                    });
                    let w_lbl = store.tr_plural("notebookFootWordsOnly", w as i64, &[]);
                    if im == 0 {
                        w_lbl
                    } else {
                        store.tr_plural("notebookFootStats", im as i64, &[("words_label", &w_lbl)])
                    }
                },
                T::MICRO,
                P::ink3(),
            ))
    };

    let body = if locked_hidden {
        render_single_note_lock_gate(store, &note, false)
    } else if !trashed && cur_mode == NotebookEditorMode::MarkdownSource {
        render_markdown_source_canvas(store, &note, false)
    } else if !trashed && cur_mode == NotebookEditorMode::ReadPreview {
        render_document_canvas(store, &note, false, false)
    } else {
        render_document_canvas(store, &note, false, !trashed)
    };

    let slash_btn_ref = element_ref();
    let footbar = if trashed {
        ui_row(8.0)
            .w_full()
            .h(px(40.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .items_center()
            .justify_between()
            .child(tc(store.t("notebookTrashBanner"), T::MICRO, P::ink3()))
            .child(tc(
                {
                    let w = note.payload.word_count();
                    let im = note.payload.image_count();
                    let w_lbl = store.tr_plural("notebookFootWordsOnly", w as i64, &[]);
                    if im == 0 {
                        w_lbl
                    } else {
                        store.tr_plural("notebookFootStats", im as i64, &[("words_label", &w_lbl)])
                    }
                },
                T::MICRO,
                P::ink3(),
            ))
    } else if locked_hidden {
        ui_row(8.0)
            .w_full()
            .h(px(40.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .items_center()
            .justify_between()
            .child(tc(store.t("notebookLockedBadge"), T::MICRO, P::ink3()))
            .child(
                tc("XChaCha20-Poly1305", T::MICRO, P::ink3())
                    .font_family(oarchat_theme::TideFontFamilies::MONO),
            )
    } else if cur_mode == NotebookEditorMode::ReadPreview {
        ui_row(8.0)
            .w_full()
            .h(px(40.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .items_center()
            .justify_between()
            .child(
                ui_row(8.0)
                    .items_center()
                    .child(tm(store.t("notebookModePreview"), T::MICRO, P::ink3()))
                    .child(
                        ui_pressable("nb-preview-back-edit", move || {
                            notebook_api::set_notebook_editor_mode(
                                store,
                                nid,
                                NotebookEditorMode::RichBlocks,
                            );
                        })
                        .px(px(8.0))
                        .py(px(3.0))
                        .rounded(px(R::XS))
                        .cursor(Cursor::Pointer)
                        .bg(P::surface())
                        .border_1()
                        .border_color(P::line())
                        .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
                        .child(tm(
                            store.t("notebookEditBtn"),
                            T::MICRO,
                            P::ink2(),
                        )),
                    ),
            )
            .child(make_foot_status())
    } else if cur_mode == NotebookEditorMode::MarkdownSource {
        let md_btn = |id: &'static str, lbl: String, snippet_key: &'static str| {
            ui_pressable(id, move || {
                let snip = store.tr(snippet_key);
                notebook_api::append_markdown_source_snippet(store, nid, &snip);
            })
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(R::SM))
            .bg(P::surface())
            .border_1()
            .border_color(P::line())
            .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
            .items_center()
            .justify_center()
            .child(tm(lbl, T::MICRO, P::ink2()).font_family(oarchat_theme::TideFontFamilies::MONO))
        };
        ui_row(8.0)
            .test_id("nb-editor-footbar")
            .w_full()
            .h(px(44.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .overflow_hidden()
            .items_center()
            .justify_between()
            .child(
                view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                    scroll()
                        .w_full()
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                        .child(
                            ui_row(6.0)
                                .items_center()
                                .child(md_btn("nb-md-bold", "B".into(), "notebookMdSnippetBold"))
                                .child(md_btn(
                                    "nb-md-italic",
                                    "I".into(),
                                    "notebookMdSnippetItalic",
                                ))
                                .child(md_btn("nb-md-code", "<>".into(), "notebookMdSnippetCode"))
                                .child(md_btn("nb-md-h2", "H2".into(), "notebookMdSnippetH2"))
                                .child(md_btn("nb-md-todo", "[ ]".into(), "notebookMdSnippetTodo"))
                                .child(md_btn(
                                    "nb-md-table",
                                    store.tr("notebookMdToolbarTable"),
                                    "notebookMdSnippetTable",
                                ))
                                .child(
                                    ui_pressable("nb-md-ins-image", move || {
                                        notebook_api::pick_and_insert_encrypted_images(store, nid);
                                    })
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(R::SM))
                                    .bg(P::surface())
                                    .border_1()
                                    .border_color(P::line())
                                    .hover(|s| s.bg(P::subtle()).border_color(P::line_strong()))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(tide_icon(I::Image, 13.0, P::ink2()))
                                    .child(tm(
                                        store.t("notebookInsertImage"),
                                        T::MICRO,
                                        P::ink2(),
                                    )),
                                ),
                        ),
                ),
            )
            .child(make_foot_status())
    } else {
        let chip = |id: &'static str, ic: I, key: &'static str, action: Box<dyn Fn() + 'static>| {
            ui_pressable(id, action)
                .h(px(28.0))
                .px(px(8.0))
                .rounded(px(R::SM))
                .bg(P::transparent())
                .border_1()
                .border_color(P::transparent())
                .hover(|s| s.bg(P::surface()).border_color(P::line()))
                .active(|s| s.opacity(0.84))
                .flex_row()
                .items_center()
                .gap(px(5.0))
                .child(tide_icon(ic, 13.0, P::ink2()))
                .child(tm(store.t(key), T::MICRO, P::ink2()))
        };
        ui_row(8.0)
            .test_id("nb-editor-footbar")
            .w_full()
            .h(px(42.0))
            .px(px(16.0))
            .border_t_1()
            .border_color(P::line())
            .bg(P::sheet_bg())
            .overflow_hidden()
            .items_center()
            .justify_between()
            .child(
                view().flex_1().min_w(px(0.0)).overflow_hidden().child(
                    scroll()
                        .w_full()
                        .horizontal()
                        .bounces(false)
                        .oarchat_horizontal_scroll()
                        .fading_edge_length(|| nsh_core::FadingEdge::both(px(14.0)))
                        .child(
                            ui_row(3.0)
                                .items_center()
                                .child(
                                    ui_pressable("nb-ins-slash", move || {
                                        let next = !nb.slash_popover_open.get_untracked();
                                        nb.close_popovers();
                                        nb.slash_popover_open.set(next);
                                    })
                                    .element_ref(&slash_btn_ref)
                                    .flex_shrink_0()
                                    .h(px(28.0))
                                    .px(px(8.0))
                                    .rounded(px(R::SM))
                                    .cursor(Cursor::Pointer)
                                    .border_1()
                                    .bg(move || {
                                        if nb.slash_popover_open.get() {
                                            P::accent_soft()
                                        } else {
                                            P::surface()
                                        }
                                    })
                                    .border_color(move || {
                                        if nb.slash_popover_open.get() {
                                            P::accent_border()
                                        } else {
                                            P::line()
                                        }
                                    })
                                    .hover(move |s| {
                                        s.bg(move || {
                                            if nb.slash_popover_open.get() {
                                                P::accent_soft()
                                            } else {
                                                P::subtle()
                                            }
                                        })
                                        .border_color(
                                            move || {
                                                if nb.slash_popover_open.get() {
                                                    P::accent_border()
                                                } else {
                                                    P::line_strong()
                                                }
                                            },
                                        )
                                    })
                                    .active(|s| s.opacity(0.84))
                                    .flex_row()
                                    .items_center()
                                    .gap(px(5.0))
                                    .child(tide_icon(I::Plus, 13.0, move || {
                                        if nb.slash_popover_open.get() {
                                            P::accent()
                                        } else {
                                            P::ink2()
                                        }
                                    }))
                                    .child(tm(
                                        store.t("notebookSlashTitle"),
                                        T::MICRO,
                                        move || {
                                            if nb.slash_popover_open.get() {
                                                P::accent()
                                            } else {
                                                P::ink2()
                                            }
                                        },
                                    )),
                                )
                                .child(chip(
                                    "nb-ins-image",
                                    I::Image,
                                    "notebookInsertImage",
                                    Box::new(move || {
                                        notebook_api::pick_and_insert_encrypted_images(store, nid)
                                    }),
                                ))
                                .child(chip(
                                    "nb-ins-todo",
                                    I::ListChecks,
                                    "notebookInsertTodo",
                                    Box::new(move || {
                                        notebook_api::insert_block_into_note(store, nid, "todo")
                                    }),
                                ))
                                .child(chip(
                                    "nb-ins-h2",
                                    I::Heading,
                                    "notebookInsertHeading",
                                    Box::new(move || {
                                        notebook_api::insert_block_into_note(store, nid, "h2")
                                    }),
                                ))
                                .child(chip(
                                    "nb-ins-callout",
                                    I::Info,
                                    "notebookInsertCallout",
                                    Box::new(move || {
                                        notebook_api::insert_block_into_note(store, nid, "callout")
                                    }),
                                ))
                                .child(chip(
                                    "nb-ins-code",
                                    I::Code,
                                    "notebookInsertCode",
                                    Box::new(move || {
                                        notebook_api::insert_block_into_note(store, nid, "code")
                                    }),
                                ))
                                .child(chip(
                                    "nb-ins-quote",
                                    I::Quote,
                                    "notebookInsertQuote",
                                    Box::new(move || {
                                        notebook_api::insert_block_into_note(store, nid, "quote")
                                    }),
                                )),
                        ),
                ),
            )
            .child(make_foot_status())
    };

    let toc_popover = when(
        move || nb.toc_popover_open.get() && show_secondary_icons.get() && !trashed,
        move || {
            let toc_hover_gate = new_scroll_hover_gate();
            let headings: Vec<(String, String)> = nb.notes.with(|all| {
                all.iter()
                    .find(|n| n.id == nid)
                    .map_or_else(Vec::new, |n| n.payload.headings())
            });
            let mut list = ui_col(2.0).w_full();
            if headings.is_empty() {
                list = list.child(view().px(px(8.0)).py(px(10.0)).child(tc(
                    store.t("notebookTocEmpty"),
                    T::CAPTION,
                    P::ink3(),
                )));
            } else {
                for (idx, (hid, htxt)) in headings.into_iter().enumerate() {
                    let hov = signal(false);
                    let row_uid = Uuid::new_v4();
                    list = list.child(
                        ui_pressable(&format!("nb-toc-item-{idx}"), move || {
                            nb.toc_popover_open.set(false);
                            nb.request_focus_block(hid.clone());
                        })
                        .w_full()
                        .min_h(px(30.0))
                        .px(px(8.0))
                        .rounded(px(R::SM))
                        .cursor(Cursor::Pointer)
                        .bg(move || {
                            if hov.get() {
                                P::subtle()
                            } else {
                                P::transparent()
                            }
                        })
                        .on_mouse_enter(move |_: &MouseEvent| {
                            toc_hover_gate.enter_item(row_uid, hov);
                        })
                        .on_mouse_leave(move |_: &MouseEvent| {
                            toc_hover_gate.leave_item(row_uid, hov);
                        })
                        .flex_row()
                        .items_center()
                        .overflow_hidden()
                        .child(
                            tm(htxt, T::CAPTION, P::ink())
                                .flex_1()
                                .min_w(px(0.0))
                                .truncate(),
                        ),
                    );
                }
            }
            let card = view()
                .test_id("nb-toc-popover")
                .w(px(244.0))
                .max_h(px(320.0))
                .p(px(8.0))
                .rounded(px(R::MD))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::menu_border())
                .shadow_lg()
                .cursor(Cursor::Default)
                .flex_col()
                .gap(px(4.0))
                .child(
                    ui_row(6.0)
                        .w_full()
                        .px(px(6.0))
                        .py(px(4.0))
                        .items_center()
                        .justify_between()
                        .child(tb(store.t("notebookTocTitle"), T::MICRO, P::ink3()))
                        .child(
                            ui_pressable("nb-toc-close", move || nb.toc_popover_open.set(false))
                                .w(px(22.0))
                                .h(px(22.0))
                                .rounded(px(R::XS))
                                .cursor(Cursor::Pointer)
                                .hover(|s| s.bg(P::subtle()))
                                .items_center()
                                .justify_center()
                                .child(tide_icon(I::Close, 12.0, P::ink3())),
                        ),
                )
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(250.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .on_scroll(move |ev: &ScrollEvent| {
                            toc_hover_gate.on_scroll_offset(ev.offset.y.0);
                        })
                        .child(list),
                );
            overlay()
                .anchor(&toc_btn_ref)
                .placement(Placement::Bottom)
                .align(Align::End)
                .offset(Points(6.0))
                .margin(Points(10.0))
                .on_press_outside(move |_: &Point<Points>| nb.toc_popover_open.set(false))
                .on_cancel(move |_: &()| nb.toc_popover_open.set(false))
                .child(card)
        },
    );

    let slash_popover = when(
        move || nb.slash_popover_open.get() && !trashed && !locked_hidden,
        move || {
            let item = |id: &'static str, ic: I, key: &'static str, cb: Box<dyn Fn() + 'static>| {
                ui_pressable(id, cb)
                    .w_full()
                    .h(px(32.0))
                    .px(px(8.0))
                    .rounded(px(R::SM))
                    .cursor(Cursor::Pointer)
                    .hover(|s| s.bg(P::subtle()))
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(tide_icon(ic, 14.0, P::accent()))
                    .child(tm(store.t(key), T::CAPTION, P::ink()))
            };
            let slash_items = ui_col(2.0)
                .w_full()
                .child(item(
                    "nb-slash-image",
                    I::Image,
                    "notebookInsertImage",
                    Box::new(move || {
                        nb.slash_popover_open.set(false);
                        notebook_api::clear_slash_trigger_paragraph_if_active(store, nid);
                        notebook_api::pick_and_insert_encrypted_images(store, nid);
                    }),
                ))
                .child(item(
                    "nb-slash-paragraph",
                    I::FileText,
                    "notebookInsertParagraph",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "paragraph")),
                ))
                .child(item(
                    "nb-slash-h2",
                    I::Heading,
                    "notebookInsertHeading",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "h2")),
                ))
                .child(item(
                    "nb-slash-todo",
                    I::ListChecks,
                    "notebookInsertTodo",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "todo")),
                ))
                .child(item(
                    "nb-slash-callout",
                    I::Info,
                    "notebookInsertCallout",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "callout")),
                ))
                .child(item(
                    "nb-slash-code",
                    I::Code,
                    "notebookInsertCode",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "code")),
                ))
                .child(item(
                    "nb-slash-quote",
                    I::Quote,
                    "notebookInsertQuote",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "quote")),
                ))
                .child(item(
                    "nb-slash-divider",
                    I::Minus,
                    "notebookInsertDivider",
                    Box::new(move || notebook_api::insert_block_into_note(store, nid, "divider")),
                ));
            let card = view()
                .test_id("nb-slash-popover")
                .w(px(228.0))
                .p(px(8.0))
                .rounded(px(R::MD))
                .bg(P::menu_surface())
                .border_1()
                .border_color(P::menu_border())
                .shadow_lg()
                .cursor(Cursor::Default)
                .flex_col()
                .gap(px(4.0))
                .child(
                    ui_row(6.0)
                        .w_full()
                        .px(px(6.0))
                        .py(px(4.0))
                        .items_center()
                        .justify_between()
                        .child(tb(store.t("notebookSlashTitle"), T::MICRO, P::ink3()))
                        .child(
                            ui_pressable("nb-slash-close", move || {
                                nb.slash_popover_open.set(false)
                            })
                            .w(px(22.0))
                            .h(px(22.0))
                            .rounded(px(R::XS))
                            .cursor(Cursor::Pointer)
                            .hover(|s| s.bg(P::subtle()))
                            .items_center()
                            .justify_center()
                            .child(tide_icon(
                                I::Close,
                                11.0,
                                P::ink3(),
                            )),
                        ),
                )
                .child(
                    scroll()
                        .w_full()
                        .max_h(px(280.0))
                        .bounces(false)
                        .oarchat_vertical_scroll(false)
                        .child(slash_items),
                );
            overlay()
                .anchor(&slash_btn_ref)
                .placement(Placement::Top)
                .align(Align::Start)
                .offset(Points(6.0))
                .margin(Points(10.0))
                .on_press_outside(move |_: &Point<Points>| nb.slash_popover_open.set(false))
                .on_cancel(move |_: &()| nb.slash_popover_open.set(false))
                .child(card)
        },
    );

    let drop_overlay = when(
        move || nb.drag_hover.get() && !trashed && !locked_hidden,
        move || {
            center_v(
                view()
                    .test_id("notebook-drop-overlay")
                    .absolute()
                    .inset(px(12.0))
                    .rounded(px(R::LG))
                    .bg(P::accent_soft())
                    .border_2()
                    .border_color(P::accent_border()),
            )
            .child(
                ui_col(8.0)
                    .items_center()
                    .child(tide_icon(I::Image, 28.0, P::accent()))
                    .child(tb(store.t("notebookDropTitle"), T::TITLE, P::ink()))
                    .child(tc(store.t("notebookDropSub"), T::CAPTION, P::ink2())),
            )
        },
    );

    let folder_picker_popover = when(
        move || nb.folder_picker_popover_open.get() && !trashed,
        move || nb_ctx::render_desktop_note_folder_picker_popover(store, nid, &folder_btn_ref),
    );

    let mode_popover = when(
        move || nb.mode_popover_open.get() && show_mode_trigger.get() && !trashed && !locked_hidden,
        move || {
            let vp = store.viewport.get_untracked();
            let close = move || nb.mode_popover_open.set(false);
            let spec = ContextMenuSpec::new("nb-editor-mode-popover", 214.0)
                .header(ContextMenuHeader {
                    thumb: None,
                    icon: None,
                    title: store.tr("notebookModeMenuTitle"),
                    subtitle: None,
                })
                .group(ContextMenuGroup::unnamed(vec![
                    ContextMenuRow::action(
                        "nb-mode-rich",
                        I::LayoutGrid,
                        store.tr("notebookModeRich"),
                        move || {
                            close();
                            notebook_api::set_notebook_editor_mode(
                                store,
                                nid,
                                NotebookEditorMode::RichBlocks,
                            );
                        },
                    )
                    .with_selected(cur_mode == NotebookEditorMode::RichBlocks),
                    ContextMenuRow::action(
                        "nb-mode-source",
                        I::Code,
                        store.tr("notebookModeSource"),
                        move || {
                            close();
                            notebook_api::set_notebook_editor_mode(
                                store,
                                nid,
                                NotebookEditorMode::MarkdownSource,
                            );
                        },
                    )
                    .with_selected(cur_mode == NotebookEditorMode::MarkdownSource),
                    ContextMenuRow::action(
                        "nb-mode-preview",
                        I::Eye,
                        store.tr("notebookModePreview"),
                        move || {
                            close();
                            notebook_api::set_notebook_editor_mode(
                                store,
                                nid,
                                NotebookEditorMode::ReadPreview,
                            );
                        },
                    )
                    .with_selected(cur_mode == NotebookEditorMode::ReadPreview),
                ]));
            let card = oarchat_context_menu_card(spec, vp.reduce_motion, false);
            overlay()
                .anchor(&mode_btn_ref)
                .placement(Placement::Bottom)
                .align(Align::End)
                .offset(Points(6.0))
                .margin(Points(10.0))
                .on_press_outside(move |_: &Point<Points>| close())
                .on_cancel(move |_: &()| close())
                .child(card)
        },
    );

    let more_popover = when(
        move || nb.more_popover_open.get(),
        move || nb_ctx::render_desktop_note_more_menu(store, &more_btn_ref, nid),
    );

    let mut editor_root = view()
        .relative()
        .flex_1()
        .size_full()
        .min_h(px(0.0))
        .flex_col()
        .child(topbar)
        .child(body)
        .child(footbar)
        .child(folder_picker_popover)
        .child(mode_popover)
        .child(toc_popover)
        .child(more_popover)
        .child(slash_popover)
        .child(drop_overlay);
    if !trashed && !locked_hidden {
        if cur_mode == NotebookEditorMode::RichBlocks {
            let key_opts = KeyOptions {
                when: nsh_core::keymap::When::Always,
                ..Default::default()
            };
            on_key_with("alt+shift+up", key_opts, move |_| {
                if store.overlay.with_untracked(Option::is_none)
                    && !nb.has_open_popover_or_menu()
                    && !nb.desktop_dir_drawer_open.get_untracked()
                    && nb.tag_editor_note_id.with_untracked(Option::is_none)
                    && let Some(bid) = nb.active_block_id.get_untracked()
                {
                    notebook_api::move_block(store, nid, &bid, -1);
                }
            });
            on_key_with("alt+shift+down", key_opts, move |_| {
                if store.overlay.with_untracked(Option::is_none)
                    && !nb.has_open_popover_or_menu()
                    && !nb.desktop_dir_drawer_open.get_untracked()
                    && nb.tag_editor_note_id.with_untracked(Option::is_none)
                    && let Some(bid) = nb.active_block_id.get_untracked()
                {
                    notebook_api::move_block(store, nid, &bid, 1);
                }
            });
        }
        editor_root = editor_root
            .on_file_drag_enter(move |_: &FileDragEvent| nb.drag_hover.set(true))
            .on_file_drag_leave(move |_: &()| nb.drag_hover.set(false))
            .on_file_drop(move |ev: &FileDropEvent| {
                notebook_api::handle_notebook_file_drop(store, nid, ev);
            });
    }
    editor_root
}

/* =========================================================================
3. MOBILE TOUCH-NATIVE LIST + DETAIL SCREENS
========================================================================= */
