use super::*;

pub(crate) fn is_block_dragging(nb: NotebookClientState, note_id: Uuid, block_id: &str) -> bool {
    nb.block_drop_target.with(|opt| {
        opt.as_ref()
            .is_some_and(|t| t.note_id == note_id && t.source_block_id == block_id)
    })
}

pub(crate) fn is_any_block_dragging(nb: NotebookClientState) -> bool {
    nb.block_drop_target.with(Option::is_some)
}

pub(crate) fn block_kind_icon(block: &NoteBlock) -> I {
    match block {
        NoteBlock::Heading { .. } => I::Heading,
        NoteBlock::Paragraph { .. } => I::FileText,
        NoteBlock::Todo { .. } => I::ListChecks,
        NoteBlock::Callout { .. } => I::Info,
        NoteBlock::Code { .. } => I::Code,
        NoteBlock::Quote { .. } => I::Quote,
        NoteBlock::Images { .. } => I::Image,
        NoteBlock::Divider { .. } => I::Minus,
        NoteBlock::Unknown(_) => I::FileText,
    }
}

pub(crate) fn block_drag_preview(store: ClientStore, block: &NoteBlock) -> View {
    let label = block_display_title(store, block);
    ui_row(7.0)
        .px(px(11.0))
        .py(px(7.0))
        .rounded(px(9.0))
        .bg(P::menu_surface())
        .border_1()
        .border_color(P::accent_border())
        .shadow_lg()
        .items_center()
        .child(tide_icon(I::GripVertical, 12.0, P::ink3()))
        .child(tide_icon(block_kind_icon(block), 13.5, P::accent()))
        .child(
            ui_txt(label, 12.0, FontWeight::SEMIBOLD, P::ink())
                .max_w(px(210.0))
                .line_height(px(16.0))
                .truncate(),
        )
}

/// Crisp 2px Tide Accent insertion indicator line with a 6px leading dot
/// (Notion / Linear Docs / OarChat Quiet Precision v5.0 parity).
pub(crate) fn block_drop_insertion_line(
    test_id: &str,
    visible: impl Fn() -> bool + 'static,
    bottom: bool,
) -> View {
    let dot = view()
        .w(px(6.0))
        .h(px(6.0))
        .rounded(px(R::FULL))
        .bg(P::accent());
    let bar = view().flex_1().h(px(2.0)).rounded(px(1.0)).bg(P::accent());
    let line = ui_row(0.0)
        .test_id(test_id)
        .absolute()
        .z_index(30)
        .left(px(6.0))
        .right(px(6.0))
        .h(px(6.0))
        .items_center()
        .pointer_events(PointerEvents::None)
        .opacity(move || if visible() { 1.0_f32 } else { 0.0_f32 })
        .child(dot)
        .child(bar);
    if bottom {
        line.bottom(px(-3.0))
    } else {
        line.top(px(-3.0))
    }
}

pub(super) fn parse_drag_payload(val: &DragValue) -> Option<NotebookBlockDragPayload> {
    val.downcast_ref::<NotebookBlockDragPayload>().cloned()
}

pub(super) fn drag_after_midpoint(ev: &DragEvent) -> bool {
    ev.position.y.0 >= ev.size.height.0 * 0.5
}

pub(super) fn set_drop_target_if_changed(
    store: ClientStore,
    next: Option<NotebookBlockDropTarget>,
    haptic_on_change: bool,
) {
    let nb = store.notebook;
    if nb.block_drop_target.get_untracked() != next {
        if haptic_on_change && next.is_some() {
            store.trigger_haptic(Haptic::Selection);
        }
        nb.block_drop_target.set(next);
    }
}

/// Notion-style dual-purpose 6-dot (`⋮⋮`) block handle on desktop editable
/// blocks:
/// - **Press & drag (`>= 4pt`)** initiates smooth 240Hz native block reordering
///   with floating Quiet Precision preview + edge auto-scrolling + Escape cancel.
/// - **Click (`< 4pt`) or right-click** opens the unified Block Context Menu.
pub(crate) fn block_handle_button(
    store: ClientStore,
    note_id: Uuid,
    block: &NoteBlock,
    editable: bool,
    hovered: Signal<bool>,
) -> View {
    if !editable {
        return view();
    }
    let nb = store.notebook;
    let block_id = block.id().to_string();
    let bid_vis = block_id.clone();
    let bid_op = block_id.clone();
    let bid_press = block_id.clone();
    let bid_ctx = block_id.clone();
    let handle_hov = signal(false);
    let payload = NotebookBlockDragPayload {
        note_id,
        block_id: block_id.clone(),
    };
    let preview = block_drag_preview(store, block);

    view()
        .test_id(&format!("nb-blk-handle-{block_id}"))
        .flex_shrink_0()
        .w(px(20.0))
        .h(px(24.0))
        .mt(px(1.0))
        .rounded(px(5.0))
        .cursor(Cursor::Grab)
        .tooltip(oarchat_tooltip(store.tr("notebookBlockHandleTip")))
        .drag_value(DragValue::new(payload))
        .drag_preview(preview)
        .on_mouse_enter(move |_: &MouseEvent| handle_hov.set(true))
        .on_mouse_leave(move |_: &MouseEvent| handle_hov.set(false))
        .on_press(move |ev: &PressEvent| {
            open_block_context_menu(
                store,
                note_id,
                &bid_press,
                ev.page_position.x.0,
                ev.page_position.y.0 + 6.0,
                false,
            );
        })
        .on_context_menu(move |ev: &ContextMenuEvent| {
            open_block_context_menu(
                store,
                note_id,
                &bid_ctx,
                ev.page_position.x.0,
                ev.page_position.y.0,
                false,
            );
        })
        .child(
            view()
                .size_full()
                .rounded(px(5.0))
                .pointer_events(PointerEvents::None)
                .bg(move || {
                    if is_block_ctx_target(nb, &bid_vis) || is_block_dragging(nb, note_id, &bid_vis)
                    {
                        P::accent_soft()
                    } else if hovered.get() && handle_hov.get() && !is_any_block_dragging(nb) {
                        P::subtle()
                    } else {
                        P::transparent()
                    }
                })
                .opacity(move || {
                    if hovered.get()
                        || is_block_ctx_target(nb, &bid_op)
                        || is_block_dragging(nb, note_id, &bid_op)
                    {
                        1.0_f32
                    } else {
                        0.0_f32
                    }
                })
                .items_center()
                .justify_center()
                .child(tide_icon(I::GripVertical, 12.5, P::ink3())),
        )
}

/// Attaches drop-target hit-testing, source dimming, and top/bottom 2px Tide
/// Accent insertion lines to an editable block row.
pub(crate) fn attach_block_drop_target(
    row: View,
    store: ClientStore,
    note_id: Uuid,
    block_id: String,
    block_idx: usize,
    editable: bool,
) -> View {
    if !editable {
        return row;
    }
    let nb = store.notebook;
    let bid_over = block_id.clone();
    let bid_leave = block_id.clone();
    let bid_clean = block_id.clone();
    let bid_drop = block_id.clone();
    let bid_dim = block_id.clone();
    let bid_z = block_id.clone();
    let bid_top = block_id.clone();
    let bid_bot = block_id.clone();

    // Clear stale `block_drop_target` if this drop target unmounts mid-drag
    // (e.g. remote sync `struct_rev` rebuild or note/mode switch; nsh-core does
    // not emit `DragLeave` on node release, #059).
    cleanup(move || {
        let is_mine = nb.block_drop_target.with_untracked(|opt| {
            opt.as_ref().is_some_and(|t| {
                t.note_id == note_id
                    && (t.target_block_id.as_deref() == Some(bid_clean.as_str())
                        || t.source_block_id == bid_clean)
            })
        });
        if is_mine {
            nb.block_drop_target.set(None);
        }
    });

    let top_line = block_drop_insertion_line(
        &format!("nb-drop-before-{block_id}"),
        move || {
            nb.block_drop_target.with(|opt| {
                matches!(
                    opt,
                    Some(t) if !t.is_noop
                        && t.note_id == note_id
                        && t.target_block_id.as_deref() == Some(bid_top.as_str())
                        && !t.after
                )
            })
        },
        false,
    );
    let bot_line = block_drop_insertion_line(
        &format!("nb-drop-after-{block_id}"),
        move || {
            nb.block_drop_target.with(|opt| {
                matches!(
                    opt,
                    Some(t) if !t.is_noop
                        && t.note_id == note_id
                        && t.target_block_id.as_deref() == Some(bid_bot.as_str())
                        && t.after
                )
            })
        },
        true,
    );

    row.relative()
        .z_index(move || {
            let active = nb.block_drop_target.with(|opt| {
                matches!(
                    opt,
                    Some(t) if !t.is_noop
                        && t.note_id == note_id
                        && t.target_block_id.as_deref() == Some(bid_z.as_str())
                )
            });
            if active { 15 } else { 0 }
        })
        .opacity(move || {
            if is_block_dragging(nb, note_id, &bid_dim) {
                0.38_f32
            } else {
                1.0_f32
            }
        })
        .can_drop(CanDrop::new(move |val: &DragValue| {
            parse_drag_payload(val).is_some_and(|p| p.note_id == note_id)
        }))
        .on_drag_over(move |ev: &DragEvent| {
            let Some(src) = parse_drag_payload(&ev.value) else {
                return;
            };
            if src.note_id != note_id {
                return;
            }
            if nb.context_menu.with_untracked(Option::is_some) {
                nb.close_context_menu();
            }
            let after = drag_after_midpoint(ev);
            let raw_slot = block_idx + usize::from(after);
            let src_idx = nb
                .find_any_note(note_id)
                .and_then(|n| n.payload.blocks.iter().position(|b| b.id() == src.block_id));
            let is_noop = src.block_id == bid_over
                || src_idx.is_some_and(|si| raw_slot == si || raw_slot == si + 1);
            let touch = store.viewport_flags_memo.get_untracked().is_touch && !is_noop;
            set_drop_target_if_changed(
                store,
                Some(NotebookBlockDropTarget {
                    note_id,
                    source_block_id: src.block_id,
                    target_block_id: Some(bid_over.clone()),
                    after,
                    raw_slot,
                    is_noop,
                }),
                touch,
            );
        })
        .on_drag_leave(move |_: &DragEvent| {
            let is_mine = nb.block_drop_target.with_untracked(|opt| {
                opt.as_ref().is_some_and(|t| {
                    t.note_id == note_id && t.target_block_id.as_deref() == Some(bid_leave.as_str())
                })
            });
            if is_mine {
                nb.block_drop_target.set(None);
            }
        })
        .on_drop(move |ev: &DragEvent| {
            nb.block_drop_target.set(None);
            let Some(src) = parse_drag_payload(&ev.value) else {
                return;
            };
            if src.note_id != note_id || src.block_id == bid_drop {
                return;
            }
            let after = drag_after_midpoint(ev);
            let raw_slot = block_idx + usize::from(after);
            if notebook_api::move_block_to_slot(store, note_id, &src.block_id, raw_slot)
                && store.viewport_flags_memo.get_untracked().is_touch
            {
                store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
            }
        })
        .child(top_line)
        .child(bot_line)
}

/// Attaches end-of-document drop target behavior to `nb-doc-tail-area` so
/// dragging any block down into the open canvas drops it cleanly at the end.
pub(crate) fn attach_tail_drop_target(
    tail: View,
    store: ClientStore,
    note_id: Uuid,
    total_blocks: usize,
) -> View {
    let nb = store.notebook;
    cleanup(move || {
        let is_tail = nb.block_drop_target.with_untracked(|opt| {
            opt.as_ref()
                .is_some_and(|t| t.note_id == note_id && t.target_block_id.is_none())
        });
        if is_tail {
            nb.block_drop_target.set(None);
        }
    });
    let top_line = block_drop_insertion_line(
        "nb-drop-tail",
        move || {
            nb.block_drop_target.with(|opt| {
                matches!(
                    opt,
                    Some(t) if !t.is_noop && t.note_id == note_id && t.target_block_id.is_none()
                )
            })
        },
        false,
    );

    tail.relative()
        .can_drop(CanDrop::new(move |val: &DragValue| {
            parse_drag_payload(val).is_some_and(|p| p.note_id == note_id)
        }))
        .on_drag_over(move |ev: &DragEvent| {
            let Some(src) = parse_drag_payload(&ev.value) else {
                return;
            };
            if src.note_id != note_id {
                return;
            }
            let src_idx = nb
                .find_any_note(note_id)
                .and_then(|n| n.payload.blocks.iter().position(|b| b.id() == src.block_id));
            let is_noop = src_idx.is_some_and(|si| si + 1 >= total_blocks);
            let touch = store.viewport_flags_memo.get_untracked().is_touch && !is_noop;
            set_drop_target_if_changed(
                store,
                Some(NotebookBlockDropTarget {
                    note_id,
                    source_block_id: src.block_id,
                    target_block_id: None,
                    after: true,
                    raw_slot: total_blocks,
                    is_noop,
                }),
                touch,
            );
        })
        .on_drag_leave(move |_: &DragEvent| {
            let is_tail = nb.block_drop_target.with_untracked(|opt| {
                opt.as_ref()
                    .is_some_and(|t| t.note_id == note_id && t.target_block_id.is_none())
            });
            if is_tail {
                nb.block_drop_target.set(None);
            }
        })
        .on_drop(move |ev: &DragEvent| {
            nb.block_drop_target.set(None);
            let Some(src) = parse_drag_payload(&ev.value) else {
                return;
            };
            if src.note_id != note_id {
                return;
            }
            if notebook_api::move_block_to_slot(store, note_id, &src.block_id, total_blocks)
                && store.viewport_flags_memo.get_untracked().is_touch
            {
                store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
            }
        })
        .child(top_line)
}

/// Touch-Native Mobile Block Reorder Canvas (`320pt`–`430pt` safe):
/// - Dismisses virtual keyboard clutter and renders each block as a calm
///   Ceramic card with a `44×44pt` instant-drag `⋮⋮` handle on the right.
/// - Touching anywhere on the card body scrolls the list normally; dragging
///   the `⋮⋮` handle immediately claims vertical pan (0ms wait), tracks the
///   thumb with 240Hz `translate_y`, fires `Haptic::Selection` on every slot
///   crossing, shows a crisp 2px `P::accent()` insertion line, and commits on
///   release via `move_block_to_slot`.
pub(crate) fn render_mobile_reorder_canvas(
    store: ClientStore,
    note: &DecryptedNotebookNote,
) -> View {
    let nb = store.notebook;
    let nid = note.id;
    let total = note.payload.blocks.len();
    let all_ids = std::sync::Arc::new(
        note.payload
            .blocks
            .iter()
            .map(|b| b.id().to_string())
            .collect::<Vec<_>>(),
    );
    nb.mobile_reorder_rects.with(|m| m.clear());
    // Clear active `mobile_drag` when the reorder canvas rebuilds (`struct_rev`)
    // or unmounts so a mid-drag remote sync never freezes a lifted card (#060).
    cleanup(move || {
        let is_mine = nb
            .mobile_drag
            .with_untracked(|opt| opt.as_ref().is_some_and(|d| d.note_id == nid));
        if is_mine {
            nb.mobile_drag.set(None);
        }
    });

    let mut list = ui_col(8.0)
        .test_id("nb-m-reorder-list")
        .w_full()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(48.0))
        .child(
            view().w_full().px(px(2.0)).pb(px(4.0)).child(
                ui_txt(
                    store.tr("notebookReorderHint"),
                    12.0,
                    FontWeight::NORMAL,
                    P::ink3(),
                )
                .line_height(px(18.0)),
            ),
        );

    for (b_idx, block) in note.payload.blocks.iter().enumerate() {
        let bid = block.id().to_string();
        let bid_lay = bid.clone();
        let bid_bg = bid.clone();
        let bid_bd = bid.clone();
        let bid_z = bid.clone();
        let bid_sc = bid.clone();
        let bid_ty = bid.clone();
        let bid_top = bid.clone();
        let bid_bot = bid.clone();
        let bid_grant = bid.clone();
        let bid_move = bid.clone();
        let ids_move = std::sync::Arc::clone(&all_ids);
        let label = block_display_title(store, block);
        let ic = block_kind_icon(block);

        let top_line = block_drop_insertion_line(
            &format!("nb-m-drop-before-{bid_top}"),
            move || {
                nb.mobile_drag.with(|opt| {
                    matches!(
                        opt,
                        Some(d) if d.note_id == nid
                            && d.target_slot == b_idx
                            && d.target_slot != d.source_idx
                            && d.target_slot != d.source_idx + 1
                    )
                })
            },
            false,
        );
        let is_last = b_idx + 1 == total;
        let bot_line = block_drop_insertion_line(
            &format!("nb-m-drop-after-{bid_bot}"),
            move || {
                is_last
                    && nb.mobile_drag.with(|opt| {
                        matches!(
                            opt,
                            Some(d) if d.note_id == nid
                                && d.target_slot == total
                                && d.source_idx + 1 < total
                        )
                    })
            },
            true,
        );

        let handle = view()
            .test_id(&format!("nb-m-reorder-handle-{bid}"))
            .flex_shrink_0()
            .w(px(44.0))
            .h(px(44.0))
            .rounded(px(10.0))
            .bg(P::transparent())
            .items_center()
            .justify_center()
            .claim_touches(nsh_core::element::TouchClaim::on_pan(
                nsh_core::PanActivation::default(),
            ))
            .on_responder_grant(move |_: &nsh_core::element::ResponderEvent| {
                store.trigger_haptic(Haptic::Impact(HapticImpact::Medium));
                nb.mobile_drag.set(Some(NotebookMobileDragState {
                    note_id: nid,
                    source_block_id: bid_grant.clone(),
                    source_idx: b_idx,
                    delta_y: 0.0,
                    target_slot: b_idx,
                }));
            })
            .on_responder_move(move |ev: &nsh_core::element::ResponderEvent| {
                let dy = ev.gesture.delta.y.0;
                let (base_y, base_h) = nb
                    .mobile_reorder_rects
                    .with(|m| m.get(&bid_move).copied())
                    .unwrap_or((b_idx as f32 * 62.0, 54.0));
                let drag_center_y = base_y + base_h * 0.5 + dy;
                let next_slot = nb.mobile_reorder_rects.with(|rects| {
                    notebook_api::compute_mobile_reorder_slot(&ids_move, rects, drag_center_y)
                });
                let prev_slot = nb
                    .mobile_drag
                    .with_untracked(|opt| opt.as_ref().map(|d| d.target_slot));
                // Do not fire haptic feedback when crossing between the two
                // no-op slots (`b_idx` and `b_idx + 1`) around the card itself (#060).
                let is_noop_slot = next_slot == b_idx || next_slot == b_idx + 1;
                if prev_slot.is_some_and(|p| p != next_slot) && !is_noop_slot {
                    store.trigger_haptic(Haptic::Selection);
                }
                nb.mobile_drag.set(Some(NotebookMobileDragState {
                    note_id: nid,
                    source_block_id: bid_move.clone(),
                    source_idx: b_idx,
                    delta_y: dy,
                    target_slot: next_slot,
                }));
            })
            .on_responder_release(move |_: &nsh_core::element::ResponderEvent| {
                let drag = nb.mobile_drag.get_untracked();
                nb.mobile_drag.set(None);
                if let Some(d) = drag
                    && notebook_api::move_block_to_slot(
                        store,
                        nid,
                        &d.source_block_id,
                        d.target_slot,
                    )
                {
                    store.trigger_haptic(Haptic::Impact(HapticImpact::Light));
                }
            })
            .on_responder_terminate(move |_: &nsh_core::element::ResponderEvent| {
                nb.mobile_drag.set(None);
            })
            .child(tide_icon(I::GripVertical, 18.0, P::ink3()));

        let card = view()
            .key(format!("nb-m-re-{bid}"))
            .test_id(&format!("nb-m-reorder-row-{bid}"))
            .relative()
            .w_full()
            .min_h(px(54.0))
            .pl(px(12.0))
            .pr(px(4.0))
            .py(px(5.0))
            .rounded(px(12.0))
            .bg(move || {
                let active = nb
                    .mobile_drag
                    .with(|opt| opt.as_ref().is_some_and(|d| d.source_block_id == bid_bg));
                if active {
                    P::accent_soft()
                } else {
                    P::surface()
                }
            })
            .border_1()
            .border_color(move || {
                let active = nb
                    .mobile_drag
                    .with(|opt| opt.as_ref().is_some_and(|d| d.source_block_id == bid_bd));
                if active {
                    P::accent_border()
                } else {
                    P::line()
                }
            })
            .shadow_2xs()
            .z_index(move || {
                let active = nb
                    .mobile_drag
                    .with(|opt| opt.as_ref().is_some_and(|d| d.source_block_id == bid_z));
                if active { 20 } else { 0 }
            })
            .scale(move || {
                let active = nb
                    .mobile_drag
                    .with(|opt| opt.as_ref().is_some_and(|d| d.source_block_id == bid_sc));
                if active && !store.viewport.with(|v| v.reduce_motion) {
                    1.015_f32
                } else {
                    1.0_f32
                }
            })
            .translate_y(move || {
                let dy = nb.mobile_drag.with(|opt| {
                    opt.as_ref()
                        .filter(|d| d.source_block_id == bid_ty)
                        .map_or(0.0, |d| d.delta_y)
                });
                px(dy)
            })
            .on_layout(move |b: &Bounds<Points>| {
                nb.mobile_reorder_rects.with(|m| {
                    m.insert(bid_lay.clone(), (b.origin.y.0, b.size.height.0));
                });
            })
            .flex_row()
            .items_center()
            .gap(px(10.0))
            .child(
                view()
                    .flex_shrink_0()
                    .w(px(30.0))
                    .h(px(30.0))
                    .rounded(px(8.0))
                    .bg(P::subtle())
                    .items_center()
                    .justify_center()
                    .child(tide_icon(ic, 15.0, P::accent())),
            )
            .child(
                view().flex_1().min_w(px(0.0)).child(
                    ui_txt(
                        label,
                        T::scaled(15.0, store.viewport.get_untracked().text_scale),
                        FontWeight::MEDIUM,
                        P::ink(),
                    )
                    .line_height(px(T::scaled_line_height(
                        21.0,
                        store.viewport.get_untracked().text_scale,
                    )))
                    .truncate(),
                ),
            )
            .child(handle)
            .child(top_line)
            .child(bot_line);

        list = list.child(card);
    }

    view()
        .flex_1()
        .min_h(px(0.0))
        .w_full()
        .bg(P::canvas())
        .overflow_hidden()
        .child(
            scroll()
                .test_id("nb-m-reorder-scroll")
                .size_full()
                .bg(P::canvas())
                .bounces(false)
                .oarchat_vertical_scroll(true)
                .child(list),
        )
}
