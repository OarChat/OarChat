use crate::state::{ActiveOverlay, ClientStore, ComposerEditorAction, ReactionPickerAnchor};
use nsh_core::{element::input, geometry::relative, prelude::*};
use oarchat_i18n::emoji_catalog::{
    ALL_EMOJI_CATEGORIES, EmojiCategory, EmojiEntry, SKIN_TONES, apply_skin_tone_to_glyph,
    emoji_catalog,
};
use oarchat_theme::TideRadius as R;
use oarchat_ui::{
    OarChatScrollExt, TideAdaptivePalette as P, TideIcon as I, ViewportProfile, enter_modal_sheet,
    enter_popover, fade_backdrop, oarchat_tooltip, tide_icon, ui_divider, ui_pressable, ui_row,
    ui_txt,
};
use std::sync::Arc;

#[derive(Clone)]
enum GridRow {
    Hdr(&'static str),
    Row(&'static str, Vec<&'static EmojiEntry>),
}

impl PartialEq for GridRow {
    fn eq(&self, o: &Self) -> bool {
        match (self, o) {
            (Self::Hdr(a), Self::Hdr(b)) => a == b,
            (Self::Row(pa, ea), Self::Row(pb, eb)) => {
                pa == pb
                    && ea.len() == eb.len()
                    && ea.iter().zip(eb).all(|(a, b)| a.glyph == b.glyph)
            }
            _ => false,
        }
    }
}

type GridState = (bool, usize, EmojiCategory, bool, Arc<Vec<GridRow>>);

macro_rules! ep_fns {
    ($($ fn_kw:ident $n:ident($($a:tt)*) $(-> $r:ty)? => $b:expr;)*) => {
        $($fn_kw $n($($a)*) $(-> $r)? { $b })*
    };
}

ep_fns! {
    fn cat_icon(c: EmojiCategory) -> I => {
        [I::Clock, I::Smile, I::PawPrint, I::Utensils, I::Trophy, I::Plane, I::Lightbulb, I::Hash, I::Flag][c.index()]
    };
    fn cbox(v: View, w: f32, h: f32, r: f32) -> View => v.w(px(w)).h(px(h)).rounded(px(r)).items_center().justify_center();
    fn bdr(v: View, bg: AdaptiveColor, bc: AdaptiveColor) -> View => v.bg(bg).border_1().border_color(bc);
    fn fill_box() -> View => view().flex_1().min_h(px(0.0)).w_full();
    fn hscroll(fade: f32, child: View) -> Scroll => {
        scroll().horizontal().bounces(false).oarchat_horizontal_scroll().fading_edge_length(move || nsh_core::FadingEdge::both(px(fade))).child(child)
    };
    fn dismiss_picker(s: ClientStore) => {
        if s.emoji_picker_for_status.get_untracked() {
            batch(|| {
                s.emoji_picker_for_status.set(false);
                s.emoji_search_query.set(String::new());
                s.reaction_picker_anchor.set(ReactionPickerAnchor::None);
                if s.overlay.get_untracked() == Some(ActiveOverlay::EmojiPicker) {
                    s.overlay.set(Some(ActiveOverlay::CustomStatusSheet));
                }
            });
            return;
        }
        batch(|| {
            s.emoji_target_message_id.set(None);
            s.reaction_picker_anchor.set(ReactionPickerAnchor::None);
            s.emoji_picker_for_thread.set(false);
            s.composer_emoji_open.set(false);
            s.thread_emoji_open.set(false);
            s.support.emoji_picker_open.set(false);
            s.emoji_search_query.set(String::new());
            if s.overlay.get_untracked() == Some(ActiveOverlay::EmojiPicker) {
                s.overlay.set(None);
            }
        });
    };
    fn render_skin_tone_control(s: ClientStore, open: Signal<bool>, mob: bool) -> View => {
        let m = mob as usize;
        view().child(dynamic(move || {
            let act = s.emoji_skin_tone.get();
            if !open.get() {
                let p = bdr(view().h(px([22.0, 34.0][m])).px(px([5.0, 9.0][m])).rounded(px([6.0, 8.0][m])), P::surface(), P::line())
                    .hover(|st| st.bg(P::subtle()).border_color(P::line_strong()))
                    .items_center().justify_center()
                    .child(text(apply_skin_tone_to_glyph("✋", &act)).text_size(px([13.0, 16.0][m])));
                return ui_pressable("emoji-skin-tone-toggle", move || open.set(true))
                    .min_w(px([24.0, 44.0][m])).h(px([22.0, 44.0][m])).items_center().justify_center().child(p);
            }
            let mut t = bdr(
                ui_row([1.0, 2.0][m]).test_id("emoji-skin-tone-tray").h(px([24.0, 44.0][m])).px(px(3.0)).rounded(px([7.0, 10.0][m])),
                P::surface(), P::line_strong(),
            );
            for (i, &tone) in SKIN_TONES.iter().enumerate() {
                let (ts, sel) = (tone.to_string(), act == tone);
                let ic = cbox(view(), [22.0, 36.0][m], [20.0, 34.0][m], [5.0, 7.0][m])
                    .bg([P::transparent(), P::subtle()][sel as usize]).hover(|st| st.bg(P::subtle()))
                    .child(text(apply_skin_tone_to_glyph("✋", tone)).text_size(px([13.0, 16.0][m])));
                let b = ui_pressable(&format!("emoji-skin-tone-{i}"), move || {
                    s.set_emoji_skin_tone(ts.clone());
                    open.set(false);
                });
                t = t.child(cbox(b, [22.0, 44.0][m], [20.0, 44.0][m], 0.0).child(ic));
            }
            t
        }))
    };
    fn render_emoji_row(
        s: ClientStore, entries: &[&'static EmojiEntry], grid_geom: (usize, f32), mob: bool,
        hov: Signal<Option<&'static EmojiEntry>>, hover_gate: crate::message_stream::StreamHoverGate, pfx: &'static str,
    ) -> View => {
        let (cols, pad) = grid_geom;
        let (ch, gs) = ([38.0, 44.0][mob as usize], [22.0, 26.0][mob as usize]);
        let mut row = ui_row(2.0).w_full().px(px(pad)).pb(px(2.0));
        for &e in entries {
            let gt = text(move || s.emoji_skin_tone.with(|t| e.with_skin_tone_cow(t).into_owned()))
                .text_size(px(gs)).line_height(px(gs * 1.1));
            let mut c = ui_pressable(&format!("{pfx}-{}", e.glyph), move || {
                let t = s.emoji_skin_tone.get_untracked();
                handle_emoji_selected(s, e.with_skin_tone_cow(&t).as_ref());
            }).flex_1().min_w(px(0.0)).h(px(ch)).rounded(px(7.0))
              .bg(P::transparent()).hover(|st| st.bg(P::subtle())).items_center().justify_center().child(gt);
            if !mob {
                c = c.on_mouse_enter(move |_: &MouseEvent| {
                    if !hover_gate.is_scrolling() {
                        hov.set(Some(e));
                    }
                })
                .on_mouse_leave(move |_: &MouseEvent| {
                    if hov.get_untracked().is_some_and(|x| x.glyph == e.glyph) { hov.set(None); }
                });
            }
            row = row.child(c);
        }
        #[allow(unused_mut)]
        let mut out = (entries.len()..cols).fold(row, |r, _| r.child(view().flex_1().min_w(px(0.0)).h(px(ch))));
        #[cfg(target_arch = "wasm32")]
        if !mob {
            out = out.pointer_events(move || {
                if hover_gate.suppress_pointer_active() {
                    PointerEvents::None
                } else {
                    PointerEvents::Auto
                }
            });
        }
        out
    };
    fn render_search_bar(s: ClientStore, m: usize) -> View => {
        let composing = signal(false);
        let i = input().test_id("emoji-search-input").auto_correct(false).flex_1().min_w(px(0.0)).h(px([30.0, 40.0][m]))
            .bg(P::transparent()).text_color(P::ink()).text_size(px([13.0, 14.0][m]))
            .value(move || s.emoji_search_query.get())
            .placeholder(move || s.t("emojiSearchHint").to_string())
            .on_composition_change(move |c: &nsh_core::element::Composition| {
                composing.set(c.composing);
            })
            .on_change(move |v: &str| s.emoji_search_query.set(v.to_string()))
            .on_key_down(move |ev: &KeyEvent| {
                if ev.key == "Escape" {
                    s.mark_escape_consumed();
                    if !composing.get_untracked() {
                        dismiss_picker(s);
                    }
                }
            });
        let clr = when(move || !s.emoji_search_query.get().is_empty(), move || {
            cbox(ui_pressable("emoji-picker-search-clear", move || s.emoji_search_query.set(String::new())), [24.0, 44.0][m], [24.0, 44.0][m], R::SM)
                .hover(|st| st.bg(P::surface())).child(tide_icon(I::Close, 14.0, P::ink3()))
        });
        let bx = bdr(ui_row(6.0).w_full().min_h(px([34.0, 44.0][m])).pl(px(10.0)).pr(px([6.0, 2.0][m])).rounded(px([9.0, 10.0][m])), P::subtle(), P::line())
            .child(view().flex_shrink_0().child(tide_icon(I::Search, [15.0, 16.0][m], P::ink3()))).child(i).child(clr);
        view().w_full().px(px([10.0, 14.0][m])).pt(px([10.0, 4.0][m])).pb(px(6.0)).child(bx)
    };
    fn render_category_strip(s: ClientStore, open: Signal<bool>, mob: bool) -> View => {
        let m = mob as usize;
        let is_q = computed(move || s.emoji_search_query.with(|q| !q.trim().is_empty()));
        view().w_full().child(dynamic(move || {
            let (act, q, rec) = (EmojiCategory::from_index(s.emoji_category.get()), is_q.get(), s.recent_emojis.with_untracked(|r| !r.is_empty()));
            let tab = |cat: EmojiCategory| -> View {
                let (sel, lbl) = (!q && act == cat, s.t(cat.label_key(rec)).to_string());
                let b = ui_pressable(&format!("emoji-cat-{}", cat.id()), move || {
                    if s.emoji_search_query.with_untracked(|x| !x.is_empty()) { s.emoji_search_query.set(String::new()); }
                    s.emoji_category.set(cat.index());
                    open.set(false);
                });
                let (bg, hbg) = ([P::transparent(), P::accent_soft()][sel as usize], [P::subtle(), P::accent_soft()][sel as usize]);
                let b = cbox(b, [32.0, 44.0][m], [28.0, 44.0][m], [7.0, 10.0][m]).bg(bg).hover(move |st| st.bg(hbg))
                    .child(tide_icon(cat_icon(cat), [15.0, 18.0][m], [P::ink3(), P::accent()][sel as usize]));
                if mob { b } else { view().flex_1().items_center().justify_center().child(b.tooltip(oarchat_tooltip(SharedString::from(lbl)))) }
            };
            if mob {
                view().w_full().h(px(44.0)).child(hscroll(14.0, ALL_EMOJI_CATEGORIES.iter().fold(ui_row(2.0).px(px(10.0)), |r, &c| r.child(tab(c)))))
            } else {
                ALL_EMOJI_CATEGORIES.iter().fold(ui_row(0.0).w_full().px(px(8.0)).justify_between(), |r, &c| r.child(tab(c)))
            }
        }))
    };
    fn build_grid_memo(s: ClientStore, cols: usize) -> Memo<GridState> => computed(move || {
        let (cat, db) = (EmojiCategory::from_index(s.emoji_category.get()), emoji_catalog());
        let (q_on, res) = s.emoji_search_query.with(|q| {
            let t = q.trim();
            (!t.is_empty(), if t.is_empty() { Vec::new() } else { db.search(t) })
        });
        let (rec, mut rows, step) = (s.recent_emojis.with(|r| !r.is_empty()), Vec::new(), cols.max(1));
        if !q_on && cat == EmojiCategory::Recent {
            let mut fq: Vec<&'static EmojiEntry> = Vec::with_capacity(cols * 2);
            s.recent_emojis.with(|raw| {
                for g in raw {
                    if fq.len() < cols * 2 && let Some(e) = db.lookup(g) && !fq.iter().any(|x| x.glyph == e.glyph) {
                        fq.push(e);
                    }
                }
            });
            rows.extend(fq.chunks(step).map(|c| GridRow::Row("emoji-tile", c.to_vec())));
            rows.push(GridRow::Hdr("emojiCategorySmileys"));
            rows.extend(db.entries_for(EmojiCategory::Smileys).chunks(step).map(|c| GridRow::Row("emoji-smiley", c.iter().collect())));
        } else if q_on {
            rows.extend(res.chunks(step).map(|c| GridRow::Row("emoji-tile", c.to_vec())));
        } else {
            rows.extend(db.entries_for(cat).chunks(step).map(|c| GridRow::Row("emoji-tile", c.iter().collect())));
        }
        (q_on, res.len(), cat, rec, Arc::new(rows))
    });
    fn render_desktop_footer(s: ClientStore, hov: Signal<Option<&'static EmojiEntry>>, open: Signal<bool>) -> View => {
        let prv = view().flex_1().min_w(px(0.0)).child(dynamic(move || {
            let (loc, tone) = (s.locale.get(), s.emoji_skin_tone.get());
            if let Some(e) = hov.get() {
                ui_row(7.0).child(text(e.with_skin_tone(&tone)).text_size(px(16.0)))
                    .child(ui_txt(e.label(loc).to_string(), 12.0, FontWeight::MEDIUM, P::ink2()).flex_1().min_w(px(0.0)).truncate())
            } else {
                let hint_key = if s.emoji_target_message_id.with(Option::is_some) {
                    "emojiFooterReactionHint"
                } else if s.emoji_picker_for_status.get() {
                    "emojiFooterStatusHint"
                } else {
                    "emojiFooterDesktopHint"
                };
                ui_row(0.0).child(text(s.t(hint_key)).truncate().text_size(px(11.0)).text_color(P::ink4()))
            }
        }));
        ui_row(6.0).test_id("emoji-picker-footer").w_full().min_h(px(34.0)).px(px(10.0)).py(px(4.0))
            .bg(P::subtle()).border_t_1().border_color(P::line()).justify_between()
            .child(prv).child(view().flex_shrink_0().child(render_skin_tone_control(s, open, false)))
    };
    fn render_emoji_picker_interior(s: ClientStore, p: ViewportProfile, mob: bool) -> View => {
        let (m, hov, open) = (mob as usize, signal(None), signal(false));
        let hover_gate = crate::message_stream::StreamHoverGate::new(nsh_core::prelude::Owner::current());
        if !mob {
            hover_gate.set_on_scroll_start(std::rc::Rc::new(move || {
                if hov.with_untracked(Option::is_some) {
                    hov.try_set(None);
                }
            }));
        }
        let (cols, pad) = (if mob && p.width < 400.0 { 7 } else { 8 }, [8.0, 10.0][m]);
        let gm = build_grid_memo(s, cols);
        let ht = ui_txt(move || {
            let (q, cnt, cat, rec, _) = gm.get();
            if q { s.tr_args("emojiSearchResultsHeader", &[("count", &cnt.to_string())]) } else { s.t(cat.label_key(rec)).to_string() }
        }, 11.0, FontWeight::SEMIBOLD, P::ink3()).flex_1().min_w(px(0.0)).truncate();
        let mut hdr = ui_row(8.0).w_full().pl(px([11.0, 14.0][m])).pr(px([11.0, 10.0][m])).pt(px([7.0, 4.0][m])).pb(px(4.0)).justify_between().child(ht);
        if mob {
            hdr = hdr.child(when(move || !open.get(), move || render_skin_tone_control(s, open, true)));
        }
        let mtray = if mob {
            view().w_full().child(when(move || open.get(), move || {
                view().w_full().px(px(12.0)).pb(px(4.0)).flex_row().justify_end().child(hscroll(10.0, render_skin_tone_control(s, open, true)))
            }))
        } else { view() };
        let empty = computed(move || gm.with(|(_, _, _, _, r)| r.is_empty()));
        let gv = fill_box().test_id("emoji-grid").child(dynamic(move || {
            if empty.get() {
                return view().key("emoji-grid-empty").w_full().py(px(28.0)).px(px(16.0)).items_center().justify_center()
                    .child(text(move || s.t("emojiSearchEmpty")).text_size(px(13.0)).text_color(P::ink3())).into_element();
            }
            list(
                move || gm.with(|(_, _, _, _, r)| r.len()),
                move |pos| {
                    let rm = computed(move || gm.with(|(_, _, _, _, r)| r.get(pos.index()).cloned()));
                    view().w_full().child(dynamic(move || match rm.get() {
                        Some(GridRow::Hdr(k)) => view().key("emoji-hdr").w_full().px(px(pad + 3.0)).pt(px(10.0)).pb(px(5.0))
                            .child(ui_txt(move || s.t(k), 11.0, FontWeight::SEMIBOLD, P::ink3())),
                        Some(GridRow::Row(px, e)) => render_emoji_row(s, &e, (cols, pad), mob, hov, hover_gate, px).key("emoji-row"),
                        None => view().key("emoji-none"),
                    }))
                },
            ).key("emoji-grid-list").key_at(move |i| gm.with(|(_, _, _, _, r)| match r.get(i) {
                Some(GridRow::Hdr(k)) => format!("hdr:{k}"),
                Some(GridRow::Row(p, e)) => format!("{p}:{}", e.first().map_or("", |x| x.glyph.as_str())),
                None => i.to_string(),
            })).bounces(false).oarchat_vertical_scroll(false).keyboard_dismiss_mode(KeyboardDismissMode::OnDrag).on_scroll(move |ev: &ScrollEvent| {
                hover_gate.on_scroll_offset(ev.offset.y.0);
            }).size_full().into_element()
        }));
        let body = fill_box().flex_col().child(hdr).child(mtray).child(gv);
        let col = view().w_full().h_full().flex_col().child(render_search_bar(s, m))
            .child(render_category_strip(s, open, mob)).child(ui_divider().mt(px([5.0, 2.0][m]))).child(body);
        if mob { col } else { col.child(render_desktop_footer(s, hov, open)) }
    };
}

pub fn dismiss_reaction_picker(store: ClientStore) {
    store.dismiss_anchored_reaction_picker();
}

pub fn handle_emoji_selected(store: ClientStore, raw_glyph: &str) {
    if store.emoji_picker_for_status.get_untracked() {
        store.record_recent_emoji(raw_glyph);
        store.trigger_haptic(nsh_core::Haptic::Selection);
        batch(|| {
            store.status_draft_emoji.set(raw_glyph.to_string());
            store.status_editor_error.set(None);
            store.emoji_picker_for_status.set(false);
            store.reaction_picker_anchor.set(ReactionPickerAnchor::None);
            store.emoji_search_query.set(String::new());
            if store.overlay.get_untracked() == Some(ActiveOverlay::EmojiPicker) {
                store.overlay.set(Some(ActiveOverlay::CustomStatusSheet));
            }
        });
        return;
    }
    if let Some(mid) = store.emoji_target_message_id.get_untracked() {
        // `toggle_reaction` records emoji memory when adding a reaction (and avoids
        // double-counting or artificially boosting when toggling an existing reaction off).
        store.toggle_reaction(mid, raw_glyph);
    } else if store.support.emoji_picker_open.get_untracked()
        || (store.rail_view.get_untracked() == crate::state::RailView::Support
            && store.overlay.get_untracked() == Some(ActiveOverlay::EmojiPicker))
    {
        store.record_recent_emoji(raw_glyph);
        store.trigger_haptic(nsh_core::Haptic::Selection);
        let cur = store.support.composer_draft.get_untracked();
        store
            .support
            .composer_draft
            .set(format!("{cur}{raw_glyph}"));
    } else if store.emoji_picker_for_thread.get_untracked()
        || store.thread_emoji_open.get_untracked()
    {
        store.record_recent_emoji(raw_glyph);
        store.trigger_haptic(nsh_core::Haptic::Selection);
        let cur = store.thread_reply_draft.get_untracked();
        store.thread_reply_draft.set(format!("{cur}{raw_glyph}"));
    } else {
        store.record_recent_emoji(raw_glyph);
        store.trigger_haptic(nsh_core::Haptic::Selection);
        if !store
            .dispatch_composer_editor_action(ComposerEditorAction::InsertText(raw_glyph.into()))
        {
            let (cur, (s0, s1)) = (
                store.composer_draft.get_untracked(),
                store.composer_selection.get_untracked(),
            );
            let r = oarchat_markdown::insert_text_at_selection(&cur, s0, s1, raw_glyph, true);
            crate::composer::apply_source_draft_update(
                store,
                r.message,
                Some((r.sel_start_u16, r.sel_end_u16)),
            );
        }
    }
    dismiss_picker(store);
}

pub fn desktop_emoji_popover_surface(store: ClientStore, profile: ViewportProfile) -> View {
    let w = 336.0_f32.min((profile.width - 24.0).max(260.0));
    let v = view().test_id("emoji-picker-popover").w(px(w)).h(px(384.0));
    let v = bdr(
        v.max_h(relative(0.80)).rounded(px(R::LG)),
        P::menu_surface(),
        P::menu_border(),
    );
    let pop = v
        .shadow_lg()
        .overflow_hidden()
        .child(render_emoji_picker_interior(store, profile, false));
    enter_popover(pop, profile.reduce_motion)
}

pub fn mobile_emoji_picker_sheet(store: ClientStore, profile: ViewportProfile) -> View {
    let sb = profile.chrome.safe_bottom;
    let bar = cbox(view(), 36.0, 4.0, R::FULL).bg(P::line_strong());
    let hw = view()
        .w_full()
        .pt(px(10.0))
        .pb(px(6.0))
        .items_center()
        .justify_center()
        .child(bar);
    let title_key = if store
        .emoji_target_message_id
        .with_untracked(Option::is_some)
    {
        "emojiPickerTitleReact"
    } else if store.emoji_picker_for_status.get_untracked() {
        "emojiPickerTitleStatus"
    } else {
        "emojiPickerTitleSelect"
    };
    let close_circle = cbox(view().bg(P::sheet_close_bg()), 30.0, 30.0, R::FULL).child(tide_icon(
        I::Close,
        13.5,
        P::ink2(),
    ));
    let close_btn = cbox(
        ui_pressable("mobile-emoji-sheet-close", move || dismiss_picker(store))
            .flex_shrink_0()
            .hover(|st| st.bg(P::sheet_close_hover()))
            .active(|st| st.opacity(0.80)),
        44.0,
        44.0,
        R::FULL,
    )
    .child(close_circle);
    let sheet_hdr = ui_row(8.0)
        .w_full()
        .px(px(14.0))
        .pb(px(4.0))
        .justify_between()
        .child(
            ui_txt(move || store.t(title_key), 15.0, FontWeight::BOLD, P::ink())
                .flex_1()
                .min_w(px(0.0))
                .truncate(),
        )
        .child(close_btn);
    let sh = view()
        .test_id("mobile-emoji-picker-sheet")
        .relative()
        .w_full();
    let sh = sh
        .h(move || {
            let kb = keyboard_height().0.max(0.0);
            px(if kb > 0.0 { 336.0 } else { 436.0 + sb })
        })
        .max_h(relative(0.86))
        .pb(move || {
            let kb = keyboard_height().0.max(0.0);
            px(if kb > 0.0 { 0.0 } else { sb })
        });
    let sh = sh
        .rounded_tl(px(24.0))
        .rounded_tr(px(24.0))
        .bg(P::surface());
    let sh = sh
        .border_t_1()
        .border_color(P::line_strong())
        .shadow_lg()
        .overflow_hidden();
    let sh = enter_modal_sheet(
        sh.flex_col()
            .child(hw)
            .child(sheet_hdr)
            .child(fill_box().child(render_emoji_picker_interior(store, profile, true))),
        profile.reduce_motion,
    );
    let sc = view().test_id("emoji-picker-scrim").absolute().inset_0();
    let sc = fade_backdrop(
        sc.bg(P::backdrop())
            .on_press(move |_: &()| dismiss_picker(store)),
        profile.reduce_motion,
    );
    view()
        .absolute()
        .inset_0()
        .pt(move || px(store.viewport_chrome_memo.get().safe_top + 12.0))
        .pb(move || px(keyboard_height().0.max(0.0)))
        .flex_col()
        .justify_end()
        .child(sc)
        .child(sh)
}
